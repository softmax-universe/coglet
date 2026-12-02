import {BrowserBridge} from './bridge.js';
import {createDOMExecutor} from './executor.js';
let port;
const send = message => {
  if (!port) return;
  if (message.result?.__privateFrame) {
    port.postMessage({type: 'frame', id: message.id, data_url: message.result.__privateFrame});
    port.postMessage({id: message.id, result: {}});
  } else port.postMessage(message);
};
const dom = createDOMExecutor(chrome, id => bridge.tabs.get(id)?.policy);
const ownershipKey = 'softmax.taskOwnership.v1';
const store = {
  load: async () => {
    await chrome.storage.session.setAccessLevel({accessLevel: 'TRUSTED_CONTEXTS'});
    return (await chrome.storage.session.get(ownershipKey))[ownershipKey];
  },
  save: value => chrome.storage.session.set({[ownershipKey]: value})
};
const bridge = new BrowserBridge(chrome, send, dom, store);
// A lost worker means the native turn was interrupted. Recover cleanup ownership
// then finish all interrupted tasks BEFORE connecting; never restore authority or
// consent, and never rely on a task.end that a disconnected native host may lose.
let ready;
let recovering = false;
const recoveryAlarm = 'softmax.cleanup-reconnect';
function retryRecovery() { void chrome.alarms.create(recoveryAlarm, {delayInMinutes: 1}); }
const failed = () => {
  void bridge.stop('extension_disconnected');
  void chrome.action.setBadgeText({text: 'ERR'});
  retryRecovery();
};
function recover() {
  if (recovering || port) return;
  recovering = true;
  ready = bridge.restore().then(() => bridge.cleanupAll());
  void ready.then(() => {
    recovering = false; void chrome.alarms.clear(recoveryAlarm); connect();
  }).catch(() => { recovering = false; failed(); });
}
chrome.alarms.onAlarm.addListener(alarm => { if (alarm.name === recoveryAlarm) recover(); });
function connect() {
  if (port) return;
  port = chrome.runtime.connectNative('com.softmax.browser');
  port.onMessage.addListener(m => { void ready.then(() => bridge.run(m)).catch(failed); });
  port.onDisconnect.addListener(() => {
    void chrome.runtime.lastError;
    port = null;
    const stopped = bridge.stop('extension_disconnected');
    void ready.then(async () => { await stopped; await bridge.cleanupAll(); }).catch(failed);
    retryRecovery();
    chrome.action.setBadgeText({text: 'OFF'});
  });
}
chrome.action.onClicked.addListener(() => {
  void bridge.stop('user_toolbar_stop');
  chrome.action.setBadgeText({text: 'STOP'});
  chrome.action.setBadgeBackgroundColor({color: '#b42318'});
});
chrome.webNavigation.onCommitted.addListener(details => {
  bridge.viewChanged();
  if (details.frameId === 0) void ready.then(() => bridge.navigated(details.tabId, details.url, details.documentId)).catch(failed);
});
chrome.webNavigation.onHistoryStateUpdated.addListener(details => {
  bridge.viewChanged();
  if (details.frameId === 0) void ready.then(() => bridge.navigated(details.tabId, details.url, details.documentId)).catch(failed);
});
chrome.tabs.onActivated.addListener(() => bridge.viewChanged());
chrome.tabs.onUpdated.addListener(() => bridge.viewChanged());
chrome.tabs.onReplaced.addListener((_added, removed) => {
  bridge.viewChanged(); void ready.then(() => bridge.removed(removed)).catch(failed);
});
chrome.tabs.onRemoved.addListener(id => {
  bridge.viewChanged(); void ready.then(() => bridge.removed(id)).catch(failed);
});
const connectWhenReady = () => recover();
chrome.runtime.onStartup.addListener(connectWhenReady);
chrome.runtime.onInstalled.addListener(connectWhenReady);
connectWhenReady();
