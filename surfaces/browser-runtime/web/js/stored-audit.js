// Trusted operator client for an ALREADY admitted stored observer. No login,
// forwarding or retry. request is the caller's existing authenticated HTTP client.
export async function submitStoredAuditReport(request, observer, report) {
  if (typeof observer !== 'string' || !/^\/user\/(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+$/.test(observer) ||
      observer.length > 256 || observer.split('/').some(s => s === '.' || s === '..') || observer.includes('/runtimes/')) throw new Error('stored observer required');
  const counts = { measured_turns:4294967295, covered_sources:65535, patches_verified:65535, patches_unverified:65535, scheduled_receipts:65535 };
  const metrics = ['turn_age', 'prompt_bytes', 'model_rounds', 'reply_class', 'heard_shape', 'cogent_sync'];
  const body = JSON.stringify({ audit_report:report });
  const value = JSON.parse(body).audit_report;
  if (!value || Array.isArray(value) || Object.keys(value).length !== 6 ||
      Object.entries(counts).some(([k,m]) => !Number.isSafeInteger(value[k]) || value[k] < 0 || value[k] > m) ||
      !Array.isArray(value.unavailable_metrics) || value.unavailable_metrics.length > 6 ||
      value.unavailable_metrics.some((k,i,a) => !metrics.includes(k) || a.indexOf(k) !== i)) throw new Error('all measured counts and closed metrics required');
  const endpoint = `/v1/coglets${observer}`;
  const response = await request(`${endpoint}:state`, { method:'GET' });
  if (!response.ok) throw new Error('observer state unavailable');
  const { files } = await response.json();
  if (!files || typeof files !== 'object' || Array.isArray(files)) throw new Error('invalid observer state');
  // Never pass a durable u64 through JS's lossy Number conversion. Fail closed
  // on noncanonical/corrupt state; an absent file is a new stored observer only.
  let number = 1n;
  if (Object.hasOwn(files, '/data/talk.json')) {
    const raw = atob(files['/data/talk.json']);
    const parsed = JSON.parse(raw);
    const matches = [...raw.matchAll(/"asked":(0|[1-9][0-9]*)(?=[,}])/g)];
    if (matches.length !== 1 || !Object.hasOwn(parsed, 'asked')) throw new Error('invalid observer counter');
    number = BigInt(matches[0][1]) + 1n;
  } else if (Object.hasOwn(files, '/data/face-audit.json')) throw new Error('observer counter missing');
  if (number > 18446744073709551615n) throw new Error('observer counter exhausted');
  const text = body.slice(0, -1) + `,"expected_number":${number}}`;
  // A stale read is harmless: the guest compares/reserves in one serialized step.
  // Do not use server TTL-based dedup as durable numbering or retry after loss.
  try {
    const sent = await request(`${endpoint}:event`, { method:'POST', headers:{'Content-Type':'application/json'},
      body:JSON.stringify({kind:'page.submit', payload:{target:'babybear-audit', text}, wait:'committed'}) });
    return { number:number.toString(), admission:sent.ok ? 'accepted' : 'refused', delivery:'unknown' };
  } catch {
    return { number:number.toString(), admission:'unknown', delivery:'unknown' };
  }
}
