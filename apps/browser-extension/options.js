import {originOf} from './bridge.js';
document.querySelector('form').addEventListener('submit', async e => {
  e.preventDefault();
  try {
    const origin = originOf(document.querySelector('#origin').value);
    const ok = await chrome.permissions.request({origins: [`${origin}/*`]});
    document.querySelector('#status').textContent = ok ? `Allowed ${origin}. Also enable it in Softmax Settings.` : 'Permission not granted.';
  } catch { document.querySelector('#status').textContent = 'Enter an http(s) origin.'; }
});
