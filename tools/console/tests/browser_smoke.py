"""Real browser acceptance; owns and always tears down its server and Chrome."""
import argparse
import copy
import json
import re
import sys
import tempfile
import threading
from pathlib import Path

from playwright.sync_api import sync_playwright, expect
from browser_support import launch

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from server import BASE, make_server


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--screenshots',type=Path,default=BASE/'screenshots')
    args=parser.parse_args();args.screenshots.mkdir(parents=True,exist_ok=True)
    fixture=json.loads((BASE/'fixtures/demo.json').read_text())
    with tempfile.TemporaryDirectory(prefix='console-browser-') as temp:
        source=Path(temp)/'a-custom-topology.json';source.write_text(json.dumps(fixture))
        server=make_server(source,0);thread=threading.Thread(target=server.serve_forever);thread.start()
        try:
            with sync_playwright() as p:
                browser=launch(p)
                try:
                    page=browser.new_page(viewport={'width':1600,'height':1150},device_scale_factor=1)
                    errors=[];page.on('pageerror',lambda e:errors.append(str(e)))
                    external=[];page.on('request',lambda req:external.append(req.url) if not req.url.startswith(f'http://127.0.0.1:{server.server_port}/') else None)
                    page.goto(f'http://127.0.0.1:{server.server_port}');expect(page.locator('.region')).to_have_count(4)
                    expect(page.locator('[data-region="view-world"] [data-node="mac"]')).to_have_attribute('data-presence','aggregate')
                    expect(page.locator('[data-region="view-world"] [data-node="phone"]')).to_have_attribute('data-presence','absent')
                    expect(page.locator('[data-node="hub.router"]')).to_have_attribute('data-presence','attention')
                    assert page.locator('.signal').count()>0
                    # Kind determines structure, not a shared card with a different color.
                    for kind,body,details in [
                        ('runtime','.runtime-frame','.runtime-slot'),
                        ('coglet','.coglet-body','.component-pin'),
                        ('surface','.surface-panel','.io-port'),
                    ]:
                        node=page.locator(f'[data-kind="{kind}"]').first
                        assert node.locator(body).count()==1
                        assert node.locator(details).count()>0
                        for other in {'.runtime-frame','.coglet-body','.surface-panel'}-{body}:
                            assert node.locator(other).count()==0
                        if kind=='surface':assert node.locator('.surface-preview').count()==1
                        label=node.get_attribute('aria-label')
                        node.click();expect(page.locator('#detail-title')).to_have_text(label)
                        expect(node).to_have_class(re.compile(r'\bselected\b'))
                        expect(page.locator('#details')).to_contain_text(kind)
                        page.keyboard.press('Escape')
                        node.dblclick();expect(page.locator('.region')).to_have_count(5)
                        page.get_by_role('button',name='Close '+label,exact=True).click()
                        expect(page.locator('.region')).to_have_count(4)
                    page.locator('#fit').click()
                    print('PASS distinct runtime hosting frame / executable Coglet / surface preview + I/O ports; selection + drilldown for each')
                    page.screenshot(path=str(args.screenshots/'desktop.png'))
                    print('PASS initial Observatory / preview visuals / descendant presence / attention')

                    # Canvas pan, zoom buttons, pointer-centered wheel, and keyboard Fit.
                    initial=page.locator('#plane').get_attribute('style')
                    page.mouse.move(15,215);page.mouse.down();page.mouse.move(70,245,steps=4);page.mouse.up()
                    assert page.locator('#plane').get_attribute('style')!=initial
                    old_zoom=page.locator('#zoom').inner_text();page.locator('#plus').click()
                    assert page.locator('#zoom').inner_text()!=old_zoom
                    page.locator('#minus').click();assert page.locator('#zoom').inner_text()==old_zoom
                    page.mouse.move(15,215);page.mouse.wheel(0,-140)
                    page.wait_for_function('(old)=>document.querySelector("#zoom").textContent!==old',arg=old_zoom)
                    page.keyboard.press('f');assert page.locator('#zoom').inner_text()==old_zoom
                    print('PASS plane pan / zoom buttons + wheel / keyboard Fit')

                    # Concurrent levels open alongside parents, close views without changing data.
                    page.locator('[data-region="view-mac"] [data-node="mac.runtime"]').dblclick()
                    expect(page.locator('.region')).to_have_count(5)
                    expect(page.locator('[data-node="mac.voice"]')).to_have_attribute('data-presence','present')
                    page.locator('[data-node="mac.voice"]').click();expect(page.locator('#details')).to_contain_text('Synthetic step committed')
                    expect(page.locator('#details')).to_contain_text('mac.runtime');page.keyboard.press('Escape')
                    page.locator('[data-node="mac.voice"]').dblclick();expect(page.locator('.region')).to_have_count(6)
                    page.get_by_role('button',name='Close Voice',exact=True).click();expect(page.locator('.region')).to_have_count(5)
                    assert page.locator('[data-node="mac.voice"]').count()==1
                    page.locator('[data-node="mac.voice"]').focus();page.keyboard.press('Enter')
                    expect(page.locator('.region')).to_have_count(6)
                    page.get_by_role('button',name='Close Mac app runtime',exact=True).click()
                    expect(page.locator('.region')).to_have_count(5)
                    assert page.get_by_role('button',name='Close Voice',exact=True).count()==1
                    page.get_by_role('button',name='Close Voice',exact=True).click()
                    expect(page.locator('.region')).to_have_count(4)
                    print('PASS concurrent-level open/close / focused node Enter / parent close keeps child / physical identity + logs')

                    # Overlay never removes connections or synthetic flow.
                    flows=page.locator('.signal').count();nodes=page.locator('.node').count()
                    page.locator('#presence').click();expect(page.locator('#presence')).to_have_attribute('aria-pressed','false')
                    assert page.locator('.signal').count()==flows and page.locator('.node').count()==nodes
                    assert page.locator('.signal').first.evaluate('(e)=>getComputedStyle(e).animationName')=='flow'
                    page.locator('#presence').click()
                    page.keyboard.press('/');expect(page.locator('#query')).to_be_focused()
                    page.locator('#query').fill('dog.runtime');page.keyboard.press('Enter')
                    page.keyboard.press('Escape');expect(page.locator('[data-node="dog.motion"]')).to_have_attribute('data-presence','absent')
                    assert page.locator('[data-edge="e11"]').count()==1
                    print('PASS absent still flowing / overlay independent / keyboard search + Escape')

                    # Drag a title then round-trip the exact positions via exported topology.
                    page.locator('#reload').click();expect(page.locator('.region')).to_have_count(4)
                    region=page.locator('[data-region="view-world"]');before=region.evaluate('(e)=>[parseFloat(e.style.left),parseFloat(e.style.top)]')
                    box=region.locator('.region-title').bounding_box();assert page.locator('#viewport').evaluate('(e)=>[e.scrollLeft,e.scrollTop]')==[0,0];page.mouse.move(box['x']+30,box['y']+10);page.mouse.down();page.mouse.move(box['x']+90,box['y']+45,steps=8);page.mouse.up()
                    after=region.evaluate('(e)=>[parseFloat(e.style.left),parseFloat(e.style.top)]');assert after!=before
                    with page.expect_download() as info:page.locator('#export').click()
                    download=Path(temp)/'export.json';info.value.save_as(download)
                    exported=json.loads(download.read_text());record=next(r for r in exported['layout']['regions'] if r['id']=='view-world')
                    assert abs(record['x']-after[0])<0.001 and abs(record['y']-after[1])<0.001  # CSS serializes subpixels with limited precision.
                    assert exported['nodes']==fixture['nodes'] and exported['presence']==fixture['presence']
                    page.locator('#file').set_input_files(str(download));expect(page.locator('#source')).to_contain_text('IMPORTED')
                    assert page.locator('[data-region="view-world"]').evaluate('(e)=>[parseFloat(e.style.left),parseFloat(e.style.top)]')==after
                    assert json.loads(source.read_text())==fixture
                    print('PASS region drag export/import round trip / no source writes / close is view-only')

                    # A new custom assembly hierarchy and hostile text use only file edits.
                    custom=copy.deepcopy(fixture);custom['title']='Garden design from disk'
                    hostile='<img src=x onerror="window.pwned=1"> & <script>bad()</script>'
                    custom['nodes'][1]['label']=hostile
                    custom['nodes'].append({'id':'garden','kind':'assembly','label':'Garden planners','children':['factory'],'position':{'x':40,'y':340}})
                    custom['nodes'][0]['children'].append('garden')
                    source.write_text(json.dumps(custom));page.locator('#reload').click();expect(page.locator('#title')).to_have_text('Garden design from disk')
                    expect(page.locator('[data-node="mac"]')).to_have_attribute('aria-label',hostile)
                    page.locator('[data-node="mac"]').click();expect(page.locator('#detail-title')).to_have_text(hostile);expect(page.locator('#details')).to_contain_text('<img src=x')
                    assert page.locator('#details img,#details script').count()==0
                    assert page.evaluate('window.pwned') is None
                    page.keyboard.press('Escape');page.keyboard.press('/');page.locator('#query').fill('Garden planners');page.keyboard.press('Enter');page.keyboard.press('Escape')
                    assert page.locator('[data-node="factory"]').count()==2
                    print('PASS reload changed source / custom recursive grouping / hostile labels escaped')

                    # Invalid import clears every prior private detail and topology, recovery works.
                    page.locator('[data-node="mac"]').click()
                    page.locator('#file').set_input_files({'name':'bad.json','mimeType':'application/json','buffer':b'{"schemaVersion":1}'})
                    expect(page.locator('.region')).to_have_count(0);expect(page.locator('#inspector')).to_be_hidden();expect(page.locator('#details')).to_be_empty()
                    expect(page.locator('#source')).to_have_text('IMPORT ERROR · empty workspace');expect(page.locator('#status')).to_contain_text('Not imported')
                    page.locator('#reload').click();expect(page.locator('.region')).to_have_count(4)
                    source.write_text('not json');page.locator('#reload').click();expect(page.locator('.region')).to_have_count(0)
                    expect(page.locator('#source')).to_have_text('SOURCE ERROR · empty workspace')
                    source.write_text(json.dumps(fixture));page.locator('#reload').click();expect(page.locator('.region')).to_have_count(4)
                    print('PASS invalid import + source error clear stale topology/details / recovery')

                    # Model validators in the browser, including unknown distinct from absent.
                    checks=page.evaluate('''async (fixture)=>{const m=await import('/model.js');const out={};
                    const cases={refs:d=>d.edges[0].target='missing',cycle:d=>d.nodes.find(n=>n.id==='factory').children.push('cogent'),duplicate:d=>d.nodes.push(d.nodes[0]),attention:d=>d.presence.present.push(d.presence.attention),coords:d=>d.nodes[0].position.x=Infinity,types:d=>d.nodes[0].children.push('mac.voice')};
                    for(const [name,change] of Object.entries(cases)){const d=structuredClone(fixture);change(d);try{m.validate(d);out[name]=false;}catch{out[name]=true;}}
                    for(const raw of ['{"x":1,"x":2}', '[]', ' '.repeat(1000001)]){try{m.parseTopology(raw);out[raw.length]=false;}catch{out[raw.length]=true;}}
                    const u=structuredClone(fixture);u.presence={known:false,attention:null,present:[],limit:4};m.validate(u);out.unknown=m.presenceOf(u,'mac')==='unknown';return out;}''',fixture)
                    assert all(checks.values()),checks
                    unknown=copy.deepcopy(fixture);unknown['presence']={'known':False,'attention':None,'present':[],'limit':4}
                    unknown_path=Path(temp)/'unknown.json';unknown_path.write_text(json.dumps(unknown));page.locator('#file').set_input_files(str(unknown_path))
                    expect(page.locator('[data-node="mac"]')).to_have_attribute('data-presence','unknown')
                    page.locator('[data-node="mac"]').click();expect(page.locator('#details')).to_contain_text('unknown');page.keyboard.press('Escape')
                    page.locator('#reload').click();expect(page.locator('.region')).to_have_count(4)
                    print('PASS browser validation refs/cycles/IDs/types/coords/limits / unknown state distinct')

                    # Valid compact input must remain exportable when pretty whitespace exceeds the cap.
                    large=copy.deepcopy(fixture)
                    large['extra']=[[dict.fromkeys('abcdefghij',0) for _ in range(3500)] for _ in range(2)]
                    compact=json.dumps(large,separators=(',',':')).encode()
                    assert len(compact)<1_000_000<len(json.dumps(large,indent=2).encode())
                    page.locator('#file').set_input_files({'name':'compact.json','mimeType':'application/json','buffer':compact})
                    expect(page.locator('#source')).to_contain_text('IMPORTED')
                    with page.expect_download() as info:page.locator('#export').click()
                    exported_bytes=Path(info.value.path()).read_bytes()
                    assert len(exported_bytes)<=1_000_000 and json.loads(exported_bytes)==large
                    page.locator('#file').set_input_files({'name':'roundtrip.json','mimeType':'application/json','buffer':exported_bytes})
                    expect(page.locator('#source')).to_contain_text('IMPORTED')
                    # A document exactly at the cap fits until a newly opened region adds bytes.
                    near=copy.deepcopy(fixture);near['padding']=['x'*4000 for _ in range(240)]
                    near['tail']=''
                    size=len(json.dumps(near,separators=(',',':'),ensure_ascii=False).encode())
                    near['padding']+=['x'*4000 for _ in range((999_000-size)//4003)]
                    size=len(json.dumps(near,separators=(',',':'),ensure_ascii=False).encode())
                    near['tail']='x'*(1_000_000-size)
                    exact=json.dumps(near,separators=(',',':'),ensure_ascii=False).encode()
                    assert len(exact)==1_000_000
                    # The source route must not inflate accepted bytes before browser validation.
                    source.write_bytes(exact)
                    page.locator('#reload').click();expect(page.locator('.region')).to_have_count(4)
                    expect(page.locator('#source')).to_contain_text('SOURCE FILE')
                    assert page.request.get(f'http://127.0.0.1:{server.server_port}/topology').body()==exact
                    page.reload();expect(page.locator('.region')).to_have_count(4)
                    page.locator('#file').set_input_files({'name':'at-cap.json','mimeType':'application/json','buffer':exact})
                    expect(page.locator('#source')).to_contain_text('IMPORTED')
                    with page.expect_download() as info:page.locator('#export').click()
                    assert len(Path(info.value.path()).read_bytes())==1_000_000
                    page.locator('[data-region="view-mac"] [data-node="mac.runtime"]').dblclick()
                    downloads=[];page.on('download',lambda d:downloads.append(d))
                    page.locator('#export').click();expect(page.locator('#status')).to_contain_text('Not exported:')
                    assert not downloads
                    page.get_by_role('button',name='Close Mac app runtime',exact=True).click()
                    with page.expect_download():page.locator('#export').click()
                    source.write_text(json.dumps(fixture))
                    page.locator('#reload').click();expect(page.locator('.region')).to_have_count(4)
                    print('PASS compact export fallback / exact byte cap startup + reload / visible oversize error + recovery')

                    # Real 640-wide interaction and no page-level horizontal overflow.
                    page.set_viewport_size({'width':640,'height':960});page.locator('#fit').click()
                    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
                    page.locator('[data-node="mac"]').click();expect(page.locator('#inspector')).to_be_visible();page.keyboard.press('Escape')
                    page.locator('#help').click();expect(page.locator('#help-dialog')).to_be_visible();page.keyboard.press('Escape')
                    page.screenshot(path=str(args.screenshots/'640-wide.png'))
                    assert page.locator('iframe,textarea').count()==0
                    controls=page.locator('button').all_text_contents()
                    assert not any(x.lower() in {'stop','start','pause','terminal','run'} for x in controls)
                    assert not errors,errors
                    assert not external,external
                    print('PASS desktop + 640-wide screenshots / no runtime controls or fake terminal / no external requests or JS errors')
                finally:
                    browser.close()
        finally:
            server.shutdown();server.server_close();thread.join()
    print('ALL BROWSER ACCEPTANCE CHECKS PASSED')


if __name__=='__main__':main()
