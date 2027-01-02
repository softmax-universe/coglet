//! The person's web pages that run a runtime, as presence sees them (ADR-0079). Cogora lists
//! them on an event stream, which is open only while a browser is in front on this Mac.
use super::{
    AppPresenceBackend,
    cogent::{AuthHeader, Cogent, Settings},
};
use base64::Engine;
use coglet_proto::conversation::{MAX_SITE_ICON, PresenceSite};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use tokio::{sync::watch, time::Instant};

/// How long before its browser came to the front here a page may have got the focus. A page
/// that got it earlier was left like that somewhere else.
const BEFORE_FRONT: Duration = Duration::from_secs(3);
/// Cogora sends something at least every 15 seconds.
pub(super) const SILENCE: Duration = Duration::from_secs(45);
/// After a failure that will hardly pass soon, such as an older Cogora.
pub(super) const LONG_PAUSE: Duration = Duration::from_secs(600);
pub(super) const MAX_LINE: usize = 1024 * 1024;
const MAX_ICON_BYTES: usize = 8 * 1024;
const MAX_ICON_PIXELS: u32 = 128;

/// One connected page. `name` and `icon` are the site's own claims, the rest comes from the
/// browser and from Cogora.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Page {
    pub site: String,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub visible: bool,
    pub focused: bool,
    /// Since it got the focus, when the list was sent.
    pub focused_ms: u64,
    pub browser: String,
    pub platform: String,
    /// It connects from the same network address as this Mac.
    pub here: bool,
}

/// The kind of browser, as its pages call it.
pub(super) fn browser_family(bundle: &str) -> Option<&'static str> {
    Some(match bundle {
        "com.apple.Safari" | "com.apple.SafariTechnologyPreview" => "safari",
        "com.google.Chrome"
        | "com.google.Chrome.beta"
        | "com.google.Chrome.dev"
        | "com.google.Chrome.canary"
        | "org.chromium.Chromium"
        | "com.brave.Browser"
        | "com.vivaldi.Vivaldi"
        | "company.thebrowser.Browser" => "chrome",
        "com.microsoft.edgemac" => "edge",
        "com.operasoftware.Opera" => "opera",
        "org.mozilla.firefox" | "org.mozilla.firefoxdeveloperedition" | "org.mozilla.nightly" => {
            "firefox"
        }
        _ => return None,
    })
}

/// The site of the page that is on this Mac's screen, unless that is unclear. `age` is how
/// old the list is, and `front` how long the browser of `family` has been in front.
pub(super) fn on_screen(
    pages: &[Page],
    age: Duration,
    family: &str,
    front: Duration,
) -> Option<PresenceSite> {
    let mut here = pages.iter().filter(|p| {
        p.visible
            && p.focused
            && p.here
            && p.platform == "mac"
            && p.browser == family
            && Duration::from_millis(p.focused_ms).saturating_add(age) <= front + BEFORE_FRONT
    });
    let first = here.next()?;
    let mut latest = first;
    for page in here {
        if page.site != first.site {
            return None;
        }
        if page.focused_ms < latest.focused_ms {
            latest = page;
        }
    }
    let name = latest.name.as_deref().map(|name| {
        let name = name.chars().filter(|c| !c.is_control()).take(64);
        name.collect::<String>().trim().to_owned()
    });
    let site = PresenceSite {
        origin: latest.site.clone(),
        name: name.filter(|name| !name.is_empty()),
        icon: latest.icon.clone().filter(|icon| is_small_png(icon)),
    };
    site.valid().then_some(site)
}

/// The device draws it, so it is a PNG of a bounded size and nothing else.
pub(super) fn is_small_png(icon: &str) -> bool {
    if icon.len() > MAX_SITE_ICON {
        return false;
    }
    let Ok(png) = base64::engine::general_purpose::STANDARD.decode(icon) else {
        return false;
    };
    let side = |at: usize| {
        let bytes = png.get(at..at + 4).and_then(|b| b.try_into().ok());
        bytes.is_some_and(|b| (1..=MAX_ICON_PIXELS).contains(&u32::from_be_bytes(b)))
    };
    png.len() <= MAX_ICON_BYTES
        && png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")
        && side(16)
        && side(20)
}

