import {BrowserBridge, BridgeError} from './bridge.js';
let port;
const send = message => {
  if (!port) return;
  if (message.result?.__privateFrame) {
    port.postMessage({type: 'frame', id: message.id, data_url: message.result.__privateFrame});
    port.postMessage({id: message.id, result: {}});
  } else port.postMessage(message);
};
const dom = async (tabId, message) => {
  await chrome.scripting.executeScript({target: {tabId}, world: 'MAIN', files: ['intercept.js']});
  await chrome.scripting.executeScript({target: {tabId}, world: 'ISOLATED', files: ['content.js']});
  const [response] = await chrome.scripting.executeScript({target: {tabId}, world: 'ISOLATED',
    func: async m => globalThis.SoftmaxDOM(m), args: [message]});
  if (response?.result?.error) throw new BridgeError(response.result.error.code, response.result.error.message);
  if (!response?.result || !('result' in response.result)) throw new BridgeError('unavailable');
  return response.result.result;
};
const bridge = new BrowserBridge(chrome, send, dom);
// Persisted state deliberately does NOT resume automation after an MV3 worker restart.
// Reconnection requires the host to begin a fresh turn. Existing orphan tabs are left
// visible rather than risking deletion of a user tab without proven ownership.
function connect() {
  if (port) return;
  port = chrome.runtime.connectNative('com.softmax.browser');
  port.onMessage.addListener(m => bridge.run(m));
  port.onDisconnect.addListener(() => {
    void chrome.runtime.lastError;
    port = null; void bridge.stop('extension_disconnected');
    chrome.action.setBadgeText({text: 'OFF'});
  });
}
chrome.action.onClicked.addListener(() => {
  void bridge.stop('user_toolbar_stop');
  chrome.action.setBadgeText({text: 'STOP'});
  chrome.action.setBadgeBackgroundColor({color: '#b42318'});
});
chrome.webNavigation.onCommitted.addListener(details => {
  if (details.frameId === 0) void bridge.navigated(details.tabId, details.url);
});
chrome.webNavigation.onHistoryStateUpdated.addListener(details => {
  if (details.frameId === 0) void bridge.navigated(details.tabId, details.url);
});
chrome.tabs.onRemoved.addListener(id => bridge.tabs.delete(id));
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();
