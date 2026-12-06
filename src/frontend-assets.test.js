import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

test('every transitive frontend import is included in the Tauri release assets', () => {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const cfg = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri/tauri.conf.json'), 'utf8'));
  const bundled = new Set(cfg.build.frontendDist.map(file => path.resolve(root, 'src-tauri', file)));
  const visited = new Set();
  function visit(file) {
    if (visited.has(file)) return;
    visited.add(file);
    assert.ok(bundled.has(file), `Missing release asset: ${path.relative(root, file)}`);
    const text = fs.readFileSync(file, 'utf8');
    const imports = file.endsWith('.html')
      ? text.matchAll(/(?:src|href)="([^"]+\.(?:js|css))"/g)
      : text.matchAll(/(?:from\s+|import\s*)['"](\.\.?\/[^'"]+\.js)['"]/g);
    for (const [, target] of imports) visit(path.resolve(path.dirname(file), target));
  }
  visit(path.join(root, 'src/index.html'));
  assert.deepEqual([...bundled].sort(), [...visited].sort(), 'Release bundles unused frontend assets');
});
