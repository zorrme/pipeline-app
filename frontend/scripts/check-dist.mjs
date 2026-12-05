#!/usr/bin/env node
/**
 * §9 Phase 5 / SC-8: prove the shipped bundle carries no secrets. The app is same-origin
 * (Vite proxy in dev, one deployment in prod) and never reads VITE_* vars — this grep
 * verifies that from dist/ instead of trusting convention. Run `pnpm check-bundle`.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const PATTERNS = [
  [/PIPELINE_API_KEY/i, 'server env var name leaked into the client'],
  [/\bAKIA[0-9A-Z]{16}\b/, 'AWS access key id'],
  [/\bsk-[a-zA-Z0-9]{20,}\b/, 'OpenAI-style secret'],
  [/eyJ[A-Za-z0-9_-]+\.eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+/, 'JWT token'],
  [/\bVITE_[A-Z0-9_]*\b/, 'bundled Vite env (VITE_* must never reach the client)'],
];

const root = process.argv[2] ?? 'dist';

function collect(dir, out) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) collect(path, out);
    else out.push(path);
  }
}

let files = [];
try {
  collect(root, files);
} catch (error) {
  console.error(`✗ could not read ${root} (${error?.message ?? error}) — run the build first`);
  process.exit(1);
}

let failures = 0;
for (const file of files) {
  const text = readFileSync(file, 'utf8');
  for (const [pattern, label] of PATTERNS) {
    if (pattern.test(text)) {
      console.error(`✗ ${file}: matches pattern — ${label}`);
      failures += 1;
    }
  }
}

if (failures > 0) {
  console.error('Bundle check FAILED — nothing ships until this is clean.');
  process.exit(1);
}
console.log(`✓ checked ${files.length} bundle file${files.length === 1 ? '' : 's'} against ${PATTERNS.length} secret patterns`);
