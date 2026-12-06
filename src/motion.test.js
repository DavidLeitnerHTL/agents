import test from 'node:test';
import assert from 'node:assert/strict';
import { enterView, tweenValue } from './motion.js';

test('number tweens are interruptible and land exactly on the target', () => {
  const halfway = tweenValue(10, 90, 0.5);
  assert.ok(halfway > 50 && halfway < 90);
  assert.equal(tweenValue(halfway, 24, 0), halfway);
  assert.ok(tweenValue(halfway, 24, 0.5) > 24);
  assert.equal(tweenValue(halfway, 24, 1.5), 24);
  assert.equal(tweenValue(8, 0, -0.5), 8);
});

test('keyboard and reduced-motion view changes are immediate and cancel an in-flight transition', () => {
  const original = globalThis.matchMedia;
  let reduced = false;
  globalThis.matchMedia = () => ({ get matches() { return reduced; } });
  const originalDocument = globalThis.document;
  globalThis.document = { hidden: false, body: { classList: { contains: () => false } } };
  const originalStyle = globalThis.getComputedStyle;
  globalThis.getComputedStyle = () => ({ getPropertyValue: () => '160ms' });
  let starts = 0, cancels = 0;
  const panel = { animate() { starts++; return { cancel() { cancels++; } }; } };
  try {
    enterView(panel, true);
    enterView(panel, false);
    assert.deepEqual([starts, cancels], [1, 1]);
    reduced = true;
    enterView(panel, true);
    assert.equal(starts, 1);
  } finally {
    globalThis.matchMedia = original;
    globalThis.document = originalDocument;
    globalThis.getComputedStyle = originalStyle;
  }
});

test('large list updates do not measure each row for animation', async () => {
  const { replaceContent } = await import('./motion.js?large-list');
  const rows = Array.from({ length: 60 }, () => ({
    dataset: { motionRow: 'row' },
    getBoundingClientRect() { assert.fail('large list rows should not be measured'); },
  }));
  const list = {
    innerHTML: '',
    getClientRects: () => [{}],
    querySelectorAll: selector => selector === '[data-motion-row]' ? rows : [],
  };
  const original = globalThis.document, originalMedia = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: false });
  globalThis.document = { hidden: false, body: { classList: { contains: () => false } } };
  try {
    replaceContent(list, '<ul></ul>');
    assert.equal(list.innerHTML, '<ul></ul>');
  } finally {
    globalThis.document = original;
    globalThis.matchMedia = originalMedia;
  }
});
