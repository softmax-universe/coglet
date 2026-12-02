import fs from 'node:fs';
import path from 'node:path';
import type { Plugin } from 'vite';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const REPO_ROOT = path.resolve(__dirname, '../..');
const FIXTURES_DIR = path.join(REPO_ROOT, 'tools/visualizer/tests/fixtures');

const ALLOWED_FIXTURES: Record<string, { file: string; label: string; description: string }> = {
  'world-m2-gridbot': {
    file: 'world-m2-gridbot-trace.json',
    label: 'M2 Gridbot WAMR Episode (9 steps)',
    description: 'Real child-cogletd WAMR Gridbot run with verbatim /data/inbox.jsonl & ADR-0035 hashes',
  },
  'native-cli-wamr': {
    file: 'native-cli-wamr-trace.json',
    label: 'CLI Sandbox WAMR Run (2 steps)',
    description: 'Real child-cogletd WAMR sandbox run from coglet CLI with runtime.manage_step events',
  },
};

function cogservatoryLocalBridge(): Plugin {
  return {
    name: 'cogservatory-local-bridge',
    configureServer(server) {
      // List real committed trace fixtures available locally
      server.middlewares.use('/__cogservatory/fixtures', (req, res, next) => {
        if (req.method !== 'GET') return next();
        const urlPath = (req.url ?? '/').split('?')[0];

        if (urlPath === '/' || urlPath === '') {
          const items = Object.entries(ALLOWED_FIXTURES).map(([id, meta]) => {
            const fullPath = path.join(FIXTURES_DIR, meta.file);
            const exists = fs.existsSync(fullPath);
            return {
              id,
              label: meta.label,
              description: meta.description,
              file: meta.file,
              available: exists,
              sizeBytes: exists ? fs.statSync(fullPath).size : 0,
            };
          });
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(JSON.stringify({ fixtures: items }));
          return;
        }

        const fixtureId = urlPath.replace(/^\//, '');
        const meta = ALLOWED_FIXTURES[fixtureId];
        if (!meta) {
          res.statusCode = 404;
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(JSON.stringify({ error: 'Unknown fixture id' }));
          return;
        }

        const fullPath = path.join(FIXTURES_DIR, meta.file);
        if (!fs.existsSync(fullPath)) {
          res.statusCode = 404;
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(JSON.stringify({ error: 'Fixture file missing on disk' }));
          return;
        }

        res.setHeader('Content-Type', 'application/json; charset=utf-8');
        res.end(fs.readFileSync(fullPath, 'utf-8'));
      });

      // Loopback-only proxy to a local tools/visualizer/server.py observer (/api/snapshot)
      server.middlewares.use('/__cogservatory/live-snapshot', async (req, res) => {
        if (req.method !== 'POST') {
          res.statusCode = 405;
          res.end();
          return;
        }
        try {
          const chunks: Buffer[] = [];
          for await (const chunk of req) chunks.push(Buffer.from(chunk));
          const body = JSON.parse(Buffer.concat(chunks).toString('utf-8')) as {
            url?: string;
            token?: string;
          };
          const rawUrl = (body.url ?? '').trim();
          const parsed = new URL(rawUrl);
          if (parsed.protocol !== 'http:' || parsed.hostname !== '127.0.0.1') {
            res.statusCode = 400;
            res.setHeader('Content-Type', 'application/json; charset=utf-8');
            res.end(
              JSON.stringify({
                error: 'Only local loopback http://127.0.0.1:<port> observer URLs are allowed.',
              }),
            );
            return;
          }
          const token = (body.token ?? parsed.hash.replace(/^#/, '')).trim();
          if (!token) {
            res.statusCode = 400;
            res.setHeader('Content-Type', 'application/json; charset=utf-8');
            res.end(
              JSON.stringify({
                error: 'Missing bearer capability token (paste the full http://127.0.0.1:8088/#<token> launch URL).',
              }),
            );
            return;
          }

          const targetOrigin = `http://127.0.0.1:${parsed.port || '8088'}`;
          const upstream = await fetch(`${targetOrigin}/api/snapshot`, {
            headers: {
              Authorization: `Bearer ${token}`,
              Origin: targetOrigin,
            },
          });
          const text = await upstream.text();
          res.statusCode = upstream.status;
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(text);
        } catch (err) {
          res.statusCode = 502;
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(
            JSON.stringify({
              error: err instanceof Error ? err.message : 'Failed to reach local observer',
            }),
          );
        }
      });
    },
  };
}

export default defineConfig({
  plugins: [react(), cogservatoryLocalBridge()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: false,
  },
});
