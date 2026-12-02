import {BridgeError, allowedURL} from './bridge.js';

// Fixed-code isolated-world entry point. Every phase targets the same Chromium
// document ID, not whichever page happens to occupy the tab after an await.
export function createDOMExecutor(api, policyForTab) {
  return async (tabId, message, documentId) => {
    const frame = await api.webNavigation.getFrame({tabId, frameId: 0});
    if (!frame?.documentId || documentId && frame.documentId !== documentId) throw new BridgeError('conflict');
    if (message.op !== 'stop') allowedURL(frame.url, policyForTab(tabId) || {});
    const target = {tabId, documentIds: [documentId || frame.documentId]};
    await api.scripting.executeScript({target, world: 'MAIN', files: ['intercept.js']});
    await api.scripting.executeScript({target, world: 'ISOLATED', files: ['content.js']});
    const [response] = await api.scripting.executeScript({target, world: 'ISOLATED',
      func: async m => globalThis.SoftmaxDOM(m), args: [message]});
    if (response?.result?.error) throw new BridgeError(response.result.error.code, response.result.error.message);
    if (!response?.result || !('result' in response.result)) throw new BridgeError('unavailable');
    return response.result.result;
  };
}
