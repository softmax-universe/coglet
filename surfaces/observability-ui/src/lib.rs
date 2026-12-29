//! The browser files of `@coglet/observability-ui`, for a Rust host that serves
//! them itself. A page loads `styles.css` and imports `createObservabilityUI`
//! from `index.mjs`; the host owns transport and authorization.

/// One file as a browser needs it.
#[derive(Clone, Copy, Debug)]
pub struct File {
    /// Files import each other by this name, so serve them all from one directory.
    pub name: &'static str,
    pub content_type: &'static str,
    pub text: &'static str,
}

macro_rules! files {
    ($($name:literal: $kind:literal),* $(,)?) => {
        &[$(File {
            name: $name,
            content_type: $kind,
            text: include_str!(concat!("../", $name)),
        }),*]
    };
}

/// Everything the console needs at run time.
pub const FILES: &[File] = files! {
    "camera-input.mjs": "text/javascript; charset=utf-8",
    "canvas.mjs": "text/javascript; charset=utf-8",
    "cardtext.mjs": "text/javascript; charset=utf-8",
    "descriptors.mjs": "text/javascript; charset=utf-8",
    "fleet.mjs": "text/javascript; charset=utf-8",
    "fleetbar.mjs": "text/javascript; charset=utf-8",
    "index.mjs": "text/javascript; charset=utf-8",
    "model.mjs": "text/javascript; charset=utf-8",
    "panel.mjs": "text/javascript; charset=utf-8",
    "resize.mjs": "text/javascript; charset=utf-8",
    "routing.mjs": "text/javascript; charset=utf-8",
    "rows.mjs": "text/javascript; charset=utf-8",
    "styles.css": "text/css; charset=utf-8",
    "table.mjs": "text/javascript; charset=utf-8",
};

#[cfg(test)]
mod tests {
    use super::FILES;

    #[test]
    fn every_import_is_among_the_files() {
        let mut imports = 0;
        for file in FILES {
            // An import may span several lines, so read up to its semicolon.
            for rest in format!("\n{}", file.text).split("\nimport ").skip(1) {
                let statement = rest.split(';').next().unwrap_or(rest);
                let name = statement.split("'./").nth(1);
                let name = name.and_then(|r| r.split('\'').next());
                let name = name.unwrap_or_else(|| panic!("{}: import {statement}", file.name));
                assert!(FILES.iter().any(|f| f.name == name), "{name} is missing");
                imports += 1;
            }
        }
        assert!(imports > 0);
    }
}
