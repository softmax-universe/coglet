"""Fleet table integration: marks belong to a scope; the host owns the window."""
from test_browser import launch_browser, start_server
from playwright.sync_api import sync_playwright


def check_summary_and_teardown(page):
    page.evaluate("""async () => {
        const { createTable } = await import('./table.mjs');
        const { normalizeSnapshot } = await import('./model.mjs');
        localStorage.clear();
        localStorage.setItem('coglet-console-columns', JSON.stringify({ waiting: 'line' }));
        const media = matchMedia('(max-width: 760px)'), listeners = new Set();
        const nativeMatchMedia = window.matchMedia.bind(window);
        const add = media.addEventListener.bind(media), remove = media.removeEventListener.bind(media);
        media.addEventListener = (type, fn, ...args) => { if (type === 'change') listeners.add(fn); add(type, fn, ...args); };
        media.removeEventListener = (type, fn, ...args) => { if (type === 'change') listeners.delete(fn); remove(type, fn, ...args); };
        window.matchMedia = query => query === media.media ? media : nativeMatchMedia(query);
        const probe = window.fleetProbe = { reads: 0, changes: 0, listeners, tables: [] };
        add('change', () => probe.changes++);
        const mount = () => {
            const host = document.createElement('div'); document.body.append(host);
            const table = createTable(host, { fleet: { actions: [], rowHeight: () => {
                probe.reads++; return media.matches ? 30 : 22;
            } } });
            host.append(table.toolbar); table.show(true);
            table.render(normalizeSnapshot({ scope: 'summary', root: { id: 'one', label: 'one', kind: 'coglet',
                cogletType: 'coglet', status: 'running', stats: { at: 1000, waiting: 7 } } }), true);
            probe.tables.push(table);
            return host;
        };
        probe.host = mount();
        probe.mount = mount;
    }""")
    # Persisted Line must still leave a visible number in the compact fleet summary.
    summary = page.locator('.tp-run .tp-sums > span').filter(has_text='waiting')
    assert summary.locator('b').inner_text() == '7'
    assert summary.locator('b').is_visible()
    assert page.evaluate('fleetProbe.listeners.size') == 1
    page.set_viewport_size({'width': 700, 'height': 900})
    page.wait_for_function('fleetProbe.changes === 1')
    assert page.evaluate("fleetProbe.tables[0].element.style.getPropertyValue('--tp-row')") == '30px'
    reads = page.evaluate("""() => {
        fleetProbe.tables[0].destroy();
        // A second mount must remove its own callback too, without retaining either table.
        fleetProbe.mount(); fleetProbe.tables[1].destroy();
        return fleetProbe.reads;
    }""")
    assert page.evaluate('fleetProbe.listeners.size') == 0
    page.set_viewport_size({'width': 1200, 'height': 900})
    page.wait_for_function('fleetProbe.changes === 2')
    assert page.evaluate('fleetProbe.reads') == reads
    assert page.locator('.tp-run').count() == 0


def main():
    server = start_server()
    try:
        with sync_playwright() as p:
            browser = launch_browser(p)
            probe = browser.new_page(viewport={'width': 1200, 'height': 900})
            probe.goto(f'http://127.0.0.1:{server.server_port}/')
            check_summary_and_teardown(probe)
            probe.close()
            page = browser.new_page()
            page.goto(f'http://127.0.0.1:{server.server_port}/')
            result = page.evaluate("""async () => {
                const { createTable } = await import('./table.mjs');
                const { normalizeSnapshot } = await import('./model.mjs');
                const host = document.createElement('div'); document.body.append(host);
                const state = { window: '24h' }, asked = [], sent = [], windows = [];
                const table = createTable(host, { fleet: { state, actions: [{ id: 'stop', label: 'Stop', key: 't' }],
                    onAction: (id, paths) => sent.push(paths) }, loadTrends: async w => { asked.push(w); return null; },
                    onWindow: w => windows.push(w) });
                document.body.append(table.toolbar); table.show(true);
                const model = scope => normalizeSnapshot({ scope, root: { id: 'same', label: 'same', kind: 'coglet',
                    cogletType: 'coglet', status: 'running', stats: { at: 1000, waiting: 0 } } });
                table.render(model('one'), true);
                state.marks.add('same'); table.render(model('one'));
                const before = !host.querySelector('.tp-marked').hidden;
                table.render(model('two'), true);
                const scope = { marks: state.marks.size, hidden: host.querySelector('.tp-marked').hidden };
                state.marks.add('same'); table.render(model('two'));
                table.render(null);
                host.querySelector('.tp-marked button')?.click();
                // Gone while paused: its mark must not outlive it when the held snapshot is applied.
                const two = ids => normalizeSnapshot({ scope: 'two', root: { id: 'root', label: 'root', kind: 'group',
                    children: ids.map(id => ({ id, label: id, kind: 'coglet', cogletType: 'coglet', status: 'running' })) } });
                const press = () => host.querySelector('[role$="grid"]').dispatchEvent(new KeyboardEvent('keydown', { key: 't', bubbles: true }));
                table.render(two(['gone', 'stays']), true);
                state.marks.add('gone'); table.render(two(['gone', 'stays']));
                table.setPaused(true); table.render(two(['stays']));
                const heldMarks = state.marks.size;
                table.setPaused(false);
                const resumedMarks = state.marks.size;
                press();
                const resumed = { held: heldMarks, marks: resumedMarks, sent: sent.flat().filter(id => id === 'gone') };
                sent.length = 0;
                table.render(null);
                // A host window reaches the details also with no history to load and nothing kept.
                localStorage.clear();
                const alone = [], second = createTable(document.createElement('div'), { fleet: { state: { window: '24h' }, actions: [] },
                    onWindow: w => alone.push(w) });
                const pressed = second.toolbar.querySelector('[data-window="24h"]').getAttribute('aria-pressed');
                return { resumed, alone, pressed, before, scope, empty: { marks: state.marks.size, hidden: host.querySelector('.tp-marked').hidden },
                    window: state.window, chosen: table.toolbar.querySelector('[data-window="24h"]').getAttribute('aria-pressed'), asked, windows, sent };
            }""")
            assert result['before'], result
            assert result['resumed'] == {'held': 1, 'marks': 0, 'sent': []}, result
            assert result['alone'] == ['24h'] and result['pressed'] == 'true', result
            assert result['scope'] == {'marks': 0, 'hidden': True}, result
            assert result['empty'] == {'marks': 0, 'hidden': True}, result
            assert result['window'] == '24h' and result['chosen'] == 'true', result
            assert result['asked'] and set(result['asked']) == {'24h'}, result
            assert result['windows'] == ['24h'] and not result['sent'], result
            browser.close()
    finally:
        server.shutdown()
    print('fleet scope and host window integration: PASS')


if __name__ == '__main__':
    main()
