import { viewModel, timeLabel, shiftTimes } from './model.js';
import { boardHtml, headerHtml, timelineHtml, inspectorHtml, COLORS } from './render.js';
import { enablePan } from './pan-view.js';

const tauri = window.__TAURI__;
const $ = id => document.getElementById(id);
const motion = matchMedia('(prefers-reduced-motion: reduce)');
const reduced = motion.matches;
const preview = { static: new URLSearchParams(location.search).has('static') };
document.body.classList.toggle('static', preview.static);
enablePan($('viewport'), $('stage'), $('recenter'), () => motion.matches || preview.static);
const state = { snapshot: null, range: 'hour', selected: null, error: null, first: true, wasStale: null };
let edges = [];

const vmNow = () => viewModel(state.snapshot, Date.now(), state.range);

function render() {
  const vm = vmNow();
  document.body.classList.toggle('is-stale', vm.stale);
  $('stale').hidden = !vm.stale;
  $('header').innerHTML = headerHtml(vm);
  state.wasStale = vm.stale;
  if (vm.nodes) {
    $('cols').innerHTML = boardHtml(vm);
    $('cols').classList.toggle('enter', state.first && !reduced && !preview.static);
    $('timeline').innerHTML = timelineHtml(vm);
    for (const node of document.querySelectorAll('.node')) node.classList.toggle('sel', node.dataset.node === state.selected);
  }
  renderInspector(vm);
  requestAnimationFrame(() => drawEdges(vm));
  if (state.first) {
    state.first = false;
    tauri?.window.getCurrentWindow().show();
  }
}

function renderInspector(vm = vmNow()) {
  const panel = $('inspector');
  const open = Boolean(state.selected && vm.nodes);
  panel.classList.toggle('open', open);
  panel.inert = !open;
  if (!open) return;
  panel.innerHTML = inspectorHtml(vm, state.selected, state.error);
  for (const b of panel.querySelectorAll('[data-action]')) b.disabled = vm.stale;
}

function port(key, side) {
  const node = document.querySelector(`.node[data-node="${key}"]`);
  // SVG coordinates stay in the board's layout space at every zoom.
  return [node.offsetLeft + (side === 'r' ? node.offsetWidth : 0), node.offsetTop + node.offsetHeight / 2];
}

function drawEdges(vm) {
  if (!vm.nodes) return;
  const svg = $('edges');
  const paths = vm.edges.map((e, i) => {
    const [x1, y1] = port(e.from, 'r'), [x2, y2] = port(e.to, 'l');
    const dx = Math.max(40, (x2 - x1) * .5);
    const color = e.live ? COLORS[vm.nodes[e.to].kind] : '#3a3f46';
    return `<path id="e${i}" d="M${x1} ${y1} C${x1 + dx} ${y1} ${x2 - dx} ${y2} ${x2} ${y2}" fill="none" stroke="${color}"
      stroke-opacity="${e.live ? .6 : 1}" stroke-width="1.4"${e.fallback ? ' stroke-dasharray="4 5"' : ''}/>`;
  });
  const dots = vm.edges.map((e, i) => e.live
    ? `<circle r="7" fill="${COLORS[vm.nodes[e.to].kind]}" opacity=".14" data-e="${i}"/><circle r="3" fill="${COLORS[vm.nodes[e.to].kind]}" data-e="${i}"/>` : '');
  svg.innerHTML = paths.join('') + dots.join('');
  svg.classList.toggle('enter-edges', $('cols').classList.contains('enter'));
  edges = vm.edges.map((_, i) => document.getElementById('e' + i));
  moveDots(performance.now());
}

function moveDots(now) {
  for (const c of document.querySelectorAll('#edges circle')) {
    const path = edges[+c.dataset.e];
    if (!path) continue;
    const t = reduced ? .5 : (now / 4200 + +c.dataset.e * .37) % 1;
    const p = path.getPointAtLength(t * path.getTotalLength());
    c.setAttribute('cx', p.x);
    c.setAttribute('cy', p.y);
  }
}

function loop(now) {
  moveDots(now);
  requestAnimationFrame(loop);
}

function tick() {
  const now = Date.now();
  if (state.snapshot && (now - Date.parse(state.snapshot.updatedAt) > 45_000) !== state.wasStale) return render();
  for (const el of document.querySelectorAll('[data-time]')) {
    const t = timeLabel({ state: el.dataset.state, startedAt: el.dataset.start, lastToolAt: el.dataset.last || null }, now);
    if (el.textContent !== t.text) {
      el.textContent = t.text;
      el.className = `time tone-${t.tone}`;
    }
  }
}

function select(key) {
  state.selected = state.selected === key ? null : key;
  state.error = null;
  for (const node of document.querySelectorAll('.node')) node.classList.toggle('sel', node.dataset.node === state.selected);
  renderInspector();
}

async function runAction(button) {
  state.error = null;
  button.disabled = true;
  try {
    if (!tauri) throw 'Actions work in the app only';
    await tauri.core.invoke('action', { kind: button.dataset.action, id: button.dataset.id });
  } catch (error) {
    state.error = String(error);
  }
  renderInspector();
}

$('cols').addEventListener('click', e => { const n = e.target.closest('.node'); if (n) select(n.dataset.node); });
$('cols').addEventListener('keydown', e => {
  const n = e.target.closest('.node');
  if (n && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); select(n.dataset.node); }
});
$('inspector').addEventListener('click', e => {
  if (e.target.closest('[data-close]')) return select(state.selected);
  const b = e.target.closest('[data-action]');
  if (b) runAction(b);
});
addEventListener('keydown', e => { if (e.key === 'Escape' && state.selected) select(state.selected); });
for (const b of document.querySelectorAll('.seg button')) b.addEventListener('click', () => {
  state.range = b.dataset.range;
  for (const x of document.querySelectorAll('.seg button')) x.setAttribute('aria-pressed', String(x === b));
  render();
});
addEventListener('resize', () => drawEdges(vmNow()));

async function start() {
  if (tauri) {
    state.snapshot = await tauri.core.invoke('get_snapshot');
    await tauri.event.listen('snapshot', event => { state.snapshot = event.payload; render(); });
  } else {
    // Browser preview: index.html?fixture=busy, times moved to now.
    const name = new URLSearchParams(location.search).get('fixture') ?? 'busy';
    const raw = await (await fetch(`fixtures/${name}.json`)).json();
    state.snapshot = shiftTimes(raw, Date.now());
    const sel = new URLSearchParams(location.search).get('sel');
    if (sel) state.selected = sel;
  }
  render();
  setInterval(tick, 1000);
  setInterval(render, 30_000);
  requestAnimationFrame(loop);
}
start();
