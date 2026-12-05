import { test } from 'node:test';
import assert from 'node:assert/strict';
import { clampPan, glideStep, sanitizePan, zoomAt } from './pan.js';

const viewport = { width: 900, height: 560 };
const content = { width: 1180, height: 720 };

test('clamp keeps at least 120 pixels of the scaled stage visible on each axis', () => {
  const extreme = { x: -10_000, y: 10_000, zoom: 1.5 };
  assert.deepEqual(clampPan(extreme, viewport, content), { x: -1650, y: 440, zoom: 1.5 });
  assert.deepEqual(clampPan({ x: 10_000, y: -10_000, zoom: 0.6 }, viewport, content),
    { x: 780, y: -312, zoom: 0.6 });
  assert.deepEqual(clampPan({ x: 15, y: -29, zoom: 1 }, viewport, content), { x: 15, y: -29, zoom: 1 });
});

test('clamp uses the current window size and keeps all of a stage smaller than 120 pixels visible', () => {
  const pan = { x: 780, y: -600, zoom: 1 };
  assert.deepEqual(clampPan(pan, { width: 500, height: 300 }, { width: 500, height: 300 }),
    { x: 380, y: -180, zoom: 1 });
  assert.deepEqual(clampPan(pan, { width: 80, height: 300 }, { width: 500, height: 90 }),
    { x: 0, y: 0, zoom: 1 });
});

test('zoom keeps the stage point under the pointer fixed, including at the scale limits', () => {
  const pan = { x: 16, y: -8, zoom: 0.8 };
  const point = { x: 240, y: 128 };
  for (const [requested, expected] of [[1.2, 1.2], [4, 1.6], [0.2, 0.6]]) {
    const zoomed = zoomAt(pan, point, requested);
    assert.equal(zoomed.zoom, expected);
    assert.ok(Math.abs((point.x - zoomed.x) / zoomed.zoom - (point.x - pan.x) / pan.zoom) < 1e-9);
    assert.ok(Math.abs((point.y - zoomed.y) / zoomed.zoom - (point.y - pan.y) / pan.zoom) < 1e-9);
  }
});

test('glide moves in the release direction and decays independent of frame rate', () => {
  const start = { x: 4, y: 30, vx: 1.5, vy: -0.75 };
  const oneFrame = glideStep(start, 32);
  const twoFrames = glideStep(glideStep(start, 16), 16);
  for (const key of ['x', 'y', 'vx', 'vy']) assert.ok(Math.abs(oneFrame[key] - twoFrames[key]) < 1e-9);
  assert.ok(oneFrame.x > start.x && oneFrame.y < start.y);
  assert.ok(oneFrame.vx < start.vx && oneFrame.vy > start.vy);
  const settled = glideStep(start, 250);
  assert.ok(Math.hypot(settled.vx, settled.vy) < 0.1);
  assert.ok(settled.x - start.x < 140);
});

test('saved state accepts finite numbers, fills invalid fields, and clamps zoom', () => {
  const defaults = { x: 0, y: 0, zoom: 1 };
  for (const value of [null, [], 'corrupt', 42, {}]) assert.deepEqual(sanitizePan(value), defaults);
  assert.deepEqual(sanitizePan({ x: '20', y: Infinity, zoom: NaN }), defaults);
  assert.deepEqual(sanitizePan({ x: 23, y: -5, zoom: 9 }), { x: 23, y: -5, zoom: 1.6 });
  assert.deepEqual(sanitizePan({ x: 5, y: -7, zoom: 0 }), { x: 5, y: -7, zoom: 0.6 });
});
