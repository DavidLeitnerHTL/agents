const directory = /^(?:Arbeitsordner|Working\s+directory|Projekt|Folder)\s*:\s*/iu;
const pathStart = /^(?:[a-z]:[\\/]|[\\/]{1,2}|\.{1,2}[\\/]|~[\\/])/iu;
const relativePath = /^(?=.*[\p{Ll}\d.])[\p{L}\d_.-]+(?:[\\/][\p{L}\d_.-]+)+[\\/]?$/u;
const isPath = text => pathStart.test(text) || relativePath.test(text);
const markdown = /^(?:#{1,6}\s+|>\s*|[-+*]\s+|\*{1,3}(?=\S)|__|~~|\s+)/u;
const task = /^(?:Task|Aufgabe)\s*:\s*/iu;
const quotes = /^["'“”„‘’«»‹›`]+|["'“”„‘’«»‹›`]+$/gu;
const setup = /^(?:Nur lesen: ändere keine Dateien|Nutze für Shell-Befehle immer dieses workdir|Arbeite selbstständig bis zum Ende)/u;
const instruction = /\.\s+Nutze(?:\s+für\b.*)?$/u;
const trailing = /[\s*_"'“”„‘’«»‹›` .!?;:,…]+$/u;

function pathName(text, file = false) {
  if (!isPath(text)) return '';
  const parts = text.split(/[\\/]/u).filter(Boolean);
  if (file && !/[\\/]$/u.test(text) && /\.[\p{L}\d]{1,10}$/u.test(parts.at(-1) ?? '')) parts.pop();
  const last = parts.at(-1) ?? '';
  return /^(?:[a-z]:|\.{1,2}|~)$/iu.test(last) ? '' : last;
}

function strip(line) {
  let text = line.trim();
  let previous;
  do {
    previous = text;
    text = text.replace(markdown, '').replace(quotes, '').replace(task, '').trim();
  } while (text !== previous);
  return text;
}

function shorten(text) {
  const chars = Array.from(text);
  if (chars.length <= 60) return text;
  const start = chars.slice(0, 59).join('');
  const boundary = chars[59] === ' ' ? start.length : start.lastIndexOf(' ');
  return (boundary > 0 ? start.slice(0, boundary) : chars.slice(0, 59).join('')).trimEnd() + '…';
}

function derive(original) {
  let folder = '';
  for (const [line] of original.matchAll(/[^\r\n]+/gu)) {
    if (/^\s*(?:```|~~~)/u.test(line)) continue;
    const text = strip(line).replace(trailing, '');
    if (!text || setup.test(text) || /^[-=~]+$/u.test(text)) continue;
    if (directory.test(text)) {
      folder ||= pathName(strip(text.replace(directory, '').replace(instruction, '')));
      continue;
    }
    if (isPath(text)) {
      folder ||= pathName(text, true);
      continue;
    }
    const plain = strip(line.replace(/\*\*(.+?)\*\*|__(.+?)__/gu, '$1$2')).replace(trailing, '');
    if (plain) return { text: shorten(plain.replace(/\s+/gu, ' ')), folder };
  }
  return { text: '', folder };
}

export function resolveTitle({ title = '', titleInfo, folder = '', project = '' } = {}, fallback = 'Session') {
  const { workerTitle, sessionTitle, prompt } = titleInfo ?? {};
  const original = [prompt, title, workerTitle, sessionTitle].find(value => value?.trim()) ?? '';
  for (const value of [workerTitle, sessionTitle]) {
    if (!value?.trim()) continue;
    const line = value.trim();
    const clean = strip(line);
    if (directory.test(clean) || isPath(clean) || /[\r\n]/u.test(line)) continue;
    const text = markdown.test(line) || task.test(line) ? derive(line).text : line.replace(/\s+/gu, ' ');
    if (text) return { text, original };
  }
  const derived = derive(original);
  const source = !derived.text && title && title !== original ? derive(title) : {};
  return { text: derived.text || source.text || pathName(folder) || derived.folder || source.folder
    || (isPath(project) ? pathName(project) : project) || fallback, original };
}
