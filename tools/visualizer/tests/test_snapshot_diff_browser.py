"""Public HTTP/browser comparison of synthetic recorded observations, not runtime proof."""
import json
import os
from pathlib import Path
import threading

import pytest
from playwright.sync_api import sync_playwright, expect
from test_stream import load, record
from test_simulation import archive


@pytest.fixture
def viewer(tmp_path):
    export = tmp_path / 'records.jsonl'

    def publish(values):
        pending = export.with_suffix('.pending')
        pending.write_text(''.join(json.dumps(r) + '\n' for r in values))
        pending.replace(export)

    publish([])
    server = load().make_server(export)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        page = browser.new_page(viewport={'width': 1440, 'height': 1000})
        errors = []
        page.on('pageerror', lambda e: errors.append(str(e)))
        try:
            page.goto(server.url)
            yield page, publish, export
            assert not errors
        finally:
            browser.close()
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)


def observed(step, files, **identity):
    return {**record(step), **identity, 'output_files': files}


def pin(page, step=0):
    page.get_by_role('button', name=f'Step {step}', exact=True).click()
    page.get_by_role('button', name='Pin selected step as baseline').click()
    expect(page.get_by_test_id('diff-baseline')).to_contain_text(f'step {step}')


def test_baseline_diff_added_removed_changed_and_unchanged_files(viewer):
    page, publish, _ = viewer
    # Hash deliberately unchanged: the comparison must use exact exported bytes.
    publish([observed(0, {'/data/removed': '', '/data/changed': '610a', '/data/same': '00'}),
             observed(1, {'/data/added': '6869', '/data/changed': '620a', '/data/same': '00', '/code/secret': '31'})])
    pin(page)
    page.get_by_role('button', name='Step 1', exact=True).click()
    expect(page.get_by_test_id('diff-status')).to_contain_text('1 added, 1 removed, 1 changed, 1 unchanged')
    rows = page.get_by_test_id('data-diff')
    for status in ('added', 'removed', 'changed', 'unchanged'):
        expect(rows.locator(f'[data-change={status}]')).to_have_count(1)
    expect(rows).to_contain_text('Baseline\n2 bytes · UTF-8 text\na\n')
    expect(rows).to_contain_text('Selected step 1\n2 bytes · UTF-8 text\nb\n')
    expect(rows).not_to_contain_text('/code/secret')
    page.get_by_role('button', name='Follow live', exact=True).click()
    expect(page.get_by_test_id('diff-status')).to_contain_text('1 changed')
    page.get_by_role('button', name='Clear baseline', exact=True).click()
    expect(rows).to_be_empty()
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')


def test_diff_refuses_cross_trace_pair_and_clears_on_source_change(viewer):
    page, publish, export = viewer
    first = observed(0, {'/data/count': '30'})
    other = observed(1, {'/data/count': '31'}, trace_id='6' * 32)
    publish([first, other])
    pin(page)
    page.get_by_role('button', name='Step 1', exact=True).click()
    expect(page.get_by_test_id('diff-status')).to_contain_text('Comparison unavailable')
    expect(page.get_by_test_id('data-diff')).to_be_empty()
    page.get_by_role('button', name='Step 0', exact=True).click()
    expect(page.get_by_test_id('diff-status')).to_contain_text('1 unchanged')
    # A second coglet can reuse the same trace and step but is never the baseline.
    second = observed(0, {'/data/count': '32'}, coglet='coglet:' + '2' * 64)
    publish([first, other, second])
    page.get_by_test_id('coglets').get_by_role('button', name=second['coglet']).click()
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    pin(page)
    # History eviction uses the actual server's 128-record projection.
    publish([second] + [observed(i, {}, coglet=second['coglet']) for i in range(1, 130)])
    expect(page.get_by_role('button', name='Step 129', exact=True)).to_be_visible()
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    pin(page, 129)
    # Reusing the visible key must not silently repoint a pin to new bytes.
    replacement = observed(129, {'/data/replaced': '31'}, coglet=second['coglet'])
    publish([replacement])
    expect(page.get_by_test_id('files')).to_contain_text('/data/replaced')
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    pin(page, 129)
    # Ambiguous identity also invalidates the pinned observation.
    publish([replacement, {**replacement, 'record_hash': 'b' * 64}])
    expect(page.get_by_test_id('timeline').get_by_role('button')).to_have_count(2)
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    publish([replacement])
    expect(page.get_by_test_id('timeline').get_by_role('button')).to_have_count(1)
    pin(page, 129)
    export.write_text('{invalid}\n')
    expect(page.get_by_test_id('connection')).to_contain_text('Observation unavailable')
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    expect(page.get_by_role('button', name='Pin selected step as baseline')).to_be_disabled()
    publish([first])
    pin(page)
    page.get_by_label('Load simulation archive').set_input_files({'name': 'm2.json', 'mimeType': 'application/json', 'buffer': json.dumps(archive()).encode()})
    expect(page.get_by_test_id('simulation-status')).to_contain_text('All world hashes match')
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    pin(page)
    page.get_by_role('button', name='Follow live', exact=True).click()
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')
    pin(page)
    page.get_by_label('Load simulation archive').set_input_files({'name': 'bad.json', 'mimeType': 'application/json', 'buffer': b'{}'})
    expect(page.get_by_test_id('simulation-status')).to_contain_text('unavailable')
    expect(page.get_by_test_id('data-diff')).to_be_empty()
    expect(page.get_by_test_id('diff-baseline')).to_have_text('No baseline pinned.')


