"""Opt-in host hooks, tabs, and declarative rendering Chromium acceptance."""
from playwright.sync_api import sync_playwright, expect
from test_browser import start_server, launch_browser


def main():
    server = start_server()
    try:
        with sync_playwright() as p:
            browser = launch_browser(p)
            page = browser.new_page(viewport={'width': 1440, 'height': 900})
            errors = []
            page.on('pageerror', lambda e: errors.append(str(e)))
            page.goto(f'http://127.0.0.1:{server.server_port}/example.html')
            page.evaluate("""async () => {
              const {createObservabilityUI} = await import('./index.mjs');
              const {createDemoSnapshot, demoCogletViews} = await import('./demo-fixture.mjs');
              window.mount = (hooks = false, freeform = false, empty = false) => {
                window.__obsUI.destroy();
                const snapshot = createDemoSnapshot();
                const queue = snapshot.root.children[0].children;
                // Walk rather than depending on fixture nesting.
                const walk = n => { if (empty) { n.telemetry = {}; n.ioContract = {}; } (n.children || []).forEach(walk); };
                walk(snapshot.root);
                window.calls = [];
                window.snapshot = snapshot;
                const pending = async () => { if (window.hold) await new Promise(resolve => { window.release = resolve; }); };
                const options = {cogletViews: demoCogletViews, allowFreeformEvents: freeform};
                if (hooks) Object.assign(options, {
                  onSendEvent: async (...args) => { calls.push(['send', ...args]); await pending(); if (window.fail) throw Error('private'); },
                  onJoinSession: async (...args) => { calls.push(['join', ...args]); await pending(); if (window.fail) throw Error('private'); },
                  onQueryMemories: async (...args) => { calls.push(['query', ...args]); if (window.fail) throw Error('private'); return window.memoryResult || []; },
                  onViewAction: async (...args) => { calls.push(['action', ...args]); await pending(); },
                });
                const ui = createObservabilityUI(document.getElementById('app'), options);
                window.__obsUI = ui; ui.update(snapshot);
              };
              window.select = id => document.querySelector(`[data-node-id="${id}"]`).dispatchEvent(new MouseEvent('click', {bubbles:true}));
              mount(); select('alpha.mgr');
            }""")
            expect(page.get_by_role('tab', name='Overview')).to_have_attribute('aria-selected', 'true')
            expect(page.locator('.io-contract summary')).to_contain_text('I/O Contract & Schemas')
            for title in ['Metrics', 'Events', 'Logs']:
                expect(page.locator('.sp-body').get_by_role('heading', name=title, exact=False)).to_be_visible()
            expect(page.locator('.send-event')).to_have_count(0)
            expect(page.get_by_role('button', name='Join Session', exact=False)).to_have_count(0)
            expect(page.locator('.sp-body').get_by_text('Merge queue', exact=True)).to_be_visible()
            assert page.locator('.card-badges .multi-pill').count() > 0
            page.get_by_role('tab', name='Patches', exact=True).click()
            expect(page.locator('.telemetry-bar')).to_be_hidden()
            page.locator('.patches-panel summary').first.click()
            expect(page.locator('.patch-diff').first).to_contain_text('--- a/config.json')
            page.get_by_role('tab', name='Memories', exact=True).click()
            expect(page.locator('.memories-panel')).to_contain_text('Queue policy')
            page.evaluate("select('alpha.run')")
            expect(page.get_by_role('tab', name='Overview')).to_have_attribute('aria-selected', 'true')
            expect(page.locator('.sp-body').get_by_text('LLM worker', exact=True)).to_be_visible()
            expect(page.get_by_role('button', name='Join Session', exact=False)).to_have_count(0)

            page.evaluate("mount(false, false, true); select('alpha.mgr')")
            page.get_by_role('tab', name='Patches', exact=True).click()
            expect(page.locator('.patches-panel')).to_contain_text('Patch history not provided by host')
            page.get_by_role('tab', name='Memories', exact=True).click()
            expect(page.locator('.memories-panel')).to_contain_text('Memory access not enabled by host')

            page.evaluate("mount(true, false, true); select('alpha.run')")
            page.locator('.send-event summary').click()
            expect(page.get_by_role('button', name='Send', exact=True)).to_be_disabled()
            expect(page.locator('.send-event')).to_contain_text('No inbound event contract declared')
            page.get_by_role('button', name='Join Session', exact=False).click()
            expect(page.locator('.sp-actions')).to_contain_text('Session joined')
            assert page.evaluate('calls[0]') == ['join', 'Acme.Alpha.Pipeline.Runner', 'alpha-session-1']
            page.get_by_role('tab', name='Memories', exact=True).click()
            page.get_by_role('searchbox', name='Memory query').fill('policy')
            page.get_by_role('button', name='Query memories', exact=True).click()
            expect(page.locator('.memories-panel')).to_contain_text('No memories')
            assert page.evaluate('calls.at(-1)') == ['query', 'Acme.Alpha.Pipeline.Runner', 'policy']
            page.evaluate("window.memoryResult = [{id:'x', content:'<img src=x onerror=alert(1)>'}]")
            page.get_by_role('button', name='Query memories', exact=True).click()
            expect(page.locator('.memories-panel pre')).to_have_text('<img src=x onerror=alert(1)>')
            expect(page.locator('.memories-panel img')).to_have_count(0)
            page.evaluate('window.fail = true')
            page.get_by_role('button', name='Query memories', exact=True).click()
            expect(page.locator('.memories-panel')).to_contain_text('Memory query failed')
            page.evaluate('window.fail = false')

            page.evaluate("mount(true); select('alpha.rcv')")
            page.locator('.send-event summary').click()
            assert page.locator('[aria-label="Event type"] option').count() > 0
            event_type = page.get_by_label('Event type').input_value()
            page.get_by_label('Event payload').fill('invalid')
            page.get_by_role('button', name='Send', exact=True).click()
            expect(page.locator('.send-event')).to_contain_text('Event payload must be valid JSON')
            assert page.evaluate('calls.length') == 0
            page.get_by_label('Event payload').fill('{"hello":"world"}')
            page.get_by_role('button', name='Send', exact=True).click()
            expect(page.locator('.send-event')).to_contain_text('Event sent')
            assert page.evaluate('calls[0]') == ['send', 'Acme.Alpha.Pipeline.Receiving', event_type, {'hello': 'world'}]
            page.evaluate('window.fail = true')
            page.get_by_role('button', name='Send', exact=True).click()
            expect(page.locator('.send-event')).to_contain_text('Send event failed')
            page.evaluate('window.fail = false')

            page.evaluate("mount(true, true, true); select('alpha.run')")
            page.locator('.send-event summary').click()
            page.get_by_label('Event type').fill('custom.event')
            page.get_by_role('button', name='Send', exact=True).click()
            expect(page.locator('.send-event')).to_contain_text('Event sent')
            assert page.evaluate('calls[0][2]') == 'custom.event'

            # Pending dispatch survives tab rerenders and prevents duplicate host writes.
            page.evaluate("mount(true); select('alpha.run'); window.hold = true")
            page.get_by_role('button', name='Join Session', exact=False).click()
            page.get_by_role('tab', name='Patches', exact=True).click()
            expect(page.get_by_role('button', name='Join Session', exact=False)).to_be_disabled()
            page.evaluate("document.querySelector('.sp-actions button:last-of-type').click()")
            assert page.evaluate('calls.length') == 1
            page.evaluate('window.hold = false; release()')
            expect(page.get_by_role('button', name='Join Session', exact=False)).to_be_enabled()

            page.evaluate("mount(true, true, true); select('alpha.run'); window.hold = true")
            page.locator('.send-event summary').click()
            page.get_by_label('Event type').fill('custom')
            page.get_by_role('button', name='Send', exact=True).click()
            page.get_by_role('tab', name='Patches', exact=True).click()
            # The drawer of the same node stays open, with its draft.
            expect(page.locator('.send-event')).to_have_attribute('open', '')
            expect(page.get_by_label('Event type')).to_have_value('custom')
            expect(page.get_by_role('button', name='Send', exact=True)).to_be_disabled()
            page.evaluate("document.querySelector('.send-event form').requestSubmit()")
            assert page.evaluate('calls.length') == 1
            page.evaluate('window.hold = false; release()')
            expect(page.get_by_role('button', name='Send', exact=True)).to_be_enabled()

            page.evaluate("""() => {
              const runner = snapshot.root.children[0].children.flatMap(n => [n, ...(n.children || [])]).find(n => n.id === 'alpha.run');
              runner.sessions = Array.from({length:60}, (_,i) => ({id:'session-'+i}));
              __obsUI.update(snapshot);
            }""")
            page.set_viewport_size({'width': 1280, 'height': 720})
            page.get_by_role('tab', name='Memories', exact=True).click()
            assert page.get_by_role('tab', name='Memories', exact=True).bounding_box()['y'] < 650
            assert page.locator('.sp-body').bounding_box()['y'] < 650

            # Producers return descriptors, not DOM. Malformed entries cannot inject elements.
            result = page.evaluate("""async () => {
              const {renderDescriptors} = await import('./panel.mjs');
              const raw = document.createElement('img');
              const wrap = renderDescriptors([raw, {type:'html', html:'<img>'},
                {type:'kv', title:'<script>', items:[['<img>', '<svg>']]},
                {type:'pills', items:['<img>', raw]}, {type:'table', columns:['<x>'], rows:[['<y>']]},
                {type:'action', id:'bad', label:'<iframe>', onClick:() => {throw Error('must not run')}}], {address:'x'});
              document.body.append(wrap);
              wrap.querySelector('button').click();
              const result = [wrap.querySelectorAll('img,script,iframe,svg').length, wrap.textContent, wrap.querySelector('button').disabled];
              wrap.remove(); return result;
            }""")
            assert result[0] == 0 and '<script>' in result[1] and result[2]
            assert not errors, errors
            browser.close()
            print('PASS observability-ui tabs, declarative views and opt-in host hooks')
    finally:
        server.shutdown()


if __name__ == '__main__':
    main()
