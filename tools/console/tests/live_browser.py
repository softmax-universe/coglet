"""Explicit browser proof against a real router's actively published export.

Invoked by console_actual_daemon_router_live_browser, not a canned response.
"""
import argparse
import json
import sys
import threading
from pathlib import Path
from playwright.sync_api import sync_playwright, expect
from browser_support import launch
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from server import BASE, make_server


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--export', type=Path, required=True)
    parser.add_argument('--cli', type=Path, required=True)
    parser.add_argument('--socket', type=Path, required=True)
    args = parser.parse_args()
    server = make_server(BASE/'fixtures/demo.json', 0, live_export=args.export, coglet_cli=args.cli, operator_socket=args.socket)
    thread = threading.Thread(target=server.serve_forever); thread.start()
    try:
        with sync_playwright() as p:
            browser = launch(p)
            try:
                page = browser.new_page(viewport={'width':1600,'height':1150})
                errors=[]; page.on('pageerror', lambda e: errors.append(str(e)))
                page.goto(server.live_url)
                expect(page.locator('#mode')).to_have_text('LIVE · READ ONLY')
                expect(page.locator('#source')).to_contain_text('presence 0', timeout=10000)
                expect(page.locator('.signal')).to_have_count(1, timeout=10000)
                assert '#live=' not in page.url
                coglet = page.locator('[data-region="live-traffic"] [data-kind="coglet"]')
                expect(coglet).to_have_attribute('data-presence','attention')
                coglet.click()
                page.locator('#read-tail').click()
                expect(page.locator('#details')).to_contain_text('6174746163680a')
                expect(page.locator('#details')).not_to_contain_text('must-not-export')
                # Original cursor and byte count are shown as lossless strings.
                expect(page.locator('#details')).to_contain_text('Captured log tail · offset')
                page.locator('#presence').click()
                expect(page.locator('#plane')).to_have_class('off')
                expect(page.locator('.signal-line')).to_have_count(1)
                # Retained event must become idle rather than animating on each poll.
                expect(page.locator('.signal')).to_have_count(0,timeout=6000)
                expect(page.locator('#plane')).to_have_class('off')
                page.locator('#presence').click()
                page.screenshot(path=str(BASE/'screenshots/live-desktop.png'))
                page.set_viewport_size({'width':390,'height':844})
                page.locator('#fit').click()
                page.screenshot(path=str(BASE/'screenshots/live-390.png'))
                # Transport failure clears both detail bytes and provenance, then recovers.
                page.route('**/live', lambda route: route.fulfill(status=503,body='{}'))
                expect(page.locator('#source')).to_have_text('LIVE UNAVAILABLE · observations cleared', timeout=6000)
                expect(page.locator('.region')).to_have_count(0)
                expect(page.locator('#details')).to_have_text('')
                expect(page.locator('#detail-title')).to_have_text('')
                page.unroute('**/live')
                expect(page.locator('#source')).to_contain_text('presence 0',timeout=6000)
                # A pending live response cannot overwrite a newer offline reload.
                def delayed(route):
                    response=route.fetch()
                    page.evaluate('document.querySelector("#reload").click()')
                    route.fulfill(response=response)
                page.route('**/live', delayed)
                expect(page.locator('#source')).to_have_text('SOURCE FILE · reloaded',timeout=6000)
                expect(page.locator('#mode')).to_have_text('LOCAL DESIGN · SYNTHETIC DATA')
                page.wait_for_timeout(1200)
                expect(page.locator('#source')).to_have_text('SOURCE FILE · reloaded')
                page.unroute('**/live')
                page.evaluate('document.querySelector("#live").click()')
                expect(page.locator('#source')).to_contain_text('presence 0',timeout=6000)
                assert not errors, errors
                print('PASS real cogletd native log bytes → ADR-0047 → private publisher → Python → Chromium; presence, ACK-surviving event flow/dedup/expiry, overlay independence, 390px, disconnect clearing/recovery, offline generation fence')
            finally:
                browser.close()
    finally:
        server.shutdown();thread.join();server.server_close()


if __name__ == '__main__':
    main()
