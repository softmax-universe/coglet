"""Host-defined inspector tabs through the public UI in Chromium."""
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
              const {createDemoSnapshot} = await import('./demo-fixture.mjs');
              window.__obsUI.destroy();
              window.snapshot = createDemoSnapshot();
              window.visible = true; window.clean = 0; window.requests = []; window.revision = 0;
              window.ui = createObservabilityUI(document.getElementById('app'), {
                onViewAction() {},
                inspectorTabs: [{key:'host', label:'<img src=x>',
                  available: ({nodes}) => visible && nodes.length === 1,
                  revision: () => revision,
                  render: ({signal, onCleanup}) => {
                    onCleanup(() => { clean++; });
                    return new Promise(resolve => requests.push({resolve, signal}));
                  }}, {key:'multi', label:'Multiple', available: ({nodes}) => nodes.length > 1,
                    render: ({nodes}) => [{type:'kv', items:[['Selected', nodes.length]]}]}]
              });
              ui.update(snapshot); ui.select('alpha.mgr');
              window.answer = (i, text) => requests[i].resolve([{type:'action',id:'go',label:text}]);
            }""")
            overview = page.get_by_role('tab', name='Overview', exact=True)
            host = page.get_by_role('tab', name='<img src=x>', exact=True)
            # Even a configured unavailable tab must not rebuild selected built-in text.
            page.evaluate('visible = false; ui.update(snapshot)')
            page.evaluate('''() => {
              const body = document.querySelector('.sp-body');
              window.kept = [...body.children];
              const text = [...body.querySelectorAll('h3')].find(e => e.getClientRects().length && e.textContent.trim());
              const range = document.createRange(); range.selectNodeContents(text);
              getSelection().removeAllRanges(); getSelection().addRange(range);
              window.selectedText = getSelection().toString();
              window.anchor = getSelection().anchorNode;
              ui.update(structuredClone(snapshot)); ui.update(snapshot);
            }''')
            assert page.evaluate('selectedText.length > 0 && getSelection().toString() === selectedText && getSelection().anchorNode === anchor'), page.evaluate('({selectedText, now:getSelection().toString(), kept:kept.map((e,i)=>e===document.querySelector(".sp-body").children[i])})')
            assert page.evaluate('kept.every((e, i) => e === document.querySelector(".sp-body").children[i])')
            page.evaluate('visible = true; ui.update(snapshot)')
            overview.focus()
            overview.press('End')
            expect(host).to_be_focused()
            expect(host).to_have_attribute('aria-selected', 'true')
            expect(page.locator('.host-inspector-tab')).to_have_text('Loading…')
            # The slow first render survives repeated public normalization/model replacements.
            page.evaluate('for (let i = 0; i < 4; i++) ui.update(structuredClone(snapshot))')
            assert page.evaluate('requests.length') == 1
            assert not page.evaluate('requests[0].signal.aborted')
            page.evaluate("answer(0, '<script>literal</script>')")
            expect(page.locator('.host-inspector-tab')).to_have_text('<script>literal</script>')
            expect(page.locator('.host-inspector-tab script, .inspector-tabs img')).to_have_count(0)
            host.press('ArrowRight')
            expect(overview).to_be_focused()
            assert page.evaluate('clean') == 1
            overview.press('ArrowLeft')
            expect(host).to_be_focused()
            host.press('Home')
            expect(overview).to_be_focused()
            host.click()
            page.evaluate("answer(2, 'Control')")
            control = page.locator('.host-inspector-tab').get_by_role('button', name='Control', exact=True)
            expect(control).to_be_visible()
            control.focus()
            page.evaluate('visible = false; ui.update(snapshot)')
            expect(overview).to_have_attribute('aria-selected', 'true')
            expect(overview).to_be_focused()
            expect(page.locator('.host-inspector-tab')).to_have_count(0)
            page.evaluate("answer(1, 'STALE'); visible = true; ui.update(snapshot)")
            expect(page.locator('.sp-body')).not_to_contain_text('STALE')
            host.click()
            page.evaluate('ui.update(structuredClone(snapshot)); ui.update(snapshot)')
            assert not page.evaluate('requests[3].signal.aborted')
            assert page.evaluate('requests.length') == 4
            # Explicit dependencies outside the selected nodes invalidate pending results.
            page.evaluate('revision++; ui.update(snapshot)')
            assert page.evaluate('requests[3].signal.aborted')
            page.evaluate("answer(3, 'STALE MODEL'); answer(4, 'New model')")
            expect(page.locator('.host-inspector-tab')).to_have_text('New model')
            current = page.locator('.host-inspector-tab').get_by_role('button', name='New model', exact=True)
            current.focus()
            page.evaluate('ui.update(structuredClone(snapshot)); ui.update(snapshot)')
            expect(current).to_be_focused()
            assert page.evaluate('requests.length') == 5
            page.evaluate("document.querySelector('[data-node-id=\"alpha.run\"]').dispatchEvent(new MouseEvent('click', {bubbles:true, shiftKey:true}))")
            multi = page.get_by_role('tab', name='Multiple', exact=True)
            expect(multi).to_be_visible()
            expect(host).to_be_hidden()
            multi.click()
            expect(page.locator('.host-inspector-tab')).to_contain_text('2')
            page.evaluate("ui.select('alpha.run')")
            host.click()
            page.evaluate('ui.destroy()')
            assert page.evaluate('requests[5].signal.aborted')
            page.evaluate("answer(5, 'AFTER DESTROY')")
            expect(page.locator('.host-inspector-tab')).to_have_count(0)
            # Default dependencies also work through the public API, without a revision callback.
            page.evaluate("""() => {
              requests = []; clean = 0;
            }""")
            page.evaluate("""async () => {
              const {createObservabilityUI} = await import('./index.mjs');
              ui = createObservabilityUI(document.getElementById('app'), { inspectorTabs: [{
                key:'host', label:'Default', render: ({signal,onCleanup}) => {
                  onCleanup(() => clean++);
                  return new Promise(resolve => requests.push({resolve,signal}));
                }
              }] });
              ui.update(snapshot); ui.select('alpha.mgr');
            }""")
            page.get_by_role('tab', name='Default', exact=True).click()
            page.evaluate('for (let i=0; i<4; i++) ui.update(structuredClone(snapshot))')
            assert page.evaluate('requests.length === 1 && !requests[0].signal.aborted && clean === 0')
            page.evaluate("answer(0, 'Default result')")
            expect(page.locator('.host-inspector-tab')).to_have_text('Default result')
            page.evaluate("""() => {
              function change(n) { if(n.id === 'alpha.mgr') n.status = 'changed'; (n.children || []).forEach(change); }
              change(snapshot.root); ui.update(snapshot);
            }""")
            assert page.evaluate('requests[0].signal.aborted && clean === 1 && requests.length === 2')
            page.evaluate('ui.destroy()')
            assert not errors, errors
            browser.close()
            print('PASS host inspector tabs: keyboard, literal data, availability, focus, replacement and cleanup')
    finally:
        server.shutdown()


if __name__ == '__main__':
    main()
