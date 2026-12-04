import {BridgeError, allowedURL} from './bridge.js';

// Fixed-code isolated-world entry point. Every phase targets the same Chromium
// document ID, not whichever page happens to occupy the tab after an await.
export function createDOMExecutor(api, policyForTab) {
  // Revocation bypasses all work, but a successor resume/action must wait for
  // previously dispatched Stops. Chromium can defer an executeScript itself;
  // checking a generation only before that call cannot retract its late effect.
  const stops = new Map();
  return async (tabId, message, documentId, authorized) => {
    let complete, pending;
    if (message.op === 'stop') {
      pending = new Promise(resolve => { complete = resolve; });
      if (!stops.has(tabId)) stops.set(tabId, new Set());
      stops.get(tabId).add(pending);
    }
    const current = () => { if (authorized && !authorized()) throw new BridgeError('cancelled'); };
    try {
      if (message.op !== 'stop') await Promise.allSettled([...(stops.get(tabId) || [])]);
      current();
      const frame = await api.webNavigation.getFrame({tabId, frameId: 0});
      current();
      if (!frame?.documentId || documentId && frame.documentId !== documentId) throw new BridgeError('conflict');
      if (message.op !== 'stop') allowedURL(frame.url, policyForTab(tabId) || {});
      const target = {tabId, documentIds: [documentId || frame.documentId]};
      if (message.op !== 'stop') {
        await api.scripting.executeScript({target, world: 'MAIN', files: ['intercept.js']});
        current();
        await api.scripting.executeScript({target, world: 'ISOLATED', files: ['content.js']});
        current();
      }
      // Revocation may reach a now-blocked origin. Only stop an existing executor;
      // never install page-world interception or a new DOM executor there.
      const [response] = await api.scripting.executeScript({target, world: 'ISOLATED',
        func: async m => m.op === 'stop' ? (globalThis.SoftmaxDOM ? globalThis.SoftmaxDOM(m) : {result: {}}) : globalThis.SoftmaxDOM(m), args: [message]});
      if (response?.result?.error) throw new BridgeError(response.result.error.code, response.result.error.message);
      if (!response?.result || !('result' in response.result)) throw new BridgeError('unavailable');
      return response.result.result;
    } finally {
      if (complete) {
        stops.get(tabId)?.delete(pending);
        if (stops.get(tabId)?.size === 0) stops.delete(tabId);
        complete();
      }
    }
  };
}
