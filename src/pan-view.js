import { DEFAULT_PAN, clampPan, glideStep, homePan, sanitizePan, wheelZoom, zoomAt } from './pan.js';
import { motionTiming, tweenValue } from './motion.js';

const STORAGE_KEY = 'agents.pan.v2.live';
const INTERACTIVE = 'button, .node, .inspector';
const isEmpty = target => !target.closest(INTERACTIVE);
const sizeOf = element => ({ width: element.clientWidth, height: element.clientHeight });

function loadPan() {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY));
    return saved && Number.isFinite(saved.x) && Number.isFinite(saved.y) && Number.isFinite(saved.zoom)
      ? sanitizePan(saved) : null;
  } catch {
    return null;
  }
}

// Layout offsets, unlike client rectangles, are independent of pan, zoom and entry animations.
function contentBounds(stage, elements) {
  let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;
  for (const element of elements) {
    const width = element.offsetWidth, height = element.offsetHeight;
    if (!width || !height) continue;
    let x = 0, y = 0, ancestor = element;
    while (ancestor && ancestor !== stage) {
      x += ancestor.offsetLeft;
      y += ancestor.offsetTop;
      ancestor = ancestor.offsetParent;
    }
    if (ancestor !== stage) continue;
    left = Math.min(left, x);
    top = Math.min(top, y);
    right = Math.max(right, x + width);
    bottom = Math.max(bottom, y + height);
  }
  return Number.isFinite(left) ? { x: left, y: top, width: right - left, height: bottom - top } : null;
}

