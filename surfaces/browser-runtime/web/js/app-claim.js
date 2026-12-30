// Client claims are information only. Never derive them from page content.
export function appClaim(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw Error("invalid app claim");
  const keys = ["app_id", "display_name", "version", "device_id", "device_name"];
  if (Object.keys(value).some(key => !keys.includes(key))) throw Error("invalid app claim");
  for (const key of ["app_id", "device_id"]) {
    if (typeof value[key] !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(value[key])) throw Error("invalid app claim");
  }
  for (const key of ["display_name", "device_name", "version"]) {
    if (key === "version" && value[key] === undefined) continue;
    const text = value[key];
    if (typeof text !== "string" || !text.length || text !== text.trim() || new TextEncoder().encode(text).length > 64 || /\p{Cc}/u.test(text)) throw Error("invalid app claim");
  }
  return Object.fromEntries(keys.filter(key => value[key] !== undefined).map(key => [key, value[key]]));
}
