// Chromium supplies this enum at runtime. Include a future fixture-only member
// so portable tests catch any regression to a fixed positive resource-type list.
export const ResourceType=Object.fromEntries(['main_frame','sub_frame','stylesheet','script','image','font','object','xmlhttprequest','ping','csp_report','media','websocket','webtransport','webbundle','other','future_test_type'].map(value=>[value.toUpperCase(),value]));
