"""Fleet table integration: marks belong to a scope; the host owns the window."""
from test_browser import launch_browser, start_server
from playwright.sync_api import sync_playwright


def main():
    server = start_server()
    try:
        with sync_playwright() as p:
            browser = launch_browser(p)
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
                return { before, scope, empty: { marks: state.marks.size, hidden: host.querySelector('.tp-marked').hidden },
                    window: state.window, chosen: table.toolbar.querySelector('[data-window="24h"]').getAttribute('aria-pressed'), asked, windows, sent };
            }""")
            assert result['before'], result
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
