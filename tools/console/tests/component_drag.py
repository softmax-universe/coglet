"""Real pointer regressions for component dragging; owns server/browser/data."""
import json
import math
import re
import sys
import tempfile
import threading
from pathlib import Path

from playwright.sync_api import sync_playwright, expect
from browser_support import launch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from server import BASE, make_server


def position(node):
    return list(map(float, re.findall(r'-?[\d.]+', node.get_attribute('transform'))))


def start_drag(page, node, dx=24, dy=18):
    # Body hit, not a label/halo: test the actual SVG pointer target.
    box = node.locator('.plate').bounding_box()
    x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move(x + dx, y + dy, steps=8)


def main():
    fixture = json.loads((BASE / 'fixtures/demo.json').read_text())
    # Two regions of one runtime plus the logical assembly containing its coglet.
    fixture['layout']['regions'] = [
        {'id': 'physical', 'node': 'hub.runtime', 'x': 20, 'y': 20},
        {'id': 'duplicate', 'node': 'hub.runtime', 'x': 790, 'y': 20},
        {'id': 'logical', 'node': 'factory', 'x': 20, 'y': 570},
    ]
    with tempfile.TemporaryDirectory(prefix='console-drag-') as temp:
        source = Path(temp) / 'source.json'
        source.write_text(json.dumps(fixture))
        server = make_server(source, 0)
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            with sync_playwright() as p:
                browser = launch(p)
                try:
                    page = browser.new_page(viewport={'width': 1800, 'height': 1400}, accept_downloads=True)
                    errors = []
                    page.on('pageerror', lambda error: errors.append(str(error)))
                    page.goto(f'http://127.0.0.1:{server.server_port}')
                    n = page.locator('[data-region="physical"] [data-node="hub.builder"]')
                    expect(n).to_be_visible()
                    copies = page.locator('[data-node="hub.builder"]')
                    assert copies.count() == 3
                    old = position(n)
                    edge = page.locator('[data-region="physical"] [data-link="e8"]')
                    old_edge = edge.get_attribute('d')
                    animated = page.locator('[data-region="physical"] [data-edge="e8"]')
                    old_animated = animated.get_attribute('d')
                    start_drag(page, n)
                    page.mouse.up()
                    moved = position(n)
                    assert moved != old
                    assert all(position(copy) == moved for copy in copies.all())
                    assert edge.get_attribute('d') != old_edge
                    assert animated.get_attribute('d') != old_animated
                    expect(page.locator('#inspector')).to_be_hidden()
                    print('PASS real component drag / duplicate physical + logical references / static + animated edges')

                    # Zoom changes design delta, not identity. Actual CTM, not rounded UI percentage.
                    page.locator('#plus').click()
                    before = position(n)
                    scale = n.evaluate('(e)=>e.ownerSVGElement.getScreenCTM().a')
                    start_drag(page, n, 20, 16)
                    page.mouse.up()
                    after = position(n)
                    assert math.isclose(after[0] - before[0], 20 / scale, abs_tol=.02)
                    assert math.isclose(after[1] - before[1], 16 / scale, abs_tol=.02)
                    print('PASS zoom-aware pointer/design-space delta')

                    # Cancel means rollback across all instances and their edges, then release capture.
                    for kind in ('Escape', 'pointercancel', 'lostpointercapture'):
                        before = position(n)
                        before_edges = page.locator('.signal-line,.signal').evaluate_all('(els)=>els.map(e=>e.getAttribute("d"))')
                        start_drag(page, n, -20, -16)
                        assert position(n) != before
                        if kind == 'Escape':
                            page.keyboard.press('Escape')
                        else:
                            n.evaluate('(e,type)=>e.dispatchEvent(new PointerEvent(type,{pointerId:1,bubbles:true}))', kind)
                        page.mouse.up()
                        assert all(position(copy) == before for copy in copies.all())
                        assert before_edges == page.locator('.signal-line,.signal').evaluate_all('(els)=>els.map(e=>e.getAttribute("d"))')
                    print('PASS Escape / pointercancel / capture-loss rollback and cleanup')

                    # Huge pointer deltas clamp to the documented shared 170x130 footprint bounds.
                    start_drag(page, n, 4000, 4000)
                    page.mouse.up()
                    assert position(n) == [510, 300]
                    start_drag(page, n, -4000, -4000)
                    page.mouse.up()
                    assert position(n) == [12, 24]
                    print('PASS both component bounds under zoom')

                    with page.expect_download() as info:
                        page.locator('#export').click()
                    exported = json.loads(Path(info.value.path()).read_text())
                    pos = next(x['position'] for x in exported['nodes'] if x['id'] == 'hub.builder')
                    assert pos == {'x': 12, 'y': 24}
                    page.locator('#file').set_input_files({'name': 'moved.json', 'mimeType': 'application/json', 'buffer': json.dumps(exported).encode()})
                    expect(n).to_have_attribute('transform', 'translate(12 24)')
                    assert all(position(copy) == [12, 24] for copy in copies.all())
                    assert json.loads(source.read_text()) == fixture
                    # A regular click still selects after a completed drag.
                    n.click()
                    expect(page.locator('#detail-title')).to_have_text('Builder')
                    page.keyboard.press('Escape')
                    page.locator('#reload').click()
                    expect(n).to_have_attribute('transform', f'translate({old[0]:g} {old[1]:g})')
                    assert not errors, errors
                    print('PASS node-position JSON export/import / source unchanged / subsequent selection / reload resets')
                finally:
                    browser.close()
        finally:
            server.shutdown()
            server.server_close()
            thread.join()
    print('ALL COMPONENT DRAG CHECKS PASSED')


if __name__ == '__main__':
    main()
