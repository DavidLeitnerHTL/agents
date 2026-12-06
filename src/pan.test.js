import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DEFAULT_PAN, clampPan, glideStep, homePan, sanitizePan, wheelZoom, zoomAt } from './pan.js';

const viewport = { width: 900, height: 560 };
const content = { width: 1180, height: 720 };

test('home uses actual content origin, centers horizontally and aligns 24 pixels from the top', () => {
  assert.deepEqual(homePan(viewport, { x: 200, y: 170, width: 500, height: 300 }),
    { x: 0, y: -146, zoom: 1 });
});

test('home fits both axes without enlarging or exceeding the minimum zoom', () => {
  const bounds = { x: 100, y: 80, width: 1200, height: 640 };
  const pan = homePan(viewport, bounds);
  assert.equal(pan.zoom, 0.71);
  assert.ok(Math.abs(pan.x + bounds.x * pan.zoom - 24) < 1e-9);
  assert.ok(Math.abs(pan.y + bounds.y * pan.zoom - 24) < 1e-9);
  const tall = homePan(viewport, { x: 0, y: 0, width: 500, height: 3000 });
  assert.deepEqual(tall, { x: 300, y: 24, zoom: 0.6 });
});

test('clamping uses the real content origin and keeps it reachable at either extreme', () => {
  const bounds = { x: 200, y: -100, width: 500, height: 400 };
  assert.deepEqual(clampPan({ x: -1e4, y: 1e4, zoom: 1 }, viewport, bounds),
    { x: -580, y: 540, zoom: 1 });
  assert.deepEqual(clampPan({ x: 1e4, y: -1e4, zoom: 1 }, viewport, bounds),
    { x: 580, y: -180, zoom: 1 });
});

test('height can be the limiting axis and an empty view has a safe default', () => {
  const pan = homePan(viewport, { x: 20, y: 50, width: 500, height: 800 });
  assert.deepEqual(pan, { x: 277.2, y: -8, zoom: 0.64 });
  assert.deepEqual(homePan(viewport, null), DEFAULT_PAN);
  assert.deepEqual(homePan({ width: 0, height: 0 }, content), DEFAULT_PAN);
});

test('clamp keeps at least 120 pixels of the scaled content visible on each axis', () => {
  const extreme = { x: -10_000, y: 10_000, zoom: 1.5 };
  assert.deepEqual(clampPan(extreme, viewport, content), { x: -1650, y: 440, zoom: 1.5 });
  assert.deepEqual(clampPan({ x: 10_000, y: -10_000, zoom: 0.6 }, viewport, content),
    { x: 780, y: -312, zoom: 0.6 });
  assert.deepEqual(clampPan({ x: 15, y: -29, zoom: 1 }, viewport, content), { x: 15, y: -29, zoom: 1 });
});

test('clamp uses the current window size and keeps all of content smaller than 120 pixels visible', () => {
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

test('wheel zoom scales with fractional deltas in either direction', () => {
  const zoom = 0.9;
  const step = delta => wheelZoom(zoom, delta, 0, viewport.height);
  assert.equal(step(0), zoom);
  assert.ok(step(0.25) < zoom && step(-0.25) > zoom);
  assert.ok(step(0.25) > step(1));
  assert.ok(step(-0.25) < step(-1));
  assert.ok(Math.abs(wheelZoom(step(30), 70, 0, viewport.height) - step(100)) < 1e-9);
  assert.ok(Math.abs(wheelZoom(step(100), -100, 0, viewport.height) - zoom) < 1e-9);
});

test('wheel zoom normalizes lines and pages and limits large single events', () => {
  assert.equal(wheelZoom(1, -3, 1, viewport.height), wheelZoom(1, -48, 0, viewport.height));
  assert.equal(wheelZoom(1, 0.1, 2, viewport.height), wheelZoom(1, 56, 0, viewport.height));
  for (const delta of [100, 10_000, -100, -10_000]) {
    assert.ok(Math.abs(wheelZoom(1, delta, 0, viewport.height) - 1) < 0.2);
  }
});

test('wheel zoom respects the existing zoom limits', () => {
  assert.equal(wheelZoom(0.61, 100, 0, viewport.height), 0.6);
  assert.equal(wheelZoom(1.59, -100, 0, viewport.height), 1.6);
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
