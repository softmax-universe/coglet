"""Console Release Gate: live multi-device Cogent E2E in real Chromium (dark + light).

Drives console-adapter.mjs -> createObservabilityUI against a synthetic router `console.json`
(hub + 2 devices + 4 coglets: running / faulted / paused / health-less) and checks metrics,
anomalies, the table, `location` container + drag, Patches/Memories, Send Event, Join Session,
scope fencing and dark+light rendering. Needs Playwright + Chromium (see test_browser.py).

    uv run --with playwright python surfaces/observability-ui/test/test_live_gate.py [--screenshots DIR]
"""
import argparse
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from test_browser import launch_browser, start_server

NOW_JS = 'Math.floor(Date.now() / 1000)'

BOOT = """async () => {
  const { createObservabilityUI } = await import('./index.mjs');
  const { consoleToSnapshot } = await import('./console-adapter.mjs');
  const hex = (p) => p.repeat(32);
  const C = { run: `coglet:${hex('c1')}`, fault: `coglet:${hex('c2')}`, pause: `coglet:${hex('c3')}`, none: `coglet:${hex('c4')}` };
  const exportAt = (session = hex('ee')) => ({
    version: 1, published_at: __NOW__, session, hub: hex('aa'),
    process: { cpu_pct: 12.5, rss_bytes: 150 * 1024 * 1024 }, presence: null,
    targets: [
      { coglet: C.run, device: hex('b1'), connected: true, status: { state: 'running', step: '7', pending: 0 },
        events: [{ source: `surface:${hex('dd')}`, target: C.run, seq: '3', kind: 'sensor.tick' }], usage: { tokens_per_min: 1200 } },
      { coglet: C.fault, device: hex('b1'), connected: true, status: { state: 'faulted', step: '9', pending: 4 }, events: [], usage: { tokens_per_min: 300 } },
      { coglet: C.pause, device: hex('b2'), connected: false, status: { state: 'paused' }, events: [], usage: { tokens_per_min: null } },
      { coglet: C.none, device: hex('b2'), connected: false, status: null, events: [], usage: { tokens_per_min: 0 } },
    ],
  });
  window.calls = [];
  window.C = C;
  window.snap = (session) => { const s = consoleToSnapshot(exportAt(session)); return s; };
  window.mountLive = (hooks = true) => {
    window.__ui?.destroy();
    const options = hooks ? {
      onSendEvent: async (...a) => { calls.push(['send', ...a]); },
      onJoinSession: async (...a) => { calls.push(['join', ...a]); },
      onQueryMemories: async (...a) => { calls.push(['query', ...a]); return [{ id: 'm1', content: '<img src=x onerror=alert(1)>' }]; },
    } : {};
    window.__ui = createObservabilityUI(document.getElementById('app'), options);
    const s = snap();
    if (hooks) { const run = s.root.children[0].children[0];
      run.ioContract = { requests: [{ name: 'operator.ping', from: 'External.OperatorCli', schema: '{}' }] };
      run.sessions = [{ id: 'session-a', model: 'gpt-x', state: 'running', tokPerMin: 1200, startedAt: '2026-01-01T10:00:00Z' }]; }
    window.__snapshot = s;
    window.__ui.update(s);
  };
  mountLive();
}""".replace('__NOW__', NOW_JS)


