// Host-owned fixed code, injected only in Chromium's ISOLATED world.
// No eval, Function, page-script injection, or guest-authored selectors/code.
(() => {
  if (globalThis.SoftmaxDOM) return;
  let refs = new Map(), reverse = new WeakMap(), seq = null, count = 0, stopped = false, generation = 0;
  const prepared = new Map();
  // webNavigation receipts can arrive after an already-dispatched injection.
  // Sample the browser-owned Navigation entry inside the isolated executor too.
  // URL equality misses same-URL push/replace and URL ABA; entry ID alone misses
  // traversal back to an old entry, so keep a local committed-event revision.
  let navigationRevision = 0, navigationFence = null;
  globalThis.navigation?.addEventListener('currententrychange', () => { navigationRevision++; });
  function currentNavigation() {
    const id = globalThis.navigation?.currentEntry?.id;
    return typeof id === 'string' && id.length ? `${id}:${navigationRevision}` : null;
  }
  function navigationCurrent(expected) {
    if (!expected || !currentNavigation()) fail('permission_denied');
    if (expected !== currentNavigation()) fail('conflict');
  }
  // Fence the capture interval, including an ABA mutation (credential inserted
  // then removed) and a different Document at the same URL. No pixels leave the
  // worker unless both checks return the same isolated-world token.
  const documentToken = crypto.randomUUID();
  let visualRevision = 0;
  const visualObserver = new MutationObserver(() => { visualRevision++; });
  visualObserver.observe(document, {subtree: true, childList: true, attributes: true, characterData: true});
  addEventListener('scroll', () => { visualRevision++; }, true);
  addEventListener('resize', () => { visualRevision++; }, true);
  function effectState(el) {
    const form = el?.form || el?.closest('form');
    // This stays inside the isolated world: no form payload or raw HTML crosses the bridge.
    return JSON.stringify({url: location.href, target: el ? [el.localName, rawName(el), el.getAttribute('href'), el.getAttribute('type'), el.getAttribute('formaction')] : null,
      form: form ? [form.action, form.method, form.target, [...form.elements].filter(e => !secure(e)).map(e => [e.name, e.value, e.checked, e.disabled])] : null});
  }
  const sensitiveWords = /\b(send|post|publish|submit|buy|pay|purchase|checkout|place order|book|transfer|delete|remove|archive|authorize|grant|sign in)\b/i;
  const secureSelector = 'input[type="password"],input[type="file"],[autocomplete="current-password"],[autocomplete="new-password"],[autocomplete="one-time-code"],[autocomplete^="cc-"],[autocomplete*="webauthn"],[data-passkey],[role="dialog"]';
  function fail(code = 'permission_denied') { const e = new Error(code); e.code = code; throw e; }
  function secure(el) {
    if (!el) return false;
    const ac = (el.getAttribute?.('autocomplete') || '').toLowerCase().split(/\s+/);
    return el.matches?.(secureSelector) || ac.some(t => ['current-password','new-password','one-time-code','webauthn'].includes(t) || t.startsWith('cc-')) ||
      /password|passkey|one.time.code|verification.code|security.code|two.factor|2fa|otp/i.test(
        [el.id, el.getAttribute?.('name'), el.getAttribute?.('aria-label')].filter(Boolean).join(' ')) ||
      !!el.closest?.('[data-passkey],[role="dialog"], [autocomplete="one-time-code"]');
  }
  function rawName(el) { return (el.getAttribute('aria-label') || el.innerText || el.getAttribute('placeholder') || el.getAttribute('alt') || '').trim(); }
  function name(el) { return bounded(rawName(el), 256).text; }
  function interactive(el) { return el.matches('a,button,input,select,textarea,[role="button"],[role="link"],[contenteditable="true"]'); }
  function control(el) { return el?.closest('a,button,input,select,textarea,form,[role="button"],[role="link"],[contenteditable="true"]') || el; }
  function protectedTarget(el) {
    for (let cur = el; cur; cur = cur.parentElement) if (secure(cur)) return true;
    return false;
  }
  function barrier(el, sensitiveOrigin, commit) {
    if (!el || !el.isConnected || protectedTarget(el)) fail();
    const target = control(el);
    if (target.localName === 'iframe' || el.closest('iframe')) fail();
    if (!commit && (sensitiveOrigin && interactive(target) ||
      target.localName === 'form' || target.matches('button:not([type]),button[type="submit"],input[type="submit"],input[type="image"]') ||
      sensitiveWords.test(rawName(target)))) fail();
    return target;
  }
  function ref(el) {
    if (!reverse.has(el)) { const r = `e${++count}`; reverse.set(el, r); refs.set(r, el); }
    return reverse.get(el);
  }
  function resolve(r) { const el = refs.get(r); if (!el?.isConnected) fail('conflict'); return el; }
  function reset(n) {
    if (seq !== n) { seq = n; navigationFence = currentNavigation(); refs = new Map(); reverse = new WeakMap(); count = 0; document.documentElement.removeAttribute('data-softmax-dialog'); }
    // A snapshot with the old native sequence must not re-authorize an entry
    // that changed before the worker received its navigation event.
    else if (navigationFence && currentNavigation() !== navigationFence) fail('conflict');
  }
  function bounded(text, bytes) {
    const enc = new TextEncoder(), buffer = enc.encode(text);
    let end = Math.min(bytes, buffer.length);
    // Back up only over an incomplete UTF-8 scalar, preserving real U+FFFD.
    while (end < buffer.length && end > 0 && (buffer[end] & 0xc0) === 0x80) end--;
    return {text: new TextDecoder('utf-8', {fatal: true}).decode(buffer.subarray(0, end)), truncated: end < buffer.length};
  }
  function safeText(root) {
    const clone = root.cloneNode(true);
    clone.querySelectorAll('script,style,noscript,iframe,input,textarea,select,[contenteditable],'+secureSelector).forEach(e => e.remove());
    // Never extract credential-like nodes under an alternate spelling or type.
    clone.querySelectorAll('*').forEach(e => { if (secure(e)) e.remove(); });
    return clone;
  }
  async function execute(m) {
    if (m.op === 'stop') {
      stopped = true; generation++; refs.clear(); reverse = new WeakMap(); prepared.clear();
      // Retain the counter within a navigation: a revoked ref must not alias a
      // fresh element after resume, and both lookup directions must be cleared.
      document.documentElement.removeAttribute('data-softmax-batch'); return {};
    }
    if (m.op === 'resume') {
      // Resume is a new native execution incarnation even in the same Document.
      // An earlier prepared token must never become usable again without Stop.
      stopped = false; generation++; prepared.clear(); return {};
    }
    if (stopped) fail('cancelled');
    const admittedGeneration = generation;
    if (m.op === 'snapshot') {
      reset(m.nav_seq);
      const max = m.max_nodes || 128, nodes = [];
      // All node labels derive from redacted clones, never parent innerText over an OTP prompt.
      const candidates = document.querySelectorAll('a,button,input,select,textarea,h1,h2,h3,p,[role],[contenteditable="true"]');
      let matched = 0;
      for (const el of candidates) {
        const redacted = protectedTarget(el);
        const clean = redacted ? null : safeText(el);
        const label = redacted ? '[redacted]' : name(clean);
        if (m.query && !label.toLowerCase().includes(m.query.toLowerCase())) continue;
        matched++;
        if (nodes.length >= max) continue;
        const role = bounded(el.getAttribute('role') || ({a:'link',button:'button',input:'textbox',textarea:'textbox',select:'combobox'}[el.localName]) || el.localName, 64).text;
        const node = {ref: ref(el), role, name: label, interactive: interactive(el), disabled: !!el.disabled};
        if (!redacted && el.matches('input,textarea,select')) node.value = bounded(String(el.value || ''), 1024).text;
        nodes.push(node);
      }
      return {nodes, truncated: matched > max};
    }
    if (m.op === 'extract') {
      reset(m.nav_seq);
      const root = safeText(document.body);
      let text;
      if (m.mode === 'links') text = [...root.querySelectorAll('a[href]')].flatMap(a => {
        try { const u = new URL(a.getAttribute('href'), location.href); if (!['http:','https:'].includes(u.protocol)) return [];
          u.username=''; u.password=''; u.search=''; u.hash=''; return [`${name(a)}\t${u.href}`]; } catch { return []; }
      }).join('\n');
      else if (m.mode === 'tables') text = [...root.querySelectorAll('tr')].map(tr => [...tr.querySelectorAll('th,td')].map(c => c.textContent.trim()).join('\t')).join('\n');
      else text = (root.querySelector('article,main') || root).textContent.trim();
      return bounded(text, m.max_bytes);
    }
    if (m.op === 'screenshot_check') {
      // Fail closed rather than ever returning credential or cross-frame pixels.
      if (typeof globalThis.chrome?.dom?.openOrClosedShadowRoot !== 'function') fail();
      // Hidden credential fields can become visible through CSS without a DOM
      // mutation. Refuse shadow trees (including closed ones) and custom elements.
      if ([...document.querySelectorAll('*')].some(e => secure(e) ||
        ['iframe','object','embed'].includes(e.localName) || e.localName.includes('-') ||
        chrome.dom.openOrClosedShadowRoot(e))) fail();
      if (visualObserver.takeRecords().length) visualRevision++;
      const token = `${documentToken}:${currentNavigation()}:${visualRevision}:${innerWidth}:${innerHeight}:${scrollX}:${scrollY}`;
      if (m.token !== undefined && m.token !== token) fail('conflict');
      return {token};
    }
    if (seq !== m.nav_seq) fail('conflict');
    const admittedNavigation = navigationFence;
    navigationCurrent(admittedNavigation);
    const step = m.step;
    if (!step || typeof step.kind !== 'string') fail('invalid_argument');
    const commit = m.op === 'commit' || m.op === 'prepare';
    // Chromium does not expose a native-dialog accept API to this extension.
    // Never turn clearing our diagnostic marker into a fabricated acceptance.
    if (step.kind === 'accept_dialog') fail(commit ? 'unsupported' : 'dialog');
    let el;
    if (step.ref) el = resolve(step.ref);
    if (step.kind === 'press_key') el = document.activeElement;
    if (step.kind === 'dismiss_banner') {
      const match = /^(close|dismiss|reject(?: all)?|no thanks|not now|got it|accept cookies)$/i;
      // Resolve before the common barrier and consent preparation, not during
      // dispatch: origin/submit policy and prepared target identity apply here too.
      el = [...document.querySelectorAll('button,a,[role="button"]')].find(b =>
        match.test(rawName(b)) && !protectedTarget(b) && !sensitiveWords.test(rawName(b)) && !b.closest('form'));
      if (!el?.isConnected) fail('not_found');
    }
    let pointer = null;
    if (['click_at','drag_at'].includes(step.kind)) {
      // Coordinate control is forbidden on sensitive origins regardless of the
      // hit node's inferred role: a plain div can own irreversible event handlers.
      if (m.sensitive_origin && !commit) fail();
      const point = (x,y) => {
        if (![x,y].every(n => Number.isInteger(n) && n >= 0 && n <= 10000)) fail('invalid_argument');
        const px = Math.min(innerWidth - 1, x * innerWidth / 10000), py = Math.min(innerHeight - 1, y * innerHeight / 10000);
        const hits = document.elementsFromPoint(px,py);
        if (hits.some(e => e.localName === 'iframe' || protectedTarget(e))) fail();
        return {el: hits[0], x:px, y:py};
      };
      const start = point(step.x_milli, step.y_milli); el = start.el;
      const end = step.kind === 'drag_at' ? point(step.to_x_milli, step.to_y_milli) : start;
      if (step.kind === 'drag_at') barrier(end.el, m.sensitive_origin, commit);
      pointer = {start, end};
    }

    if (step.kind === 'upload' && !commit) fail();
    if (el) barrier(el, m.sensitive_origin, commit);
    if (step.kind === 'press_key' && /^(Enter|Return| |Space)$/i.test(step.key) &&
      (el?.closest('form') || interactive(el))) { if (!commit) fail(); }
    const form = el?.form || el?.closest('form');
    const destination = form ? ` → ${new URL(form.action, location.href).origin} (${form.method.toUpperCase()})` : '';
    const description = el ? bounded(`${el.localName}: ${name(safeText(el))}${destination}`, 256).text : step.kind;
    if (m.op === 'prepare') {
      const token = crypto.randomUUID();
      prepared.clear();
      prepared.set(token, {el, state: effectState(el), generation, step: JSON.stringify(step)});
      return {target: description, token};
    }
    if (m.op === 'commit') {
      const p = prepared.get(m.resolved?.token); prepared.delete(m.resolved?.token);
      if (!p || p.el !== el || p.state !== effectState(el) || p.generation !== generation || p.step !== JSON.stringify(step)) fail('conflict');
    }
    // Page-world delayed submit/fetch/XHR see this flag via intercept.js until stop or navigation.
    let submitted = false;
    const guard = e => { submitted = true; e.preventDefault(); e.stopImmediatePropagation(); };
    if (!commit) {
      document.documentElement.setAttribute('data-softmax-batch', '1');
      document.addEventListener('submit', guard, true);
    } else {
      document.documentElement.removeAttribute('data-softmax-batch');
    }
    try {
      switch (step.kind) {
        case 'click': case 'click_at': el.click(); break;
        case 'hover': el.dispatchEvent(new MouseEvent('mouseover', {bubbles:true})); break;
        case 'check': if (!el.matches('input[type="checkbox"],input[type="radio"]')) fail('invalid_argument'); el.click(); break;
        case 'type':
          if (!el.matches('input,textarea') || typeof step.text !== 'string' || step.text.length > 4096) fail('invalid_argument');
          Object.getOwnPropertyDescriptor(el.localName === 'textarea' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype,'value').set.call(el, step.text);
          el.dispatchEvent(new Event('input', {bubbles:true})); break;
        case 'select':
          if (!el.matches('select') || ![...el.options].some(o => o.value === step.option)) fail('invalid_argument');
          el.value = step.option; el.dispatchEvent(new Event('change', {bubbles:true})); break;
        case 'scroll':
          if (!Number.isInteger(step.dy_px) || Math.abs(step.dy_px)>100000) fail('invalid_argument');
          (el || window).scrollBy(0, step.dy_px); break;
        case 'press_key': {
          if (!['Tab','Escape','ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Enter','Return','Space',' '].includes(step.key)) fail('invalid_argument');
          if (step.key === 'Tab') {
            const list = [...document.querySelectorAll('a,button,input,select,textarea,[tabindex]:not([tabindex="-1"])')]
              .filter(e => !e.disabled && e.getClientRects().length);
            const i = Math.max(0, list.indexOf(el));
            (list[i + 1] || list[0])?.focus();
          } else if (commit && /^(Enter|Return)$/i.test(step.key) && form) {
            form.requestSubmit();
          } else {
            el.dispatchEvent(new KeyboardEvent('keydown', {key:step.key, bubbles:true}));
            el.dispatchEvent(new KeyboardEvent('keyup', {key:step.key, bubbles:true}));
          }
          break;
        }
        case 'wait_for': {
          if (!Number.isInteger(step.timeout_ms) || step.timeout_ms<0 || step.timeout_ms>10000) fail('invalid_argument');
          const deadline = Date.now() + step.timeout_ms;
          while (!safeText(document.body).textContent.includes(step.text)) {
            if (stopped || admittedGeneration !== generation) fail('cancelled');
            navigationCurrent(admittedNavigation);
            if (Date.now() >= deadline) fail('deadline_exceeded');
            await new Promise(r => setTimeout(r, 25));
          }
          break;
        }
        case 'submit':
          if (!commit) fail();
          if (!form) fail('invalid_argument');
          form.requestSubmit(); break;
        case 'drag_at':
          if (!pointer) fail('invalid_argument');
          pointer.start.el.dispatchEvent(new MouseEvent('mousedown', {bubbles:true, clientX: pointer.start.x, clientY: pointer.start.y}));
          pointer.end.el.dispatchEvent(new MouseEvent('mousemove', {bubbles:true, clientX: pointer.end.x, clientY: pointer.end.y}));
          pointer.end.el.dispatchEvent(new MouseEvent('mouseup', {bubbles:true, clientX: pointer.end.x, clientY: pointer.end.y}));
          break;
        case 'dismiss_banner': el.click(); break;
        case 'upload':
          fail('unsupported');
        default: fail('invalid_argument');
      }
      await new Promise(r => setTimeout(r, 0));
      if (stopped || admittedGeneration !== generation) fail('cancelled');
      // A freshly authorized click may itself navigate. Its receipt is not a
      // second dispatch; reject stale entry identity BEFORE effects, not after
      // an authorized commit already caused the navigation.
      if (!commit) navigationCurrent(admittedNavigation);
      if (submitted) fail();
      if (document.documentElement.getAttribute('data-softmax-dialog')) fail('dialog');
      return {};
    } finally {
      if (!commit) document.removeEventListener('submit', guard, true);
      else document.documentElement.setAttribute('data-softmax-batch', '1');
    }
  }
  globalThis.SoftmaxDOM = async m => {
    try { return {result: await execute(m)}; }
    catch (e) { return {error: {code: e.code || 'internal', message: e.code || 'DOM operation failed'}}; }
  };
})();
