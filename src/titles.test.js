import assert from 'node:assert/strict';
import test from 'node:test';
import { resolveTitle } from './titles.js';
import { needsHtml, historyHtml } from './activity-view.js';
import { viewModel } from './model.js';
import { boardHtml, esc, inspectorHtml, timelineHtml } from './render.js';
import { projectRows, searchRows } from './projects-view.js';
import { receiptHtml, reviewHtml } from './runs-view.js';

test('prefers the worker title, then the session title, then the prompt', () => {
  const prompt = '# Research: compare three low-poly bird designs.\n\nFull instructions here.';
  const original = { title: prompt, titleInfo: { workerTitle: 'Parrot figure v14', sessionTitle: 'Bird design research', prompt } };
  assert.deepEqual(resolveTitle(original), { text: 'Parrot figure v14', original: prompt });
  assert.equal(resolveTitle({ ...original, titleInfo: { ...original.titleInfo, workerTitle: '' } }).text, 'Bird design research');
  assert.equal(resolveTitle({ titleInfo: { prompt } }).text, 'Research: compare three low-poly bird designs');
});

test('finds the first useful line after Orchestra scaffolding', () => {
  const prompt = [
    'Arbeitsordner: D:/Work/3D Models/parrot-figure. Nutze für Shell-Befehle immer dieses workdir und für Dateien absolute Pfade.',
    'Nur lesen: ändere keine Dateien und führe keine verändernden Befehle aus. Die Berichtsdatei unten ist die einzige Ausnahme.',
    '',
    '> ## **Aufgabe: „Überarbeite   den Schnabel!“**',
    'Check the wings too.',
  ].join('\n');
  assert.deepEqual(resolveTitle({ title: 'Arbeitsordner: D:/Work/3D Models/par…', titleInfo: { prompt } }),
    { text: 'Überarbeite den Schnabel', original: prompt });
});

test('removes directory labels in English and German and uses a basename for path-only input', () => {
  for (const prefix of ['Working directory:', 'Projekt:', 'Folder:']) {
    assert.equal(resolveTitle({ title: `${prefix} "D:/Work/Demo Project/"\n> Task: **Check the render.**` }).text, 'Check the render');
  }
  for (const title of ['D:\\Demo Projects\\parrot-figure\\', '/tmp/demo/parrot-figure', './parrot-figure', 'D:/demo/parrot-figure']) {
    assert.equal(resolveTitle({ title }).text, 'parrot-figure');
  }
  assert.equal(resolveTitle({ title: 'Folder: /tmp/model-assets/parrot-figure' }).text, 'parrot-figure');
  assert.equal(resolveTitle({ title: 'Arbeitsordner: D:/Work/parrot. Nutze für Shell-Be…' }).text, 'parrot');
  assert.equal(resolveTitle({ title: 'D:/Work/Demo Project/model.step' }).text, 'Demo Project');
  assert.equal(resolveTitle({ title: 'models/parrot-figure' }).text, 'parrot-figure');
  assert.equal(resolveTitle({ title: 'CI/CD' }).text, 'CI/CD');
  assert.equal(resolveTitle({ title: '# Research: **compare** two printers.' }).text, 'Research: compare two printers');
  assert.equal(resolveTitle({ title: '**Compare** two **printers**.' }).text, 'Compare two printers');
});

test('clips derived titles at a word boundary and keeps the original unmodified', () => {
  const original = 'Task: Inspect the parrot mesh for disconnected surfaces before exporting it to the shared folder.';
  assert.deepEqual(resolveTitle({ title: original }), {
    text: 'Inspect the parrot mesh for disconnected surfaces before…', original,
  });
  assert.equal(resolveTitle({ title: '    ' }, 'Codex session').text, 'Codex session');
});

test('all views render the shared worker title with the original prompt available', () => {
  const prompt = 'Arbeitsordner: D:/Work/Workshop\n# Task: Compare hinge designs.\nUse <draft> & sketches.';
  const titleInfo = { workerTitle: 'Hinge review v2', sessionTitle: 'Workshop notes', prompt };
  const startedAt = '2026-01-02T10:00:00Z';
  const endedAt = '2026-01-02T10:01:00Z';
  const vm = viewModel(null, Date.parse(endedAt), 'hour', {
    active: [{ id: 'run-1', kind: 'cos', account: 'B', titleInfo, startedAt }],
  });
  const session = { titleInfo, provider: 'cos', key: 'cos:B:session-1' };
  const event = { titleInfo, source: 'CoS B', reason: 'Waiting for tool approval', at: startedAt };
  const run = { title: 'Hinge review v2', titleInfo, endedAt, provider: 'chat', switchedFrom: [], exit: 0 };
  const views = [
    boardHtml(vm), timelineHtml(vm), inspectorHtml(vm, 'worker:run-1'),
    projectRows([{ kind: 'session', id: session.key, session }]),
    searchRows([{ session, id: 1, messageKey: 'first', role: 'user' }]),
    needsHtml([event]), historyHtml([event]), receiptHtml(run),
  ];
  for (const html of views) {
    assert.match(html, />Hinge review v2</);
    assert.ok(html.includes(`title="${esc(prompt)}"`));
    assert.doesNotMatch(html, /<draft>/);
  }
  assert.ok(inspectorHtml(vm, 'worker:run-1').includes(`<pre tabindex="0">${esc(prompt)}</pre>`));
  assert.ok(reviewHtml({}, resolveTitle(run)).includes(`<pre tabindex="0">${esc(prompt)}</pre>`));
});
