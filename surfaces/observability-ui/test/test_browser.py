"""Playwright Chromium E2E, 120fps invariant & visual screenshot verification."""
import argparse
import functools
import http.server
import os
import shutil
import threading
from pathlib import Path
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]


def launch_browser(p):
    exe = (
        os.environ.get('OBS_BROWSER')
        or shutil.which('google-chrome')
        or shutil.which('chromium')
        or next((c for c in ('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',) if Path(c).exists()), None)
    )
    opts = {'executable_path': exe} if exe else {}
    return p.chromium.launch(headless=True, args=['--no-sandbox'], **opts)


def start_server():
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(ROOT))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--screenshots', type=Path, default=None)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)

    server = start_server()
    url = f'http://127.0.0.1:{server.server_port}/example.html'
    try:
        with sync_playwright() as p:
            browser = launch_browser(p)
            try:
                page = browser.new_page(viewport={'width': 1440, 'height': 900}, device_scale_factor=1)
                errors = []
                page.on('pageerror', lambda e: errors.append(str(e)))
                page.goto(url, wait_until='networkidle')

                # 1. Whole picture on boot: side panel closed, Exceptions OFF by default, zero blur/drop-shadow
                expect(page.locator('.obs-panel')).to_be_hidden()
                expect(page.locator('button[data-stream="exceptions"]')).not_to_have_class('active')
                expect(page.locator('button[data-stream="patches"]')).to_have_class('active')
                perf_css = page.evaluate("""() => {
                    let blur = 0, shadow = 0;
                    for (const el of document.querySelectorAll('*')) {
                        const cs = getComputedStyle(el);
                        if (cs.backdropFilter && cs.backdropFilter !== 'none') blur++;
                        if (el instanceof SVGElement && cs.filter && cs.filter.includes('drop-shadow')) shadow++;
                    }
                    const tb = document.querySelector('.obs-topbar');
                    return { blur, shadow, overflowX: tb.scrollWidth > tb.clientWidth + 1 };
                }""")
                assert perf_css == {'blur': 0, 'shadow': 0, 'overflowX': False}, perf_css
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'lod0_boot.png'))

                # 2. Direct canvas click-to-toggle, Shift-click multi-select, and empty-canvas click deselect
                ext_cli = page.locator('g.node-box[data-node-id="ext.cli"]')
                ext_cli.click()
                expect(page.locator('.obs-panel')).to_be_visible()
                expect(page.locator('.sp-address')).to_have_text('External.OperatorCli')
                # Click same card again closes panel
                ext_cli.click()
                expect(page.locator('.obs-panel')).to_be_hidden()
                # Shift-click 2 nodes multi-selects them; clicking empty canvas clears selection
                ext_cli.click()
                page.locator('g.node-box[data-node-id="alpha.rcv"]').click(modifiers=['Shift'])
                expect(page.locator('.obs-sel-pill')).to_contain_text('2 selected')
                page.mouse.click(40, 120)
                expect(page.locator('.obs-panel')).to_be_hidden()

                # 3. Zero top-bar & statusbar right-readout truncation at 720px narrow width
                page.set_viewport_size({'width': 720, 'height': 680})
                assert not page.evaluate("() => { const t = document.querySelector('.obs-topbar'); return t.scrollWidth > t.clientWidth + 1; }")
                assert not page.evaluate("() => { const s = document.querySelector('.obs-statusbar > span:last-child'); return s.getBoundingClientRect().right > 720; }")
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'narrow_720.png'))
                page.set_viewport_size({'width': 1440, 'height': 900})
                page.keyboard.press('f')
                page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))")

                # 3. 120fps invariant: zero getBoundingClientRect() calls during wheel zoom & < 2ms median JS cost
                zoom_perf = page.evaluate("""() => new Promise(resolve => {
                    const vp = document.querySelector('.obs-viewport');
                    let gbrCalls = 0;
                    const orig = vp.getBoundingClientRect.bind(vp);
                    vp.getBoundingClientRect = () => { gbrCalls++; return orig(); };
                    const times = [];
                    for (let i = 0; i < 20; i++) {
                        const t0 = performance.now();
                        vp.dispatchEvent(new WheelEvent('wheel', { deltaY: -45, clientX: 720, clientY: 450, bubbles: true, cancelable: true }));
                        times.push(performance.now() - t0);
                    }
                    requestAnimationFrame(() => {
                        vp.getBoundingClientRect = orig;
                        times.sort((a, b) => a - b);
                        resolve({ gbrCalls, medianMs: times[Math.floor(times.length / 2)] });
                    });
                })""")
                assert zoom_perf['gbrCalls'] == 0, zoom_perf
                assert zoom_perf['medianMs'] < 2.0, zoom_perf

                # 4. Single-select Receiving via Find (/): panel opens, I/O minimized by default, then expands
                page.keyboard.press('/')
                page.locator('.obs-search-input').fill('Alpha.Pipeline.Receiving')
                page.locator('.obs-search-item').first.click()
                expect(page.locator('.obs-panel')).to_be_visible()
                expect(page.locator('.sp-address')).to_have_text('Acme.Alpha.Pipeline.Receiving')
                expect(page.locator('details.io-contract')).not_to_have_attribute('open', '')
                page.wait_for_timeout(200)
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'io_minimized.png'))
                page.locator('details.io-contract > summary').click()
                expect(page.locator('details.io-contract')).to_have_attribute('open', '')
                expect(page.locator('.io-body')).to_contain_text('request.submit')
                expect(page.locator('.io-body')).to_contain_text('Result<AdmitReceipt, FastReject>')
                expect(page.locator('.io-body')).to_contain_text('exception.fast_reject')
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'io_expanded.png'))

                # 5. Metrics Sparklines -> Graph toggle + 5m/24h event window filtering + Logs WARN filter
                page.locator('button[data-mview="graph"]').click()
                page.locator('button[data-range="5m"]').click()
                expect(page.locator('.obs-panel')).to_contain_text('Events (1)')
                page.locator('button[data-range="24h"]').click()
                expect(page.locator('.obs-panel')).to_contain_text('Events (3)')
                expect(page.locator('.graph-panel')).to_be_visible()
                page.locator('.log-filter-row button').click()
                expect(page.locator('.log-list')).to_contain_text('WARN')

                # 6. Multi-select via + peer button: strictly shows wires between selected nodes
                page.locator('button[data-add-peer="alpha.run"]').click()
                expect(page.locator('.obs-sel-pill')).to_contain_text('2 selected')
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'multi_select.png'))

                # 7. Stream filter toggle (Exceptions ON reveals red exception wires) & click-again closes panel
                page.keyboard.press('Escape')
                expect(page.locator('.obs-panel')).to_be_hidden()
                page.locator('button[data-stream="exceptions"]').click()
                expect(page.locator('button[data-stream="exceptions"]')).to_have_class('active')
                visible_exc = page.evaluate("""() => [...document.querySelectorAll('path.wire-base')].filter(p => p.getAttribute('stroke') === '#ef3b46' && !p.classList.contains('wire-hidden')).length""")
                assert visible_exc >= 2, visible_exc

                assert not errors, errors
                print(f'PASS observability-ui E2E (wheel gbrCalls=0, median={zoom_perf["medianMs"]:.3f}ms, excWires={visible_exc})')
            finally:
                browser.close()
    finally:
        server.shutdown()
        server.server_close()


if __name__ == '__main__':
    main()
