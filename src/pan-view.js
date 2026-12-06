import { DEFAULT_PAN, HOME_MARGIN, MIN_ZOOM, clampPan, glideStep, homePan, sanitizePan, zoomAt } from './pan.js';

const STORAGE_KEY = 'agents.pan.v2.';
const INTERACTIVE = 'button, a[href], input, select, textarea, label, summary, [contenteditable], [tabindex], [role="button"], [role="link"], .row, .run, .item, .run-summary, .run-file pre, .project-row, .project-reader pre';
const isEmpty = target => !target.closest(INTERACTIVE);
const sizeOf = element => ({ width: element.clientWidth, height: element.clientHeight });

function loadPan(view) {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY + view));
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

function contentElements(stage, view) {
  if (view === 'live') return [...stage.querySelectorAll('.node, #timeline:not(:empty), #stale:not([hidden]) > *')];
  const panel = stage.querySelector('#' + view);
  if (!panel) return [];
  // When the minimum zoom cannot fit a long list, frame its native scrolling area.
  if (panel.scrollHeight > panel.clientHeight + 1) return [panel];
  return [...(panel.firstElementChild?.children ?? [])];
}

export function enablePan(viewport, stage, recenter, reduceMotion) {
  stage.style.setProperty('--pan-inset', `${2 * HOME_MARGIN}px`);
  stage.style.setProperty('--pan-min-zoom', MIN_ZOOM);
  let view, manual = null;
  let pan = DEFAULT_PAN, home = DEFAULT_PAN;
  let windowSize = sizeOf(viewport), bounds = null;
  let frame = null;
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
    if (!view) return;
    try {
      if (manual) localStorage.setItem(STORAGE_KEY + view, JSON.stringify(manual));
      else localStorage.removeItem(STORAGE_KEY + view);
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

  function reset() {
    stopMotion();
    manual = null;
    save();
    const from = pan;
    refresh();
    if (reduceMotion() || (from.x === home.x && from.y === home.y && from.zoom === home.zoom)) {
      apply(home);
      return;
    }
    apply(from);
    const start = performance.now();
    function step(now) {
      const progress = Math.max(0, now - start) / 180;
      if (progress >= 1 || reduceMotion()) {
        apply(home);
        frame = null;
        return;
      }
      const remaining = (1 - progress) ** 3;
      apply({ x: home.x + (from.x - home.x) * remaining, y: home.y + (from.y - home.y) * remaining,
        zoom: home.zoom + (from.zoom - home.zoom) * remaining });
      frame = requestAnimationFrame(step);
    }
    frame = requestAnimationFrame(step);
  }

  viewport.addEventListener('pointerdown', e => {
    if (!e.isPrimary || e.button !== 0) return;
    moved = false;
    if (!bounds || !isEmpty(e.target)) return;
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
    if (drag || !bounds) return;
    stopMotion();
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? windowSize.height : 1;
    if (e.ctrlKey) {
      const rect = viewport.getBoundingClientRect();
      applyManual(zoomAt(pan, { x: e.clientX - rect.left, y: e.clientY - rect.top }, pan.zoom * Math.exp(-e.deltaY * unit * 0.002)));
    } else {
      move(-(e.shiftKey ? e.deltaX || e.deltaY : e.deltaX) * unit, e.shiftKey ? 0 : -e.deltaY * unit);
    }
    scheduleSave();
  }, { passive: false });

  const arrows = { ArrowLeft: [32, 0], ArrowRight: [-32, 0], ArrowUp: [0, 32], ArrowDown: [0, -32] };
  // Capture the reset before focused inputs or view-specific handlers can consume it.
  addEventListener('keydown', e => {
    if (e.ctrlKey && !e.altKey && !e.metaKey && (e.key === '0' || e.code === 'Digit0' || e.code === 'Numpad0')) {
      e.preventDefault();
      e.stopPropagation();
      finishDrag();
      reset();
    }
  }, true);
  addEventListener('keydown', e => {
    if (e.defaultPrevented || drag || !bounds) return;
    if (Object.hasOwn(arrows, e.key) && document.activeElement === document.body && !e.ctrlKey && !e.altKey && !e.metaKey) {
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
    if (!view) return;
    windowSize = sizeOf(viewport);
    const elements = new Set(contentElements(stage, view));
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
    if (records.some(record => !record.target.closest?.('svg'))) scheduleRefresh();
  });
  mutations.observe(stage, { subtree: true, childList: true, attributes: true, attributeFilter: ['hidden', 'open'] });
  addEventListener('resize', scheduleRefresh);
  addEventListener('pagehide', save);

  return {
    setView(next) {
      if (view !== next) {
        finishDrag();
        stopMotion();
        save();
        view = next;
        manual = loadPan(view);
        moved = false;
        emptyClicks = 0;
      }
      refresh();
    },
  };
}
