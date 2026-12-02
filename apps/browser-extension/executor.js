import {BridgeError, allowedURL} from './bridge.js';

// Fixed-code isolated-world entry point. Every phase targets the same Chromium
// document ID, not whichever page happens to occupy the tab after an await.
export function createDOMExecutor(api, policyForTab) {
  return async (tabId, message, documentId) => {
    const frame = await api.webNavigation.getFrame({tabId, frameId: 0});
    if (!frame?.documentId || documentId && frame.documentId !== documentId) throw new BridgeError('conflict');
    if (message.op !== 'stop') allowedURL(frame.url, policyForTab(tabId) || {});
    const target = {tabId, documentIds: [documentId || frame.documentId]};
    if (message.op !== 'stop') {
      await api.scripting.executeScript({target, world: 'MAIN', files: ['intercept.js']});
      await api.scripting.executeScript({target, world: 'ISOLATED', files: ['content.js']});
    }
    // Revocation may reach a now-blocked origin. Only stop an existing executor;
    // never install page-world interception or a new DOM executor there.
    const [response] = await api.scripting.executeScript({target, world: 'ISOLATED',
      func: async m => m.op === 'stop' ? (globalThis.SoftmaxDOM ? globalThis.SoftmaxDOM(m) : {result: {}}) : globalThis.SoftmaxDOM(m), args: [message]});
    if (response?.result?.error) throw new BridgeError(response.result.error.code, response.result.error.message);
    if (!response?.result || !('result' in response.result)) throw new BridgeError('unavailable');
    return response.result.result;
  };
}