export function enablePan(viewport, stage, recenter, reduceMotion) {
  let active = false;
  let manual = loadPan();
  let pan = DEFAULT_PAN, home = DEFAULT_PAN;
  let windowSize = sizeOf(viewport), bounds = null;
  let frame = null;
  let dragFrame = null;
  let refreshFrame = null;
  let saveTimer;
  let drag;
  let moved = false;
  let emptyClicks = 0;

  function apply(next) {
    if (!stage.style.transform || pan.x !== next.x || pan.y !== next.y || pan.zoom !== next.zoom)
      stage.style.transform = `translate(${next.x}px, ${next.y}px) scale(${next.zoom})`;
    pan = next;
    if (recenter.hidden !== !manual) recenter.hidden = !manual;
  }

  function applyManual(next) {
    if (!bounds) return;
    manual = clampPan(next, windowSize, bounds);
    apply(manual);
  }

  function save() {
    clearTimeout(saveTimer);
    saveTimer = undefined;
    try {
      if (manual) localStorage.setItem(STORAGE_KEY, JSON.stringify(manual));
      else localStorage.removeItem(STORAGE_KEY);
    } catch {}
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
    applyManual({ ...pan, x: pan.x + dx, y: pan.y + dy });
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
        applyManual({ x: next.x, y: next.y, zoom: pan.zoom });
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

  function reset(animate) {
    stopMotion();
    if (document.activeElement === recenter) viewport.focus({ preventScroll: true });
    manual = null;
    save();
    const from = pan;
    refresh();
    if (!animate || reduceMotion() || (from.x === home.x && from.y === home.y && from.zoom === home.zoom)) {
      apply(home);
      return;
    }
    apply(from);
    const start = performance.now();
    const { duration } = motionTiming('--motion-view');
    function step(now) {
      const progress = (now - start) / duration;
      if (progress >= 1 || reduceMotion()) {
        apply(home);
        frame = null;
        return;
      }
      apply({ x: tweenValue(from.x, home.x, progress), y: tweenValue(from.y, home.y, progress),
        zoom: tweenValue(from.zoom, home.zoom, progress) });
      frame = requestAnimationFrame(step);
    }
    frame = requestAnimationFrame(step);
  }

  viewport.addEventListener('pointerdown', e => {
    if (!e.isPrimary || e.button !== 0) return;
    moved = false;
    if (!bounds || !isEmpty(e.target)) return;
    stopMotion();
    drag = { id: e.pointerId, x: e.clientX, y: e.clientY, time: e.timeStamp, dx: 0, dy: 0 };
  });

  function flushDrag() {
    dragFrame = null;
    move(drag.dx, drag.dy);
    drag.dx = 0;
    drag.dy = 0;
  }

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
    Object.assign(drag, {
      x: e.clientX, y: e.clientY, time: e.timeStamp, vx: dx / elapsed, vy: dy / elapsed,
      dx: drag.dx + dx, dy: drag.dy + dy,
    });
    if (dragFrame === null) dragFrame = requestAnimationFrame(flushDrag);
  });

  function finishDrag(e) {
    if (!drag || (e && drag.id !== e.pointerId)) return;
    if (dragFrame !== null) {
      cancelAnimationFrame(dragFrame);
      flushDrag();
    }
    const last = drag;
    drag = undefined;
    if (!moved) {
      if (!manual) refresh();
      return;
    }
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
  viewport.addEventListener('dblclick', e => { if (emptyClicks >= 2 && isEmpty(e.target)) reset(true); });
  recenter.addEventListener('click', e => reset(e.detail > 0));

  function reveal(target) {
    if (!bounds || !target) return;
    const board = viewport.getBoundingClientRect();
    const node = target.getBoundingClientRect();
    const inspectorWidth = viewport.querySelector('.inspector.open')?.offsetWidth ?? 0;
    const inset = 4;
    const dx = Math.max(board.left + inset - node.left, Math.min(0, board.right - inspectorWidth - inset - node.right));
    const dy = Math.max(board.top + inset - node.top, Math.min(0, board.bottom - inset - node.bottom));
    if (dx || dy) {
      stopMotion();
      move(dx, dy);
      scheduleSave();
    }
  }

  stage.addEventListener('focusin', e => {
    if (e.target.matches('.node:focus-visible')) reveal(e.target);
  });

  viewport.addEventListener('wheel', e => {
    if (e.target.closest('.inspector, .scroll')) return;
    const { deltaMode, deltaY } = e;
    if (!deltaY) return;
    e.preventDefault();
    if (drag || !bounds) return;
    stopMotion();
    const rect = viewport.getBoundingClientRect();
    const point = { x: e.clientX - rect.left, y: e.clientY - rect.top };
    applyManual(zoomAt(pan, point, wheelZoom(pan.zoom, deltaY, deltaMode, windowSize.height)));
    scheduleSave();
  }, { passive: false });

  const arrows = { ArrowLeft: [32, 0], ArrowRight: [-32, 0], ArrowUp: [0, 32], ArrowDown: [0, -32] };
  // Capture the reset before focused inputs or view-specific handlers can consume it.
  addEventListener('keydown', e => {
    if (active && e.ctrlKey && !e.altKey && !e.metaKey && (e.key === '0' || e.code === 'Digit0' || e.code === 'Numpad0')) {
      e.preventDefault();
      e.stopPropagation();
      finishDrag();
      reset(false);
    }
  }, true);
  addEventListener('keydown', e => {
    if (e.defaultPrevented || drag || !bounds || e.altKey || e.metaKey) return;
    const focused = document.activeElement;
    if (focused !== document.body && focused !== viewport && !stage.contains(focused)) return;
    if (e.ctrlKey && ['+', '=', '-'].includes(e.key)) {
      e.preventDefault();
      stopMotion();
      const center = { x: windowSize.width / 2, y: windowSize.height / 2 };
      applyManual(zoomAt(pan, center, pan.zoom * (e.key === '-' ? 1 / 1.2 : 1.2)));
      scheduleSave();
    } else if (!e.ctrlKey && Object.hasOwn(arrows, e.key)) {
      e.preventDefault();
      stopMotion();
      move(...arrows[e.key]);
      scheduleSave();
    }
  });

  const observed = new Set();
  const resizeObserver = new ResizeObserver(scheduleRefresh);
  resizeObserver.observe(viewport);
  resizeObserver.observe(stage);
  function refresh() {
    if (!active) return;
    windowSize = sizeOf(viewport);
    const elements = new Set(stage.querySelectorAll('.node:not(.motion-exit), #stale:not([hidden]) > *'));
    for (const element of observed) {
      if (!elements.has(element)) {
        resizeObserver.unobserve(element);
        observed.delete(element);
      }
    }
    for (const element of elements) {
      if (!observed.has(element)) {
        resizeObserver.observe(element);
        observed.add(element);
      }
    }
    bounds = contentBounds(stage, elements);
    home = homePan(windowSize, bounds);
    if (manual && bounds) apply(clampPan(manual, windowSize, bounds));
    else if (frame === null) apply(home);
  }

  function scheduleRefresh() {
    if (refreshFrame !== null) return;
    refreshFrame = requestAnimationFrame(() => {
      refreshFrame = null;
      refresh();
    });
  }

  const mutations = new MutationObserver(records => {
    if (records.some(record => record.type === 'attributes' ||
      [...record.addedNodes, ...record.removedNodes].some(node => node.nodeType === Node.ELEMENT_NODE))) scheduleRefresh();
  });
  mutations.observe(stage, { subtree: true, childList: true, attributes: true, attributeFilter: ['hidden', 'open'] });
  addEventListener('resize', scheduleRefresh);
  addEventListener('pagehide', save);

  return {
    reveal,
    setActive(next) {
      if (active === next) return;
      if (!next) {
        finishDrag();
        stopMotion();
        save();
        bounds = null;
        moved = false;
        emptyClicks = 0;
      }
      active = next;
      if (active) refresh();
    },
  };
}
