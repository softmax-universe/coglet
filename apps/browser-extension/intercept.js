// Host-owned MAIN-world intercept. Injected only onto http(s) task tabs.
// Wraps form.submit, fetch/XHR mutating methods, and alert/confirm/prompt so the
// isolated-world batch fence can see delayed page-world side effects. No guest code.
(() => {
  if (globalThis.__softmaxIntercept) return;
  globalThis.__softmaxIntercept = true;
  const root = () => document.documentElement;
  const fenced = () => root()?.getAttribute('data-softmax-batch') === '1';
  const markDialog = (name) => {
    try { root()?.setAttribute('data-softmax-dialog', name); } catch { /* detached */ }
  };

  const origSubmit = HTMLFormElement.prototype.submit;
  HTMLFormElement.prototype.submit = function () {
    if (fenced()) return;
    const ev = new Event('submit', { bubbles: true, cancelable: true });
    if (!this.dispatchEvent(ev)) return;
    return origSubmit.apply(this, arguments);
  };

  const origFetch = window.fetch;
  if (typeof origFetch === 'function') {
    window.fetch = function (input, init) {
      const method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
      if (fenced() && !['GET', 'HEAD', 'OPTIONS'].includes(method)) {
        return Promise.reject(new TypeError('softmax-blocked'));
      }
      return origFetch.apply(this, arguments);
    };
  }

  const origOpen = XMLHttpRequest.prototype.open;
  const origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, ...rest) {
    this.__softmaxMethod = String(method || 'GET').toUpperCase();
    return origOpen.apply(this, [method, ...rest]);
  };
  XMLHttpRequest.prototype.send = function (...rest) {
    if (fenced() && this.__softmaxMethod && !['GET', 'HEAD', 'OPTIONS'].includes(this.__softmaxMethod)) {
      this.abort();
      return;
    }
    return origSend.apply(this, rest);
  };

  function wrapDialog(name, failValue) {
    const orig = window[name];
    if (typeof orig !== 'function') return;
    window[name] = function (...args) {
      markDialog(name);
      if (fenced()) return failValue;
      return orig.apply(this, args);
    };
  }
  wrapDialog('alert', undefined);
  wrapDialog('confirm', false);
  wrapDialog('prompt', null);

  window.addEventListener('beforeunload', (event) => {
    if (!fenced()) return;
    markDialog('beforeunload');
    event.preventDefault();
    event.returnValue = '';
  });
})();
