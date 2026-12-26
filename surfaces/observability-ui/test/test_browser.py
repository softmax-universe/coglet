"""Playwright Chromium E2E, 120fps invariant & visual screenshot verification."""
import argparse
import functools
import http.server
import os
import re
import shutil
import threading
from pathlib import Path
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
MAC_HOST = ROOT.parents[1] / 'apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift'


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


def check_host_toolbar(browser, url, errors, screenshots):
    """With the Mac host's own buttons, every top-bar control stays inside a narrow window."""
    swift = MAC_HOST.read_text(encoding='utf-8')
    buttons = re.findall(r'<button id="([\w-]+)" type="button"[^>]*>([^<]+)</button>', swift)
    assert [text for _, text in buttons] == ['Import JSON', 'Live Softmax', 'Sign in to the cloud'], buttons
    page = browser.new_page(viewport={'width': 1440, 'height': 900})
    page.on('pageerror', lambda e: errors.append(str(e)))
    page.goto(url, wait_until='networkidle')
    page.add_style_tag(content='\n'.join(re.findall(r'^\s*(#host-controls\b.*)$', swift, re.M)))
    # All buttons at once, the hidden ones too: more than the Mac shows together.
    page.evaluate("""async buttons => {
        const { createObservabilityUI } = await import('./index.mjs');
        const { createDemoSnapshot } = await import('./demo-fixture.mjs');
        __obsUI.destroy();
        document.getElementById('import-wrap').remove();
        const toolbar = Object.assign(document.createElement('div'), { id: 'host-controls' });
        for (const [id, textContent] of buttons) toolbar.append(Object.assign(document.createElement('button'), { id, type: 'button', textContent }));
        window.__obsUI = createObservabilityUI(document.getElementById('app'), { brand: 'Softmax', overview: true, toolbar });
        __obsUI.update(createDemoSnapshot());
    }""", buttons)
    below = """view => Math.abs(document.querySelector(view).getBoundingClientRect().top
        - document.querySelector('.obs-topbar').getBoundingClientRect().bottom) < 1"""
    # The controls that are cut off or covered.
    lost = """() => {
        const bar = document.querySelector('.obs-topbar'), end = bar.getBoundingClientRect().bottom;
        return [...bar.querySelectorAll('button, input')].filter(e => e.getClientRects().length).filter(e => {
            const r = e.getBoundingClientRect();
            return r.left < 0 || r.right > innerWidth || r.top < 0 || r.bottom > end
                || !e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
        }).map(e => e.id || e.textContent || e.className);
    }"""
    fits = "() => { const b = document.querySelector('.obs-topbar'); return b.scrollWidth <= b.clientWidth && b.scrollHeight <= b.clientHeight; }"

    # The smallest Mac window at the largest text size (`pageZoom` divides the CSS viewport).
    min_width, min_height = map(int, re.search(r'contentMinSize = NSSize\(width: (\d+), height: (\d+)\)', swift).groups())
    zoom = max(map(float, re.search(r'zoomSteps: \[CGFloat\] = \[([\d., ]+)\]', swift).group(1).split(',')))
    zoomed = int(min_width / zoom), int(min_height / zoom)

    def check(width, view, height=680):
        page.set_viewport_size({'width': width, 'height': height})
        page.wait_for_function(below, arg=view)
        assert page.evaluate(fits), (width, view)
        assert page.evaluate(lost) == [], (width, view, page.evaluate(lost))
        for _, text in buttons:
            expect(page.get_by_role('button', name=text, exact=True)).to_be_visible()
        if screenshots:
            page.screenshot(path=str(screenshots / f'host_{width}_{view[5:]}.png'))

    page.locator('.tp-grid').focus()
    page.keyboard.press('i')  # "Active only" stays in a narrow bar while it is on
    page.locator('.obs-topbar > button[aria-pressed]').click()  # "Paused" is wider than "Live"
    for view in ('.obs-table', '.obs-viewport'):
        for width in (720, 760, 1000):
            check(width, view)
        check(zoomed[0], view, zoomed[1])
        page.set_viewport_size({'width': 1000, 'height': 680})
        page.wait_for_function(below, arg=view)
        if view == '.obs-table':  # the filter narrows before the bar wraps
            assert page.evaluate("() => document.querySelector('.obs-topbar').offsetHeight") == 46
        # A wide window keeps the one row.
        page.set_viewport_size({'width': 1440, 'height': 900})
        page.wait_for_function("() => document.querySelector('.obs-topbar').offsetHeight === 46")
        page.wait_for_function(below, arg=view)
        page.locator('.obs-view-toggle').click()
    page.close()


def check_load_lens(browser, url, errors):
    """Load/Pure is on screen only while a coglet reports load."""
    page = browser.new_page(viewport={'width': 1440, 'height': 900})
    page.on('pageerror', lambda e: errors.append(str(e)))
    page.goto(url, wait_until='networkidle')
    group = page.locator('[aria-label="Load indicator lens"]')
    expect(group).to_be_visible()  # the demo reports load
    page.evaluate("""() => __obsUI.update({ scope: 'bare', edges: [],
        root: { id: 'r', label: 'r', kind: 'cogent', status: 'healthy' } })""")
    expect(group).to_be_hidden()
    page.evaluate("async () => __obsUI.update((await import('./demo-fixture.mjs')).createDemoSnapshot())")
    expect(group).to_be_visible()
    page.close()


