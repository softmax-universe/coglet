import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
const LIMIT = 1024 * 1024;
export class AideCLI {
  constructor({ binary = 'aide', timeoutMs = 75000 } = {}) { this.binary = binary; this.timeoutMs = timeoutMs; }
  call(args, input, { json = true } = {}) {
    return new Promise((resolve, reject) => {
      const child = spawn(this.binary, args, { shell: false, stdio: ['pipe', 'pipe', 'pipe'] });
      child.stdout.setEncoding('utf8');
      child.stderr.setEncoding('utf8');
      let stdout = '', stderr = '', size = 0, failure;
      const fail = error => { failure ??= error; child.kill('SIGKILL'); };
      const timer = setTimeout(() => fail(new Error('aide process timeout')), this.timeoutMs);
      child.on('error', fail);
      child.stdin.on('error', error => { if (error.code !== 'EPIPE') fail(error); });
      child.stdout.on('data', b => { size += Buffer.byteLength(b); if (size > LIMIT) fail(new Error('aide output too large')); else stdout += b; });
      child.stderr.on('data', b => { size += Buffer.byteLength(b); if (size > LIMIT) fail(new Error('aide output too large')); else stderr += b; });
      child.on('close', code => {
        clearTimeout(timer);
        if (failure) reject(failure);
        else if (code !== 0) reject(new Error(`aide exited ${code}: ${stderr.trim().slice(0, 1000)}`));
        else { try { resolve(json ? JSON.parse(stdout) : stdout.trim()); } catch { reject(new Error('aide returned invalid JSON')); } }
      });
      child.stdin.end(input === undefined ? undefined : JSON.stringify(input));
    });
  }
  registry(app) { return this.call(['registry', '--app', app]); }
  pull(name, value, app) { return this.call(['pull', name, '-', '--app', app, '--timeout', '15'], value); }
  act(name, value, app) { return this.call(['act', name, '-', '--app', app, '--timeout', '70'], value); }
  chat(text) { return this.call(['chat', '--', text], undefined, { json: false }); }
  subscribe(name, app, onState, onError, intervalMs = 250) {
    const child = spawn(this.binary, ['subscribe', name, '--app', app, '--interval-ms', String(intervalMs)], { shell: false, stdio: ['ignore', 'pipe', 'pipe'] });
    let stopped = false, buffered = 0, stderr = '';
    // readline has no line-length limit: enforce it on raw chunks before they are accumulated.
    child.stdout.on('data', chunk => {
      for (const byte of chunk) { buffered = byte === 10 ? 0 : buffered + 1; if (buffered > LIMIT) { onError(new Error('subscription line too large')); child.kill('SIGKILL'); break; } }
    });
    child.stderr.on('data', b => { stderr = (stderr + b.toString()).slice(-1000); });
    const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
    lines.on('line', line => {
      if (Buffer.byteLength(line) > LIMIT) return;
      try { onState(JSON.parse(line)); } catch (error) { onError(error); child.kill('SIGKILL'); }
    });
    child.on('error', onError);
    child.on('close', code => { lines.close(); if (!stopped) onError(new Error(`aide subscribe ended ${code}: ${stderr}`)); });
    return () => { stopped = true; lines.close(); child.kill('SIGTERM'); };
  }
}
