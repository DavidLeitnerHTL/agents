import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export function codexExecutable(override, dirs, resolveEntry, fallback) {
  const search = dirs.map(dir => dir.replace(/^"|"$/g, '')).filter(dir => path.isAbsolute(dir));
  const isFile = file => {
    try { return fs.statSync(file).isFile(); }
    catch { return false; }
  };
  const candidates = override
    ? (path.basename(override) === override
      ? search.map(dir => path.join(dir, override)) : [path.resolve(override)])
    : search.flatMap(dir => [path.join(dir, 'codex.cmd'), path.join(dir, 'codex.exe')]);
  for (const file of candidates) {
    if (!isFile(file)) continue;
    if (/\.(?:exe|mjs|js)$/i.test(file)) return file;
    if (/\.(?:cmd|bat)$/i.test(file)) {
      const entry = resolveEntry?.(file);
      if (entry && path.isAbsolute(entry)) return entry;
    }
  }
  return fallback;
}

async function main(script, ...args) {
  if (process.platform === 'win32') {
    const worker = path.join(path.dirname(script), 'lib', 'worker.mjs');
    const { resolveCodexEntry } = await import(pathToFileURL(worker).href);
    // An absolute executable or Node entry keeps Orchestra out of its cmd.exe fallback.
    process.env.ORCHESTRA_CODEX_BIN = codexExecutable(
      process.env.ORCHESTRA_CODEX_BIN, (process.env.PATH ?? '').split(path.delimiter),
      resolveCodexEntry, path.join(path.dirname(process.execPath), 'codex.exe'),
    );
  }
  process.argv = [process.execPath, script, ...args];
  await import(pathToFileURL(script).href);
}
