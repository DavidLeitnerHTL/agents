import { DEFAULT_PAN, clampPan, glideStep, sanitizePan, zoomAt } from './pan.js';

const STORAGE_KEY = 'agents.pan';
const INTERACTIVE = 'button, a[href], input, select, textarea, label, summary, [contenteditable], [tabindex], [role="button"], [role="link"], .row, .run, .item, .run-summary, .run-file pre, .project-row, .project-reader pre';
const isEmpty = target => !target.closest(INTERACTIVE);
const sizeOf = element => ({ width: element.clientWidth, height: element.clientHeight });

function loadPan() {
  try {
    return sanitizePan(JSON.parse(localStorage.getItem(STORAGE_KEY)));
  } catch {
    return DEFAULT_PAN;
  }
}

export function enablePan(viewport, stage, recenter, reduceMotion) {
  let pan = loadPan();
  let windowSize, stageSize;
  let frame = null;
  let saveTimer;
  let drag;
  let moved = false;
  let emptyClicks = 0;

  function apply(next) {
    pan = windowSize.width && windowSize.height ? clampPan(next, windowSize, stageSize) : next;
    stage.style.transform = `translate(${pan.x}px, ${pan.y}px) scale(${pan.zoom})`;
    recenter.hidden = Math.abs(pan.x) < 0.5 && Math.abs(pan.y) < 0.5 && Math.abs(pan.zoom - 1) < 0.001;
  }

  function save(view = pan) {
    clearTimeout(saveTimer);
    saveTimer = undefined;
    try { localStorage.setItem(STORAGE_KEY, JSON.stringify(view)); } catch {}
  }

  function scheduleSave() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(save, 120);
  }

  function stopMotion() {
    if (frame === null) return;
    cancelAnimationFrame(frame);
    frame = null;
    save();
  }

  function move(dx, dy) {
    apply({ ...pan, x: pan.x + dx, y: pan.y + dy });
  }

  function glide(vx, vy) {
    const speed = Math.hypot(vx, vy);
    if (speed < 0.35 || reduceMotion()) return;
    const limit = Math.min(1, 1.8 / speed);
    vx *= limit;
    vy *= limit;
    let last = performance.now();
    function step(now) {
      if (!reduceMotion()) {
        const next = glideStep({ ...pan, vx, vy }, Math.max(0, now - last));
        apply({ x: next.x, y: next.y, zoom: pan.zoom });
        vx = pan.x === next.x ? next.vx : 0;
        vy = pan.y === next.y ? next.vy : 0;
        last = now;
        if (Math.hypot(vx, vy) >= 0.08) {
          frame = requestAnimationFrame(step);
          return;
        }
      }
      frame = null;
      save();
    }
    frame = requestAnimationFrame(step);
  }

  function reset() {
    stopMotion();
    save(DEFAULT_PAN);
    const from = pan;
    if (reduceMotion() || recenter.hidden) {
      apply(DEFAULT_PAN);
      return;
    }
    const start = performance.now();
    function step(now) {
      const progress = Math.max(0, now - start) / 180;
      if (progress >= 1 || reduceMotion()) {
        apply(DEFAULT_PAN);
        frame = null;
        return;
      }
      const remaining = (1 - progress) ** 3;
      apply({ x: from.x * remaining, y: from.y * remaining, zoom: 1 + (from.zoom - 1) * remaining });
      frame = requestAnimationFrame(step);
    }
    frame = requestAnimationFrame(step);
  }

  viewport.addEventListener('pointerdown', e => {
    if (!e.isPrimary || e.button !== 0) return;
    moved = false;
    if (!isEmpty(e.target)) return;
    stopMotion();
    drag = { id: e.pointerId, x: e.clientX, y: e.clientY, time: e.timeStamp };
  });

  addEventListener('pointermove', e => {
    if (drag?.id !== e.pointerId) return;
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
    if (!moved) {
      if (Math.hypot(dx, dy) < 4) return;
      moved = true;
      emptyClicks = 0;
      viewport.setPointerCapture(e.pointerId);
      viewport.classList.add('is-panning');
    }
    if (!dx && !dy) return;
    const elapsed = Math.max(8, e.timeStamp - drag.time);
    drag = { id: drag.id, x: e.clientX, y: e.clientY, time: e.timeStamp, vx: dx / elapsed, vy: dy / elapsed };
    move(dx, dy);
  });

  function finishDrag(e) {
    if (!drag || (e && drag.id !== e.pointerId)) return;
    const last = drag;
    drag = undefined;
    if (!moved) return;
    viewport.classList.remove('is-panning');
    save();
    if (e?.type === 'pointerup' && e.timeStamp - last.time < 75) glide(last.vx, last.vy);
  }

  addEventListener('pointerup', finishDrag);
  addEventListener('pointercancel', finishDrag);
  viewport.addEventListener('lostpointercapture', e => { if (e.target === viewport) finishDrag(e); });
  addEventListener('blur', () => finishDrag());
  viewport.addEventListener('click', e => {
    if (moved || !isEmpty(e.target) || !e.detail) emptyClicks = 0;
    else emptyClicks = e.detail === 1 ? 1 : emptyClicks + 1;
  }, true);
  viewport.addEventListener('dblclick', e => { if (emptyClicks >= 2 && isEmpty(e.target)) reset(); });
  recenter.addEventListener('click', reset);

  viewport.addEventListener('wheel', e => {
    const chart = e.target.closest('.usage-chart-scroll');
    if (!e.ctrlKey && (e.shiftKey || e.deltaX) && chart && chart.scrollWidth > chart.clientWidth) return;
    const textarea = e.target.closest('textarea');
    if (!e.ctrlKey && !e.shiftKey && textarea && textarea.scrollHeight > textarea.clientHeight) return;
    const scroll = e.target.closest('.scroll');
    if (!e.ctrlKey && !e.shiftKey && scroll && scroll.scrollHeight > scroll.clientHeight) return;
    e.preventDefault();
    if (drag) return;
    stopMotion();
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? windowSize.height : 1;
    if (e.ctrlKey) {
      apply(zoomAt(pan, { x: e.clientX, y: e.clientY }, pan.zoom * Math.exp(-e.deltaY * unit * 0.002)));
    } else {
      move(-(e.shiftKey ? e.deltaX || e.deltaY : e.deltaX) * unit, e.shiftKey ? 0 : -e.deltaY * unit);
    }
    scheduleSave();
  }, { passive: false });

  const arrows = { ArrowLeft: [32, 0], ArrowRight: [-32, 0], ArrowUp: [0, 32], ArrowDown: [0, -32] };
  addEventListener('keydown', e => {
    if (e.defaultPrevented || drag) return;
    if (e.ctrlKey && e.key === '0') {
      e.preventDefault();
      reset();
    } else if (Object.hasOwn(arrows, e.key) && document.activeElement === document.body && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      stopMotion();
      move(...arrows[e.key]);
      scheduleSave();
    }
  });

  function resize() {
    windowSize = sizeOf(viewport);
    stageSize = sizeOf(stage);
    apply(pan);
  }
  resize();
  addEventListener('resize', resize);
  addEventListener('pagehide', () => { if (saveTimer !== undefined || (drag && moved)) save(); });
}