def node(page, key):
    return page.locator(f'g.node-box[data-node-id="coglet:{key * 32}"]')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--screenshots', type=Path, default=None)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)

    server = start_server()
    try:
        with sync_playwright() as p:
            browser = launch_browser(p)
            try:
                page = browser.new_page(viewport={'width': 1440, 'height': 900})
                errors = []
                page.on('pageerror', lambda e: errors.append(str(e)))
                page.goto(f'http://127.0.0.1:{server.server_port}/example.html', wait_until='networkidle')
                page.evaluate(BOOT)
                shot = (lambda n: page.screenshot(path=str(args.screenshots / n))) if args.screenshots else (lambda n: None)

                # Topology: 1 hub + 2 devices + 4 coglets, no wires.
                assert page.locator('g.node-box').count() == 7
                expect(page.locator('.obs-statusbar > span:last-child')).to_contain_text('7 nodes \u00b7 0 wires')
                shot('live_dark_boot.png')

                # Metrics: hub roll-up, honest unknowns.
                page.locator('g.node-box[data-node-id^="hub:"]').click(position={'x': 40, 'y': 14})
                expect(page.locator('.obs-panel')).to_be_visible()
                expect(page.locator('.metric-card .m-val')).to_have_text(['1.5k tok/m', '12.5%', '150.0 MiB'])
                node(page, 'c3').click()
                expect(page.locator('.metric-card .m-val')).to_have_text(['\u2014'])
                page.keyboard.press('Escape')  # the floating inspector covers the c4 card
                node(page, 'c4').click()
                expect(page.locator('.metric-card .m-val')).to_have_text(['0 tok/m'])

                # Anomalies: paused -> dashed attention frame; faulted/paused/unknown never read as healthy.
                dash = page.evaluate("""() => ({
                  pause: document.querySelector(`g.node-box[data-node-id="${C.pause}"] > rect.frame`).getAttribute('stroke-dasharray'),
                  run: document.querySelector(`g.node-box[data-node-id="${C.run}"] > rect.frame`).getAttribute('stroke-dasharray'),
                })""")
                assert dash == {'pause': '6 4', 'run': None}, dash

                # Events: payload-free delivery observation.
                node(page, 'c1').click()
                expect(page.locator('.event-row .ev-type')).to_have_text(['sensor.tick'])
                expect(page.locator('.event-row .ev-payload')).to_have_count(0)

                # Table + location container drag (promote device b1 to a runtime location).
                page.evaluate("""() => { const s = snap(); s.root.children[0].kind = 'location'; __ui.update(s); }""")
                dev = page.locator('g.node-box[data-node-id^="device:"]').first
                kid = node(page, 'c1')
                page.keyboard.press('f')
                page.evaluate('() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))')
                page.wait_for_timeout(350)  # animated fit settles
                d0, k0 = dev.bounding_box(), kid.bounding_box()
                # Grab the container's own header strip (above its first child), never a child card.
                assert d0['y'] < k0['y'], (d0, k0)
                page.mouse.move(d0['x'] + 12, d0['y'] + 6)
                page.mouse.down()
                page.mouse.move(d0['x'] + 52, d0['y'] + 26, steps=6)
                page.mouse.up()
                d1, k1 = dev.bounding_box(), kid.bounding_box()
                assert abs((d1['x'] - d0['x']) - (k1['x'] - k0['x'])) < 1 and abs((d1['y'] - d0['y']) - (k1['y'] - k0['y'])) < 1
                assert d1['x'] != d0['x']
                expect(page.locator('.obs-reset-layout')).to_be_visible()
                page.evaluate("__ui.update(snap('%s'))" % ('ff' * 32))  # new producer session -> new scope
                expect(page.locator('.obs-reset-layout')).to_be_hidden()

                page.locator('.obs-view-toggle').click()
                expect(page.locator('.tp-body .tp-row')).to_have_count(7)  # the tree has the hub and both devices too
                page.get_by_role('button', name='List', exact=True).click()
                expect(page.locator('.tp-body .tp-row')).to_have_count(5)  # 4 coglets and the device that is away
                page.locator(f'.tp-row[data-node-id="coglet:{"c2" * 32}"]').click()
                expect(page.locator('.obs-panel')).to_be_visible()
                page.locator('.obs-view-toggle').click()
                page.keyboard.press('Escape')

                # Host hooks: Patches / Memories / Send Event / Join Session.
                page.evaluate('mountLive(true)')
                node(page, 'c1').click()
                page.get_by_role('tab', name='Patches', exact=True).click()
                expect(page.locator('.patches-panel')).to_contain_text('Patch history not provided by host')
                page.get_by_role('tab', name='Memories', exact=True).click()
                expect(page.locator('.memories-panel')).to_contain_text('Memory access not enabled by host')
                page.get_by_role('searchbox', name='Memory query').fill('policy')
                page.get_by_role('button', name='Query memories', exact=True).click()
                expect(page.locator('.memories-panel pre')).to_have_text('<img src=x onerror=alert(1)>')
                expect(page.locator('.memories-panel img')).to_have_count(0)
                page.get_by_role('tab', name='Overview', exact=True).click()
                page.locator('.send-event summary').click()
                page.get_by_label('Event payload').fill('nope')
                page.get_by_role('button', name='Send', exact=True).click()
                expect(page.locator('.send-event')).to_contain_text('Event payload must be valid JSON')
                page.get_by_label('Event payload').fill('{"n":1}')
                page.get_by_role('button', name='Send', exact=True).click()
                expect(page.locator('.send-event')).to_contain_text('Event sent')
                page.get_by_role('button', name='Join Session', exact=False).click()
                expect(page.locator('.sp-actions')).to_contain_text('Session joined')
                kinds = page.evaluate('calls.map(c => c[0])')
                assert kinds == ['query', 'send', 'join'], kinds
                page.keyboard.press('Escape')

                # Dark + light QA on the live scene (explicit theme beats prefers-color-scheme).
                def sample():
                    return page.evaluate("""() => {
                      const root = document.querySelector('.obs-root');
                      const rgb = s => (s.match(/[\\d.]+/g) || [0, 0, 0]).slice(0, 3).map(Number);
                      const lum = c => { const [r, g, b] = c.map(v => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
                      const card = document.querySelector(`g.node-box[data-node-id="${C.run}"] > rect.frame`);
                      const label = document.querySelector(`g.node-box[data-node-id="${C.run}"] > text`);
                      const bg = lum(rgb(getComputedStyle(root).backgroundColor));
                      const plate = lum(rgb(getComputedStyle(card).fill));
                      const ink = lum(rgb(getComputedStyle(label).fill));
                      const [lo, hi] = [plate, ink].sort((a, b) => a - b);
                      return { bg, plate, contrast: (hi + 0.05) / (lo + 0.05) };
                    }""")

                for scheme in ('dark', 'light'):
                    page.emulate_media(color_scheme=scheme)
                    page.evaluate(f'document.querySelector(".obs-root").dataset.theme = "{scheme}"')
                    s = sample()
                    assert s['contrast'] >= 4.5, (scheme, s)
                    assert (s['bg'] < 0.05) if scheme == 'dark' else (s['bg'] > 0.8), (scheme, s)
                    node(page, 'c3').click()
                    expect(page.locator('.obs-panel')).to_be_visible()
                    shot(f'live_{scheme}_panel.png')
                    page.keyboard.press('Escape')

                assert not errors, errors
                print('PASS observability-ui live multi-device release gate (dark + light)')
            finally:
                browser.close()
    finally:
        server.shutdown()
        server.server_close()


if __name__ == '__main__':
    main()