struct Source {
    url: String,
    cogent: Arc<Cogent>,
    client: reqwest::Client,
    token: Option<AuthHeader>,
    rejected: Option<String>,
}

/// Keeps the backend's pages current while a browser is in front. Never returns otherwise.
pub async fn watch(backend: Arc<AppPresenceBackend>, settings: Settings) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Cloudflare redirects to its sign-in page, and the token must not follow.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build();
    let Ok(client) = client else {
        return;
    };
    let mut source = Source {
        url: format!("{}/v1/runtimes/pages", settings.url),
        cogent: Arc::new(Cogent::new(settings)),
        client,
        token: None,
        rejected: None,
    };
    let mut browsing = backend.browsing();
    let mut not_before = Instant::now();
    let mut pause = Duration::from_secs(1);
    loop {
        if browsing.wait_for(|b| b.is_some()).await.is_err() {
            return;
        }
        tokio::select! {
            _ = browsing.wait_for(|b| b.is_none()) => continue,
            () = tokio::time::sleep_until(not_before) => {}
        }
        let epoch = *browsing.borrow();
        if epoch.is_none() {
            continue;
        }
        match follow(&backend, &mut source, &mut browsing, epoch).await {
            Ok(()) => {
                pause = Duration::from_secs(1);
                // A stream that ended by itself is not asked for again at once.
                if browsing.borrow().is_some() {
                    not_before = Instant::now() + pause;
                }
            }
            Err(long) => {
                pause = if long {
                    LONG_PAUSE
                } else {
                    (pause * 2).min(LONG_PAUSE)
                };
                not_before = Instant::now() + pause;
            }
        }
        let _ = backend.set_pages_for(epoch, vec![]).await;
    }
}

/// One stream, until no browser is in front. An error says whether to wait long.
async fn follow(
    backend: &AppPresenceBackend,
    source: &mut Source,
    browsing: &mut watch::Receiver<Option<u64>>,
    epoch: Option<u64>,
) -> Result<(), bool> {
    #[derive(Deserialize)]
    struct Listed {
        pages: Vec<Page>,
    }
    let auth = match source.token.clone() {
        Some(auth) => auth,
        None => {
            let cogent = source.cogent.clone();
            let rejected = source.rejected.take();
            let token = tokio::select! {
                biased;
                _ = browsing.wait_for(|b| *b != epoch) => return Ok(()),
                token = tokio::task::spawn_blocking(move || cogent.auth_header(rejected.as_deref())) => token,
            };
            let auth = token.map_err(|_| false)?.map_err(|_| false)?;
            source.token.insert(auth).clone()
        }
    };
    let request = source.client.get(&source.url);
    let request = request.header(auth.name, &auth.value).send();
    let mut response = tokio::select! {
        biased;
        _ = browsing.wait_for(|b| *b != epoch) => return Ok(()),
        answer = tokio::time::timeout(SILENCE, request) => answer.map_err(|_| false)?.map_err(|_| false)?,
    };
    match response.status().as_u16() {
        200 => {}
        300..=399 | 401 => {
            source.rejected = source.token.take().map(|auth| auth.value);
            return Err(false);
        }
        status => return Err(matches!(status, 403 | 404)),
    }
    let mut text = Vec::new();
    let mut heard = false;
    loop {
        // Only the read is given up, never a change of presence half way.
        let chunk = tokio::select! {
            biased;
            _ = browsing.wait_for(|b| *b != epoch) => return Ok(()),
            chunk = tokio::time::timeout(SILENCE, response.chunk()) => chunk,
        };
        let Ok(Ok(Some(chunk))) = chunk else {
            // One that has worked is only restarting.
            return if heard { Ok(()) } else { Err(false) };
        };
        text.extend_from_slice(&chunk);
        while let Some(end) = text.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = text.drain(..=end).collect();
            if let Some(data) = line.strip_prefix(b"data:") {
                let listed: Listed = serde_json::from_slice(data).map_err(|_| false)?;
                backend
                    .set_pages_for(epoch, listed.pages)
                    .await
                    .map_err(|_| false)?;
                heard = true;
            }
        }
        if text.len() > MAX_LINE {
            return Err(false);
        }
    }
}
