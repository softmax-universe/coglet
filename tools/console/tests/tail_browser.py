"""Headless UI regression with synthetic log ranges, not runtime qualification."""
import sys
import threading
from pathlib import Path
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright
from browser_support import launch
from test_live import C, fixture

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from live import LiveExport
from server import BASE, make_server


def main():
    snapshot = LiveExport(BASE / 'unused').project(fixture())
    # Exercise the actual HTTP and renderer paths with deterministic producer
    # ranges; no CLI, runtime or log source is accessed by this fixture.
    with patch('server.LiveExport.snapshot', side_effect=lambda: snapshot), patch('server.Tail') as constructor:
        tail = constructor.return_value
        tail.read.side_effect = [
            {'hex': 'c3', 'from_offset': '0', 'next_offset': '1'},
            {'hex': 'a9e29883f09f9880', 'from_offset': '1', 'next_offset': '9'},
            {'hex': 'e2', 'from_offset': '9', 'next_offset': '10'},
            {'hex': '9883', 'from_offset': '0', 'next_offset': '2'},
        ]
        server = make_server(BASE / 'fixtures/demo.json', 0, live_export=BASE / 'unused',
                             coglet_cli='/fixture/coglet', operator_socket='/fixture/socket')
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            with sync_playwright() as p:
                browser = launch(p)
                try:
                    page = browser.new_page(viewport={'width': 1600, 'height': 1150})
                    errors = []
                    page.on('pageerror', lambda error: errors.append(str(error)))
                    page.goto(server.live_url)
                    expect(page.locator('#source')).to_contain_text('presence')
                    node = page.locator(f'[data-region="live-traffic"] [data-node="{C}"]')
                    node.click()
                    assert tail.read.call_count == 0
                    page.locator('#read-tail').click()
                    expect(page.locator('#details')).to_contain_text('Captured log tail · offset 1')
                    expect(page.locator('#details')).not_to_contain_text('�')
                    page.locator('#read-tail').click()
                    expect(page.locator('#details')).to_contain_text('é☃😀')
                    expect(page.locator('#details')).to_contain_text('Captured log tail · offset 9')
                    assert [call.args[2] for call in tail.read.call_args_list] == ['0', '1']
                    page.locator('#read-tail').click()
                    expect(page.locator('#details')).to_contain_text('Captured log tail · offset 10')
                    snapshot['session'] = 'ff' * 32
                    expect(page.locator('#details')).to_have_text('', timeout=6000)
                    node.click()
                    page.locator('#read-tail').click()
                    expect(page.locator('#details')).to_contain_text('Captured log tail · offset 2')
                    expect(page.locator('#details')).to_contain_text('��')
                    expect(page.locator('#details')).not_to_contain_text('☃')
                    assert tail.read.call_args.args[2] == '0'
                    # Live snapshot refresh remains active, but must not tail logs.
                    page.wait_for_timeout(1200)
                    assert tail.read.call_count == 4
                    assert not errors, errors
                    print('PASS two explicit tail clicks recover split UTF-8; session reset clears bytes/cursor; no automatic tail')
                finally:
                    browser.close()
        finally:
            server.shutdown()
            thread.join()
            server.server_close()


if __name__ == '__main__':
    main()
