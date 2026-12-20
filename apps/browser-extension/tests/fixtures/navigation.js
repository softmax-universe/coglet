// jsdom lacks Navigation API. This fixture models committed entry identity and
// currententrychange; only the real-Chromium suite qualifies browser behavior.
export function installNavigation(window) {
  let id = 0;
  const navigation = new window.EventTarget();
  navigation.currentEntry = {id: String(id)};
  Object.defineProperty(window, 'navigation', {value: navigation, configurable: true});
  for (const method of ['pushState', 'replaceState']) {
    const original = window.history[method].bind(window.history);
    window.history[method] = (...args) => {
      original(...args); navigation.currentEntry = {id: String(++id)};
      navigation.dispatchEvent(new window.Event('currententrychange'));
    };
  }
  return navigation;
}
