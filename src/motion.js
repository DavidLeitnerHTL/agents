import { compactTokens } from './usage.js';

const viewAnimations = new WeakMap();
const animations = new Set();
const counters = new Map();
const MAX_ANIMATED_ROWS = 50;
let preference, counterFrame;

export function motionAllowed() {
  if (!preference) {
    preference = matchMedia('(prefers-reduced-motion: reduce)');
    preference.addEventListener?.('change', () => {
      if (preference.matches) for (const animation of animations) animation.cancel();
    });
  }
  return !preference.matches && !document.hidden && !document.body.classList.contains('static');
}

export function motionTiming(duration, easing = '--ease-out') {
  const style = getComputedStyle(document.documentElement);
  return {
    duration: parseFloat(style.getPropertyValue(duration)),
    easing: style.getPropertyValue(easing).trim() || 'ease-out',
  };
}

function play(element, frames, timing, done) {
  const animation = element.animate(frames, timing);
  animations.add(animation);
  animation.onfinish = animation.oncancel = () => {
    animations.delete(animation);
    done?.();
  };
  return animation;
}

export function enterView(panel, pointer) {
  viewAnimations.get(panel)?.cancel();
  viewAnimations.delete(panel);
  if (!pointer || !motionAllowed()) return;
  const animation = play(panel, [
    { opacity: 0.65, transform: 'translateY(4px)' },
    { opacity: 1, transform: 'none' },
  ], motionTiming('--motion-view'), () => {
    if (viewAnimations.get(panel) === animation) viewAnimations.delete(panel);
  });
  viewAnimations.set(panel, animation);
}

export function updateTimer(element, text, running) {
  element.textContent = text;
  if (running && motionAllowed()) play(element, [
    { opacity: 0.6, transform: 'translateY(2px)' },
    { opacity: 1, transform: 'none' },
  ], motionTiming('--motion-press'));
}

export function tweenValue(from, to, progress) {
  const remaining = 1 - Math.min(1, Math.max(0, progress));
  return to + (from - to) * remaining ** 3;
}

function writeMetric(element, value) {
  element.textContent = element.dataset.format === 'tokens' ? compactTokens(value) : Math.round(value);
}

function count(now) {
  const animate = motionAllowed();
  for (const [element, counter] of counters) {
    const progress = animate ? (now - counter.start) / counter.duration : 1;
    if (element.isConnected) {
      counter.value = tweenValue(counter.from, counter.to, progress);
      writeMetric(element, counter.value);
    }
    if (progress >= 1 || !element.isConnected) counters.delete(element);
  }
  counterFrame = counters.size ? requestAnimationFrame(count) : undefined;
}

function visibleRect(element) {
  const rect = element.getBoundingClientRect();
  return rect.width && rect.height && rect.right > 0 && rect.left < document.documentElement.clientWidth
    && rect.bottom > 0 && rect.top < document.documentElement.clientHeight ? rect : null;
}

export function replaceMarkup(container, html) {
  const rowKey = details => details.closest('[data-motion-row]')?.dataset.motionRow;
  const saved = new Map();
  for (const details of container.querySelectorAll('details.original-title')) {
    if (details.closest('.motion-exit')) continue;
    const active = document.activeElement;
    const focus = details.contains(active) ? active.tagName.toLowerCase() : null;
    if (details.open || focus) {
      saved.set(rowKey(details), {
        open: details.open, focus, scroll: details.querySelector('pre').scrollTop,
      });
    }
  }
  container.innerHTML = html;
  if (!saved.size) return;
  for (const details of container.querySelectorAll('details.original-title')) {
    const previous = saved.get(rowKey(details));
    if (!previous) continue;
    details.open = previous.open;
    details.querySelector('pre').scrollTop = previous.scroll;
    if (previous.focus) details.querySelector(previous.focus)?.focus({ preventScroll: true });
  }
}

export function replaceContent(container, html) {
  if (!container.getClientRects().length || !motionAllowed()) {
    replaceMarkup(container, html);
    return;
  }
  const oldRows = container.querySelectorAll('[data-motion-row]');
  if (oldRows.length > MAX_ANIMATED_ROWS) {
    replaceMarkup(container, html);
    return;
  }
  const metrics = new Map();
  for (const element of container.querySelectorAll('[data-metric]')) {
    const counter = counters.get(element);
    metrics.set(element.dataset.metric, counter ?? { value: Number(element.dataset.value) });
    counters.delete(element);
  }
  const before = new Map();
  for (const element of oldRows) {
    const rect = visibleRect(element);
    before.set(element.dataset.motionRow, { element, rect });
  }
  replaceMarkup(container, html);

  const rows = container.querySelectorAll('[data-motion-row]');
  if (rows.length <= MAX_ANIMATED_ROWS && (rows.length || before.size)) {
    const timing = motionTiming('--motion-view');
    const moves = Array.from(rows, element => {
      const previous = before.get(element.dataset.motionRow);
      before.delete(element.dataset.motionRow);
      const rect = visibleRect(element);
      const width = rect && previous?.rect ? element.offsetWidth : 0;
      return { element, previous, rect, scale: width ? rect.width / width : 1 };
    });
    for (const { element, previous, rect, scale } of moves) {
      if (!rect) continue;
      if (!previous) {
        play(element, [{ opacity: 0, transform: 'translateY(4px)' }, { opacity: 1, transform: 'none' }], timing);
      } else if (previous.rect) {
        const x = (previous.rect.left - rect.left) / scale;
        const y = (previous.rect.top - rect.top) / scale;
        if (Math.abs(x) > 1 || Math.abs(y) > 1) {
          play(element, [{ transform: `translate(${x}px, ${y}px)` }, { transform: 'none' }], timing);
        }
      }
    }
    if (before.size) {
      container.classList.add('motion-list');
      const host = container.getBoundingClientRect();
      const scale = container.offsetWidth ? host.width / container.offsetWidth : 1;
      const { clientLeft, clientTop } = container;
      const exitTiming = motionTiming('--motion-press');
      for (const { element, rect } of before.values()) {
        if (!rect) continue;
        // Collapse the space immediately, then animate the departing row over the new layout.
        delete element.dataset.motionRow;
        element.classList.add('motion-exit');
        element.inert = true;
        element.setAttribute('aria-hidden', 'true');
        // Delegated action and focus lookups must only see the current rows.
        for (const child of element.querySelectorAll('button, [data-metric]')) {
          for (const key of Object.keys(child.dataset)) delete child.dataset[key];
        }
        Object.assign(element.style, {
          left: `${(rect.left - host.left) / scale - clientLeft}px`,
          top: `${(rect.top - host.top) / scale - clientTop}px`,
          width: `${rect.width / scale}px`,
        });
        container.append(element);
        play(element, [{ opacity: 1, transform: 'none' }, { opacity: 0, transform: 'scaleY(0.82)' }],
          exitTiming, () => element.remove());
      }
    }
  }
  if (!metrics.size) return;
  const duration = motionTiming('--motion-view').duration;
  for (const element of container.querySelectorAll('[data-metric]')) {
    const previous = metrics.get(element.dataset.metric);
    const to = Number(element.dataset.value);
    if (!previous || previous.value === to || !visibleRect(element)) continue;
    const counter = previous.to === to ? previous
      : { from: previous.value, value: previous.value, to, start: performance.now(), duration };
    counters.set(element, counter);
    writeMetric(element, counter.value);
  }
  if (counters.size && counterFrame === undefined) counterFrame = requestAnimationFrame(count);
}

export const loadingLines = (count = 3) =>
  `<div class="loading-lines" aria-hidden="true">${'<i></i>'.repeat(count)}</div>`;