def test_diff_binary_large_and_hostile_text_are_bounded(viewer):
    page, publish, _ = viewer
    hostile = '<img src=x onerror="window.bad=1"><script>window.bad=2</script>'
    files = {'/data/a-wasm': '0061736d01000000', '/data/a-binary': 'ff00', '/data/b-large': '61' * 20000,
             '/data/c-hostile': hostile.encode().hex(), '/data/d-utf8': 'é'.encode().hex(),
             '/data/e-invalid': 'c328'}
    files.update({f'/data/z{i:03}': '31' for i in range(100)})
    publish([observed(0, files), observed(1, {**files, '/data/a-binary': 'fe00', '/data/b-large': '61' * 19999 + '62'})])
    pin(page)
    page.get_by_role('button', name='Step 1', exact=True).click()
    panel = page.get_by_test_id('data-diff')
    expect(panel).to_contain_text('2 bytes · binary · hex prefix ff00')
    expect(panel).to_contain_text('8 bytes · binary · hex prefix 0061736d01000000')
    expect(panel).to_contain_text('20000 bytes · large file; text omitted')
    expect(panel).to_contain_text(hostile)
    expect(panel).to_contain_text('é')
    expect(panel).to_contain_text('hex prefix c328')
    expect(panel.locator('img, script')).to_have_count(0)
    assert page.evaluate('window.bad === undefined')
    expect(panel.locator('.diff-file')).to_have_count(64)
    expect(page.get_by_test_id('diff-status')).to_contain_text('Showing first 64 of 106')
    assert len(panel.inner_text()) < 20000


def test_snapshot_diff_keyboard_and_mobile_layout(viewer, tmp_path):
    page, publish, _ = viewer
    publish([observed(0, {'/data/' + 'long' * 80: '6f6c64'}), observed(1, {'/data/' + 'long' * 80: '6e6577'})])
    page.get_by_role('button', name='Step 0', exact=True).focus()
    page.keyboard.press('Enter')
    page.get_by_role('button', name='Pin selected step as baseline').focus()
    page.keyboard.press('Space')
    expect(page.get_by_test_id('diff-baseline')).to_contain_text('step 0')
    page.get_by_role('button', name='Step 1', exact=True).focus()
    page.keyboard.press('Enter')
    expect(page.get_by_test_id('diff-status')).to_contain_text('1 changed')
    proof = Path(os.environ.get('VISUALIZER_PROOF_DIR') or str(tmp_path))
    proof.mkdir(parents=True, exist_ok=True)
    for width in (1440, 390):
        page.set_viewport_size({'width': width, 'height': 844})
        page.locator('#data-comparison').scroll_into_view_if_needed()
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        for button in page.locator('.diff-controls button').all():
            box = button.bounding_box()
            assert box['height'] >= 44 and box['x'] >= 0 and box['x'] + box['width'] <= width
        page.screenshot(path=str(proof / f'snapshot-diff-{width}.png'))
    page.get_by_role('button', name='Clear baseline', exact=True).focus()
    page.keyboard.press('Enter')
    expect(page.get_by_test_id('data-diff')).to_be_empty()