def check_focus_return(browser, url, errors):
    """Closing the details with the keyboard gives the focus back to the table or the card."""
    page = browser.new_page(viewport={'width': 1440, 'height': 900})
    page.on('pageerror', lambda e: errors.append(str(e)))
    page.goto(url, wait_until='networkidle')
    close = page.locator('.sp-close')
    camera = lambda: page.evaluate("() => document.querySelector('svg.obs-canvas > g').getAttribute('transform')")
    card = page.locator('g.node-box[data-node-id="alpha"]')
    for key in ('Enter', 'Escape'):
        card.focus()
        page.keyboard.press('Enter')
        for _ in range(30):
            page.keyboard.press('ArrowLeft')  # the card is off screen now
        close.focus()
        page.evaluate("() => new Promise(requestAnimationFrame)")
        before = camera()
        page.keyboard.press(key)
        expect(page.locator('.obs-panel')).to_be_hidden()
        expect(card).to_be_focused()
        page.evaluate("() => new Promise(requestAnimationFrame)")
        assert camera() == before, key
        page.keyboard.press('f')
    page.locator('.obs-view-toggle').click()
    grid = page.locator('.tp-grid')
    for key in ('Enter', 'Escape'):
        grid.focus()
        page.keyboard.press('ArrowDown')
        page.keyboard.press('Enter')
        close.focus()
        page.keyboard.press(key)
        expect(page.locator('.obs-panel')).to_be_hidden()
        expect(grid).to_be_focused()
    page.close()


def check_large_fit(browser, url, errors):
    """Fit shows all of a large map in a narrow window, and zooming goes on from there."""
    page = browser.new_page(viewport={'width': 760, 'height': 520})
    page.on('pageerror', lambda e: errors.append(str(e)))
    page.goto(url, wait_until='networkidle')
    page.evaluate("""async () => {
        const { createObservabilityUI } = await import('./index.mjs');
        __obsUI.destroy();
        window.__obsUI = createObservabilityUI(document.getElementById('app'), { overview: true });
        const kids = Array.from({ length: 1000 }, (_, i) => ({ id: `c${i}`, label: `c${i}`, kind: 'coglet', status: 'running' }));
        __obsUI.update({ scope: 'large', edges: [], root: { id: 'r', label: 'r', kind: 'cogent', status: 'healthy',
            children: [{ id: 'g', label: 'g', kind: 'group', status: 'idle', children: kids }] } });
    }""")
    page.locator('.obs-view-toggle').click()  # an overview opens on the table
    frames = "() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))"
    zoom = "() => +document.querySelector('svg.obs-canvas > g').getAttribute('transform').match(/scale\\((.*)\\)/)[1]"
    # The number of cards, and of those not wholly inside the viewport.
    cards = """() => {
        const v = document.querySelector('.obs-viewport').getBoundingClientRect();
        const all = [...document.querySelectorAll('.node-box > rect.frame')].map(e => e.getBoundingClientRect());
        return [all.length, all.filter(r => !r.width || r.left < v.left || r.right > v.right || r.top < v.top || r.bottom > v.bottom).length];
    }"""

    def wheel(delta):
        page.evaluate("""d => document.querySelector('.obs-viewport').dispatchEvent(
            new WheelEvent('wheel', { deltaY: d, clientX: 380, clientY: 260, bubbles: true, cancelable: true }))""", delta)
        page.evaluate(frames)
        return page.evaluate(zoom)

    page.evaluate(frames)
    assert page.evaluate(cards) == [1002, 0], page.evaluate(cards)  # the overview's own fit
    page.keyboard.press('+')
    page.keyboard.press('f')
    page.wait_for_timeout(400)
    assert page.evaluate(cards) == [1002, 0], page.evaluate(cards)
    fit = page.evaluate(zoom)
    assert fit < 0.14, fit
    step = wheel(-50)
    assert abs(step / fit - 1.116) < 0.01, (fit, step)  # exp(50 * 0.0022), no jump to 14%
    assert abs(wheel(50) - fit) <= 0.0002, fit
    assert abs(wheel(120) - fit) <= 0.0002, fit  # out ends at Fit
    page.close()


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
                page.locator('g.node-box[data-node-id="alpha"]').click(position={'x': 50, 'y': 18}, modifiers=['Shift'])
                expect(page.locator('.obs-sel-pill')).to_contain_text('2 selected')
                page.mouse.click(40, 120)
                expect(page.locator('.obs-panel')).to_be_hidden()

                # The table: one row per coglet, sorted, filtered, folded and walked with the keyboard.
                page.locator('.obs-view-toggle').click()
                grid = page.locator('.tp-grid')
                expect(grid).to_be_visible()
                expect(page.locator('.obs-viewport')).to_be_hidden()
                expect(grid).to_have_attribute('role', 'treegrid')
                page.evaluate("""() => {
                    const kid = i => ({ id: `k${i}`, label: `w${i}`, kind: 'coglet', status: i ? 'running' : 'faulted',
                        stats: { at: 1000, steps: i, failed: i % 2, busySeconds: i / 10, waiting: 0 } });
                    const lane = l => ({ id: `lane${l}`, label: `lane${l}`, kind: 'group', status: 'idle',
                        children: Array.from({ length: 250 }, (_, i) => kid(l * 250 + i)) });
                    window.__many = () => __obsUI.update({ scope: 'many', edges: [], root: { id: 'r', label: 'r', kind: 'cogent',
                        status: 'healthy', children: [0, 1, 2, 3].map(lane) } });
                    __many();
                }""")
                # It opens as a tree, folded so far that it fits, and a branch says that something in it fails.
                expect(grid).to_have_attribute('aria-rowcount', '6')
                lane0 = page.locator('.tp-row[data-node-id="lane0"]')
                expect(lane0).to_have_attribute('aria-expanded', 'false')
                expect(lane0).to_contain_text('FAULT')
                expect(page.locator('.obs-statusbar')).to_contain_text('1000 shown')
                lane0.locator('.tp-fold').click()
                expect(grid).to_have_attribute('aria-rowcount', '256')
                page.evaluate('__many()')
                expect(grid).to_have_attribute('aria-rowcount', '256')  # an update folds nothing again
                expect(page.locator('.obs-panel')).to_be_hidden()
                # With a filter nothing is folded. The row found with it stays in view without it.
                box = page.locator('.tp-filter')
                box.fill('w997')
                expect(page.locator('.tp-row[data-node-id="lane3"]')).to_have_attribute('aria-expanded', 'true')
                page.locator('.tp-row[data-node-id="lane3"] .tp-fold').click()
                box.press('Enter')
                page.keyboard.press('End')
                box.press('Escape')
                expect(page.locator('.tp-row[data-node-id="k997"]')).to_be_visible()
                expect(grid).to_have_attribute('aria-rowcount', '506')
                # An update that puts the row in a new folder does not take it out of view.
                page.evaluate("""() => { const kids = Array.from({ length: 50 }, (_, i) => ({ id: `m${i}`, label: `m${i}`, kind: 'coglet', status: 'running' }));
                    window.__moved = inside => __obsUI.update({ scope: 'moved', edges: [], root: { id: 'r', label: 'r', kind: 'cogent', status: 'healthy',
                        children: inside ? [{ id: 'team', label: 'team', kind: 'group', status: 'idle', children: kids }, { id: 'x', label: 'x', kind: 'coglet', status: 'idle' }] : kids } });
                    __moved(false); }""")
                grid.focus()
                page.keyboard.press('End')
                at = page.locator('.tp-row.cursor').get_attribute('data-node-id')
                page.evaluate('__moved(true)')
                expect(page.locator('.tp-row.cursor')).to_have_attribute('data-node-id', at)
                page.evaluate('__many()')
                page.get_by_role('button', name='List', exact=True).click()
                expect(grid).to_have_attribute('role', 'grid')
                expect(grid).to_have_attribute('aria-rowcount', '1001')
                assert page.locator('.tp-body .tp-row').count() < 80, 'only the rows on screen exist'
                # In the order they are seen: rows are placed by a transform, not by their order in the page.
                names = lambda: page.evaluate("""() => [...document.querySelectorAll('.tp-body .tp-row')]
                    .sort((a, b) => a.ariaRowIndex - b.ariaRowIndex).slice(0, 3).map(r => r.querySelector('.tp-name').textContent)""")
                page.locator('[data-sort="steps"]').click()
                assert names() == ['w999', 'w998', 'w997'], names()
                page.locator('[data-sort="steps"]').click()
                assert names() == ['w0', 'w1', 'w2'], names()
                page.keyboard.press('End')  # the heading gave the focus to the table
                active = lambda: page.evaluate("() => document.getElementById(document.activeElement.getAttribute('aria-activedescendant'))?.dataset.nodeId")
                assert active() == 'k999', active()
                box, last = grid.bounding_box(), page.locator('.tp-row[data-node-id="k999"]').bounding_box()
                assert last['y'] >= box['y'] and last['y'] + last['height'] <= box['y'] + box['height'] + 1, (box, last)
                page.keyboard.press('Enter')
                expect(page.locator('.sp-address')).to_have_text('r.lane3.w999')
                page.evaluate('__many()')
                expect(page.locator('.tp-row.selected')).to_have_attribute('data-node-id', 'k999')
                # An update moves neither the cursor nor the focus in the panel.
                page.keyboard.press('ArrowUp')
                page.evaluate('__many()')
                assert active() == 'k998', active()
                up = page.locator('.obs-panel button', has_text='Up to lane3')
                up.focus()
                page.evaluate('__many()')
                expect(up).to_be_focused()
                grid.focus()
                page.keyboard.press('Escape')
                expect(page.locator('.obs-panel')).to_be_hidden()
                page.keyboard.press('Home')
                ring = page.evaluate("() => { const cs = getComputedStyle(document.activeElement); return { style: cs.outlineStyle, width: parseFloat(cs.outlineWidth) }; }")
                assert ring['style'] == 'solid' and ring['width'] >= 1, ring
                page.keyboard.press('t')
                expect(grid).to_have_attribute('role', 'treegrid')
                page.keyboard.press('Home')
                page.keyboard.press('*')  # opens the rest
                expect(grid).to_have_attribute('aria-rowcount', '1006')
                page.keyboard.press('ArrowDown')
                page.keyboard.press('ArrowLeft')
                expect(page.locator('.tp-row.cursor')).to_have_attribute('aria-expanded', 'false')
                expect(page.locator('.tp-row.cursor')).to_contain_text('+250')
                page.keyboard.press('ArrowRight')
                expect(page.locator('.tp-row.cursor')).to_have_attribute('aria-expanded', 'true')
                page.keyboard.press('t')
                page.keyboard.press('/')
                page.keyboard.type('lane2 w51')
                expect(grid).to_have_attribute('aria-rowcount', '11')
                page.keyboard.press('Escape')
                expect(grid).to_have_attribute('aria-rowcount', '1001')
                page.locator('.tp-chips button[data-group="failing"]').click()
                expect(page.locator('.tp-body .tp-row')).to_have_count(1)
                page.locator('.tp-chips button[data-group="failing"]').click()
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'table.png'))
                # Each column shows a number, a sparkline or both, for one time window; the browser keeps the choice.
                spark = browser.new_page(viewport={'width': 1600, 'height': 800})
                spark.on('pageerror', lambda e: errors.append(str(e)))
                spark.goto(page.url)
                spark.evaluate("""async () => {
                    const { createObservabilityUI } = await import('./index.mjs');
                    __obsUI.destroy();
                    window.asked = []; window.away = false;
                    const at = 1_800_000_000_000, step = 180_000;
                    window.ui = createObservabilityUI(document.getElementById('app'), { overview: true,
                        loadTrends: async (window_) => {
                            asked.push(window_);
                            if (window_ === '6h' || window.away) throw new Error('away');
                            if (window_ === '24h') return { error: 'x' };
                            return { step, count: 20, end: at + step, now: at + step / 2, since: at - 5 * step, nodes: { a: { steps: Array(20).fill(3) } } };
                        } });
                    const kid = (id, n) => ({ id, label: id, kind: 'coglet', status: 'running', stats: { at: at + n * 5000, steps: 50 + n, failed: 0, busySeconds: n, waiting: 0 } });
                    window.poll = n => ui.update({ scope: 's', edges: [], root: { id: 'r', label: 'r', kind: 'cogent', status: 'healthy', children: [kid('a', n), kid('b', 0)] } });
                    poll(0);
                }""")
                bars = lambda row, key: spark.locator(f'.tp-row[data-node-id="{row}"] .tp-line.{key} path')
                expect(bars('a', 'rate')).to_have_count(2)
                assert bars('a', 'rate').last.get_attribute('d').count('M') == 6, 'nothing is drawn from before there were numbers'
                expect(bars('b', 'rate')).to_have_count(1)
                expect(bars('r', 'rate')).to_have_count(2)  # a folder adds up what is in it
                expect(spark.locator('.tp-sums .tp-line.rate path')).to_have_count(2)
                spark.locator('.tp-grid').focus()
                spark.keyboard.press('w')
                expect(spark.locator('[data-window="6h"]')).to_have_attribute('aria-pressed', 'true')
                spark.evaluate('poll(1)')
                expect(bars('a', 'rate')).to_have_count(1)  # the host did not say, so the page begins to count: no growth yet
                spark.keyboard.press('w')
                expect(spark.locator('[data-window="24h"]')).to_have_attribute('aria-pressed', 'true')
                expect(spark.locator('.obs-error-banner')).to_have_count(0)  # an answer that makes no sense does no harm
                spark.keyboard.press('w'); spark.keyboard.press('w')
                expect(bars('a', 'rate')).to_have_count(2)
                assert spark.evaluate('asked') == ['1h', '6h', '24h', '5m']
                spark.evaluate('{ const now = performance.now.bind(performance); window.later = 0; performance.now = () => now() + later; away = true; later = 200_000; poll(2); }')
                expect(bars('a', 'rate')).to_have_count(1)  # bars of long ago are not drawn as those of now
                spark.evaluate('away = false; later = 400_000; poll(3)')
                expect(bars('a', 'rate')).to_have_count(2)
                head = spark.locator('.tp-head [role="columnheader"]:has-text("STEP/M")')
                wide = head.bounding_box()['width']
                spark.keyboard.press('c')
                spark.locator('[data-pick="rate:number"]').click()
                assert spark.evaluate('document.activeElement.dataset.pick') == 'rate:number', 'the focus stays'
                expect(bars('a', 'rate')).to_have_count(0)
                assert head.bounding_box()['width'] < wide - 40
                spark.locator('[data-pick="all:line"]').click()
                expect(spark.locator('.tp-row[data-node-id="a"] .tp-cell.steps .tp-line path')).to_have_count(2)
                expect(spark.locator('.tp-row[data-node-id="a"] .tp-cell.steps')).to_have_text('')
                spark.keyboard.press('Escape')
                expect(spark.locator('.tp-menu')).to_be_hidden()
                assert spark.evaluate("document.activeElement.className") == 'tp-grid', 'back to where it was opened from'
                assert spark.evaluate("localStorage.getItem('coglet-console-window')") == '1h'
                assert spark.evaluate("JSON.parse(localStorage.getItem('coglet-console-columns')).rate") == 'line'
                spark.close()
                # A paused table still has rows that are gone, and they open nothing.
                page.get_by_role('button', name='Live').click()
                page.evaluate("__obsUI.update({ scope: 'many', edges: [], root: { id: 'r', label: 'r', kind: 'cogent', status: 'healthy' } })")
                page.locator('.tp-body .tp-row').first.click()
                expect(page.locator('.tp-row.selected')).to_have_count(0)
                page.get_by_role('button', name='Paused').click()
                page.locator('.obs-view-toggle').click()
                page.reload(wait_until='networkidle')
                page.locator('.obs-view-toggle').click()
                expect(grid).to_have_attribute('role', 'grid')  # the choice of the list was kept
                page.locator('.obs-view-toggle').click()

                # Keyboard focus ring on toolbar controls; none on plain mouse focus.
                # (The mouse click above leaves focus on the toggle without a ring.)
                mouse_ring = page.evaluate("() => getComputedStyle(document.activeElement).outlineStyle")
                assert mouse_ring == 'none', mouse_ring
                page.locator('.obs-topbar button').first.focus()
                page.keyboard.press('Tab')
                ring = page.evaluate("() => { const cs = getComputedStyle(document.activeElement); return { style: cs.outlineStyle, width: parseFloat(cs.outlineWidth) }; }")
                assert ring['style'] == 'solid' and ring['width'] >= 2, ring
                # Canvas node cards are keyboard-reachable and show an SVG frame ring (stroke, not outline).
                node_ring = page.evaluate("""() => {
                    const g = document.querySelector('g.node-box'); g.focus();
                    const r = getComputedStyle(g.querySelector('rect.frame'));
                    return { tab: g.getAttribute('tabindex'), role: g.getAttribute('role'), focused: g.matches(':focus-visible'), dash: r.strokeDasharray, w: parseFloat(r.strokeWidth) };
                }""")
                assert node_ring['tab'] == '0' and node_ring['role'] == 'button' and node_ring['w'] == 3 and node_ring['dash'] != 'none', node_ring
                page.keyboard.press('Enter')  # keyboard activation opens the panel like a click
                expect(page.locator('.obs-panel')).to_be_visible()
                page.keyboard.press('Enter')
                expect(page.locator('.obs-panel')).to_be_hidden()

                # prefers-reduced-motion: wire flow and transitions are disabled.
                page.emulate_media(reduced_motion='reduce')
                motion = page.evaluate("""() => {
                    const panel = getComputedStyle(document.querySelector('.obs-panel'));
                    const btn = getComputedStyle(document.querySelector('.obs-root button'));
                    const flows = [...document.querySelectorAll('.wire-flow')].map(e => getComputedStyle(e));
                    return { panelT: parseFloat(panel.transitionDuration), btnT: parseFloat(btn.transitionDuration),
                             flowAnim: flows.every(c => c.animationName === 'none' || c.display === 'none') };
                }""")
                assert motion == {'panelT': 0, 'btnT': 0, 'flowAnim': True}, motion
                page.emulate_media(reduced_motion='no-preference')

                # Card drag updates world coordinates and connected wires without selecting.
                reset = page.locator('.obs-reset-layout')
                expect(reset).to_be_hidden()
                transform = ext_cli.get_attribute('transform')
                wires_before = page.locator('path.wire-base').evaluate_all("els => els.map(e => e.getAttribute('d'))")
                box = ext_cli.bounding_box()
                x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
                page.mouse.move(x, y)
                page.mouse.down()
                page.mouse.move(x + 60, y + 25, steps=8)
                page.evaluate("() => new Promise(requestAnimationFrame)")
                assert ext_cli.get_attribute('transform') != transform
                assert page.locator('path.wire-base').evaluate_all("els => els.map(e => e.getAttribute('d'))") != wires_before
                page.mouse.up()
                expect(page.locator('.obs-panel')).to_be_hidden()
                expect(reset).to_be_visible()
                reset.click()
                assert ext_cli.get_attribute('transform') == transform
                assert page.locator('path.wire-base').evaluate_all("els => els.map(e => e.getAttribute('d'))") == wires_before
                expect(reset).to_be_hidden()

                # Moving a container carries descendants by the same screen delta.
                alpha = page.locator('g.node-box[data-node-id="alpha"]')
                child = page.locator('g.node-box[data-node-id="alpha.rcv"]')
                a0, c0 = alpha.bounding_box(), child.bounding_box()
                page.mouse.move(a0['x'] + 30, a0['y'] + 8)
                page.mouse.down()
                page.mouse.move(a0['x'] + 55, a0['y'] + 28, steps=5)
                page.mouse.up()
                a1, c1 = alpha.bounding_box(), child.bounding_box()
                assert abs((a1['x'] - a0['x']) - (c1['x'] - c0['x'])) < 1
                assert abs((a1['y'] - a0['y']) - (c1['y'] - c0['y'])) < 1
                reset.click()

                # Drag handler + its scheduled frame do no geometry reads.
                # Measure callback execution, not display refresh interval.
                drag_perf = page.evaluate("""async () => {
                    const vp = document.querySelector('.obs-viewport');
                    const node = document.querySelector('[data-node-id="ext.cli"]');
                    const r = node.getBoundingClientRect(), x = r.x + 20, y = r.y + 10;
                    const orig = Element.prototype.getBoundingClientRect;
                    let reads = 0;
                    Element.prototype.getBoundingClientRect = function() { reads++; return orig.call(this); };
                    const dispatch = (type, px, py) => node.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId: 1, button: 0, buttons: type === 'pointerup' ? 0 : 1, clientX: px, clientY: py }));
                    const times = [], raf = window.requestAnimationFrame;
                    window.requestAnimationFrame = cb => raf.call(window, t => {
                        const start = performance.now(); cb(t); times.push(performance.now() - start);
                    });
                    try {
                        dispatch('pointerdown', x, y);
                        for (let i = 1; i <= 30; i++) {
                            await new Promise(resolve => raf.call(window, () => {
                                dispatch('pointermove', x + i * 2, y + i);
                                raf.call(window, resolve);
                            }));
                        }
                        dispatch('pointerup', x + 60, y + 30);
                    } finally {
                        Element.prototype.getBoundingClientRect = orig;
                        window.requestAnimationFrame = raf;
                    }
                    times.sort((a, b) => a - b);
                    return { reads, frames: times.length, medianMs: times[Math.floor(times.length / 2)] };
                }""")
                assert drag_perf['reads'] == 0, drag_perf
                assert drag_perf['frames'] >= 29, drag_perf
                assert drag_perf['medianMs'] < 8.33, drag_perf
                print(f'Drag callbacks: {drag_perf}')
                reset.click()

                # 3. Zero top-bar & statusbar right-readout truncation at 720px narrow width
                page.set_viewport_size({'width': 720, 'height': 680})
                assert not page.evaluate("() => { const t = document.querySelector('.obs-topbar'); return t.scrollWidth > t.clientWidth + 1; }")
                assert not page.evaluate("() => { const s = document.querySelector('.obs-statusbar > span:last-child'); return s.getBoundingClientRect().right > 720; }")
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'narrow_720.png'))
                page.set_viewport_size({'width': 1440, 'height': 900})
                page.keyboard.press('f')
                page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))")

                # Late `pointerenter` (layout moving under a stationary mouse) and `resize` events
                # re-read the viewport rect. Park the pointer inside the viewport, then wait for
                # both to go quiet so neither can land inside the measured window.
                page.mouse.move(720, 450)
                page.evaluate("""() => new Promise(done => {
                    const vp = document.querySelector('.obs-viewport');
                    let timer;
                    const arm = () => { clearTimeout(timer); timer = setTimeout(finish, 250); };
                    const ro = new ResizeObserver(arm);
                    const finish = () => {
                        ro.disconnect(); removeEventListener('resize', arm); vp.removeEventListener('pointerenter', arm); done();
                    };
                    addEventListener('resize', arm);
                    vp.addEventListener('pointerenter', arm);
                    ro.observe(vp);
                    arm();
                })""")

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
                # An exception wire is one painted in the theme's exception red.
                visible_exc = page.evaluate("""() => {
                    const hex = getComputedStyle(document.querySelector('.obs-root')).getPropertyValue('--exc-red').trim();
                    const red = `rgb(${[1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16)).join(', ')})`;
                    return [...document.querySelectorAll('path.wire-base')].filter(p => getComputedStyle(p).stroke === red && !p.classList.contains('wire-hidden')).length;
                }""")
                assert visible_exc >= 2, visible_exc

                # 8. Dark + Light theme resolution (prefers-color-scheme: light & explicit [data-theme])
                def sample_theme():
                    return page.evaluate("""() => {
                        const root = document.querySelector('.obs-root');
                        const card = document.querySelector('g.node-box[data-node-id="alpha"] > rect.frame');
                        const label = document.querySelector('g.node-box[data-node-id="alpha"] > text');
                        const parseRgb = (s) => (s.match(/\\d+/g) || [0, 0, 0]).slice(0, 3).map(Number);
                        const lum = ([r, g, b]) => {
                            const lin = [r, g, b].map(v => {
                                const c = v / 255;
                                return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
                            });
                            return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
                        };
                        const bgRgb = parseRgb(getComputedStyle(root).backgroundColor);
                        const cardRgb = parseRgb(getComputedStyle(card).fill);
                        const textRgb = parseRgb(getComputedStyle(label).fill);
                        const [lo, hi] = [lum(cardRgb), lum(textRgb)].sort((a, b) => a - b);
                        return {
                            bgLum: lum(bgRgb),
                            cardLum: lum(cardRgb),
                            contrast: (hi + 0.05) / (lo + 0.05),
                        };
                    }""")

                # A theme switch recolours the wires already drawn: no new snapshot in between.
                def sample_wires():
                    return page.evaluate("""() => {
                        const wire = document.querySelector('path.wire-base.wire-rest:not(.wire-hidden)');
                        const style = getComputedStyle(wire);
                        const arrow = document.querySelector(wire.getAttribute('marker-end').slice(4, -1) + ' > path');
                        return [style.stroke, getComputedStyle(arrow).fill, style.opacity];
                    }""")

                page.emulate_media(color_scheme='dark')
                dark_wires = sample_wires()
                page.emulate_media(color_scheme='light')
                light_wires = sample_wires()
                for stroke, arrow, _ in (dark_wires, light_wires):
                    assert stroke == arrow, (stroke, arrow)
                assert dark_wires[0] != light_wires[0], (dark_wires, light_wires)
                assert (dark_wires[2], light_wires[2]) == ('0.48', '0.75'), (dark_wires, light_wires)

                page.emulate_media(color_scheme='dark')
                dark_sample = sample_theme()
                assert dark_sample['bgLum'] < 0.05 and dark_sample['cardLum'] < 0.08, dark_sample
                assert dark_sample['contrast'] >= 4.5, dark_sample

                page.emulate_media(color_scheme='light')
                auto_light = sample_theme()
                assert auto_light['bgLum'] > 0.8 and auto_light['cardLum'] > 0.85, auto_light
                assert auto_light['contrast'] >= 4.5, auto_light
                if args.screenshots:
                    page.screenshot(path=str(args.screenshots / 'light_theme.png'))

                # Explicit ancestor [data-theme="dark"] overrides prefers-color-scheme: light
                page.evaluate("document.documentElement.dataset.theme = 'dark'")
                forced_dark = sample_theme()
                assert forced_dark['bgLum'] < 0.05 and forced_dark['contrast'] >= 4.5, forced_dark

                # Explicit .obs-root[data-theme="light"] overrides prefers-color-scheme: dark
                page.emulate_media(color_scheme='dark')
                page.evaluate("delete document.documentElement.dataset.theme; document.querySelector('.obs-root').dataset.theme = 'light'")
                forced_light = sample_theme()
                assert forced_light['bgLum'] > 0.8 and forced_light['contrast'] >= 4.5, forced_light
                page.evaluate("delete document.querySelector('.obs-root').dataset.theme")

                # 9. A live update keeps keyboard focus on the same card without moving the camera,
                # and leaves focus held outside the canvas alone.
                focus = page.evaluate("""async () => {
                    const { createDemoSnapshot } = await import('./demo-fixture.mjs');
                    const snapshot = createDemoSnapshot();
                    window.__obsUI.update(snapshot);
                    const card = () => document.querySelector('g.node-box[data-node-id="ext.cli"]');
                    const camera = () => document.querySelector('svg.obs-canvas > g').getAttribute('transform');
                    const before = card();
                    before.focus();  // may bring the card into view; only the updates must not move
                    const cameraBefore = camera();
                    window.__obsUI.update(snapshot);
                    const same = card() === before && document.activeElement === before;
                    snapshot.root.status = 'attention';  // drawn on the map, so this one draws it again
                    window.__obsUI.update(snapshot);
                    const kept = card() !== before && document.activeElement === card();
                    const still = camera() === cameraBefore;
                    const outside = document.querySelector('#import-btn');
                    outside.focus();
                    snapshot.root.status = 'healthy';
                    window.__obsUI.update(snapshot);
                    return { same, kept, still, outside: document.activeElement === outside };
                }""")
                assert focus == {'same': True, 'kept': True, 'still': True, 'outside': True}, focus

                # 10. A live update leaves the reader where they were in the panel.
                reading = page.evaluate("""async () => {
                    const { createDemoSnapshot } = await import('./demo-fixture.mjs');
                    const snapshot = createDemoSnapshot();
                    window.__obsUI.update(snapshot);
                    window.__obsUI.select('alpha.rcv');
                    const body = document.querySelector('.sp-body');
                    const filter = () => body.querySelector('.log-filter-input');
                    const before = filter();
                    before.focus({ preventScroll: true });
                    before.value = 'abc';
                    before.dispatchEvent(new Event('input'));
                    before.setSelectionRange(1, 2);
                    body.scrollTop = 120;
                    const top = body.scrollTop;
                    // Without news about it, the panel is not even drawn again.
                    window.__obsUI.update(snapshot);
                    const same = filter() === before;
                    const find = n => (n.id === 'alpha.rcv' ? n : (n.children || []).map(find).find(Boolean));
                    find(snapshot.root).description = 'News';
                    window.__obsUI.update(snapshot);
                    const after = filter();
                    const typed = after !== before && document.activeElement === after
                        && after.value === 'abc' && after.selectionStart === 1 && after.selectionEnd === 2;
                    const kept = top > 0 && body.scrollTop === top;
                    // Another node is read from the top, also after the panel was closed.
                    window.__obsUI.select('alpha.wd');
                    const other = body.scrollTop === 0;
                    body.scrollTop = 120;
                    const scrolled = body.scrollTop > 0;
                    window.__obsUI.clearSelection();
                    window.__obsUI.select('alpha.rcv');
                    const reopened = scrolled && body.scrollTop === 0;
                    window.__obsUI.clearSelection();
                    return { same, typed, kept, other, reopened };
                }""")
                assert reading == {'same': True, 'typed': True, 'kept': True, 'other': True, 'reopened': True}, reading

                # 11. A node the host selects is drawn, inside a compact container too.
                for node in ('alpha.rcv', 'alpha.wd'):
                    page.evaluate("id => window.__obsUI.select(id)", node)
                    page.wait_for_timeout(400)
                    shown = page.evaluate("""id => {
                        const card = document.querySelector(`[data-node-id="${id}"]`);
                        let opacity = 1;
                        for (let e = card; e; e = e.parentElement) opacity *= +getComputedStyle(e).opacity;
                        return opacity > 0.9 && card.getBoundingClientRect().width > 0;
                    }""", node)
                    assert shown, node
                page.evaluate("() => window.__obsUI.clearSelection()")

                # 12. Panels are resized by dragging an edge, or with the keys, and keep their size.
                def drag(edge, dx, dy):
                    box = edge.bounding_box()
                    x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
                    page.mouse.move(x, y)
                    page.mouse.down()
                    page.mouse.move(x + dx / 2, y + dy / 2)
                    page.evaluate("s => window.__obsUI.update(s)", snap)  # an update meanwhile does not end it
                    page.mouse.move(x + dx, y + dy)
                    page.mouse.up()
                snap = page.evaluate("async () => (await import('./demo-fixture.mjs')).createDemoSnapshot()")
                size = lambda sel, side: round(page.locator(sel).bounding_box()[side])
                page.evaluate("s => { window.__obsUI.update(s); window.__obsUI.select('alpha.rcv'); }", snap)
                page.wait_for_timeout(400)
                side = page.get_by_role('separator', name='Width of the details')
                mini, camera = page.locator('.obs-minimap .obs-edge'), page.locator('.obs-minimap rect').last.get_attribute('x')
                assert size('.obs-panel', 'width') == 408
                drag(side, -150, 0)
                assert size('.obs-panel', 'width') == 558
                drag(mini, 92, 0)
                assert (size('.obs-minimap', 'width'), size('.obs-minimap', 'height')) == (276, 156)
                assert page.locator('.obs-minimap rect').last.get_attribute('x') == camera, 'the map stays where it is'
                logs = page.get_by_role('separator', name='Height of the logs')
                logs.scroll_into_view_if_needed()
                before = size('.log-list', 'height')
                drag(logs, 0, 60)
                assert size('.log-list', 'height') == before + 60
                # A smaller window leaves the map its room; the size is back in the larger one.
                wide = page.viewport_size
                drag(side, -3000, 0)
                page.set_viewport_size({'width': 1000, 'height': 600})
                assert size('.obs-panel', 'width') == 668
                page.set_viewport_size(wide)
                assert size('.obs-panel', 'width') == wide['width'] - 332
                side.dblclick()
                drag(side, -150, 0)
                # The table has the same panel, next to it.
                page.locator('.obs-view-toggle').click()
                table = lambda: size('.obs-table', 'width')
                assert (size('.obs-panel', 'width'), table() + 570) == (570, page.viewport_size['width'])
                drag(side, -3000, 0)
                assert table() == 320
                side.focus()
                page.keyboard.press('ArrowRight')
                assert table() == 340
                page.reload(wait_until='networkidle')
                page.evaluate("window.__obsUI.select('alpha.rcv')")
                page.wait_for_timeout(400)
                if not page.locator('.obs-table').is_visible():
                    page.locator('.obs-view-toggle').click()
                assert table() == 340
                side.dblclick()
                assert size('.obs-panel', 'width') == 420
                assert not page.evaluate("Object.keys(localStorage).includes('coglet-console--side')")

                check_load_lens(browser, url, errors)
                check_focus_return(browser, url, errors)
                check_host_toolbar(browser, url, errors, args.screenshots)
                check_large_fit(browser, url, errors)

                assert not errors, errors
                print(f'PASS observability-ui E2E (wheel gbrCalls=0, median={zoom_perf["medianMs"]:.3f}ms, excWires={visible_exc})')
            finally:
                browser.close()
    finally:
        server.shutdown()
        server.server_close()


if __name__ == '__main__':
    main()
