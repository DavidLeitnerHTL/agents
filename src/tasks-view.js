import { enterView, replaceContent } from './motion.js';
import { esc, originalTitleHtml } from './render.js';
import { resolveTitle } from './titles.js';

export function taskTitle(template, folder, prompt) {
  const project = folder.split(/[\\/]/).filter(Boolean).at(-1) ?? folder;
  const task = resolveTitle({ title: prompt, folder }, 'Orchestra task').text;
  const values = { project, task };
  const title = template.replace(/\{(project|task)\}/g, (_, key) => values[key]).trim() || task;
  return Array.from(title.replace(/\s+/g, ' ')).slice(0, 120).join('').trimEnd();
}

const effortLabel = { low: 'Low', medium: 'Medium', high: 'High', xhigh: 'Extra high' };

export function routeText(route, planned = false) {
  const provider = route.provider === 'chat' ? 'CoS' : route.account ? 'Codex' : 'Codex default';
  const model = route.family && route.model ? `${route.family} (${route.model})`
    : route.model ?? (route.provider === 'chat' && planned ? 'Latest ChatGPT' : route.family);
  const effort = model ? effortLabel[route.effort] : '';
  return [[provider, route.account].filter(Boolean).join(' '), model, effort].filter(Boolean).join(' · ');
}

export function deliveryText(status) {
  return {
    queued: 'Queued for the next turn', checking: 'Checking delivery',
    delivered: 'Delivered to CoS', ended: 'Worker ended before delivery', unknown: 'Delivery could not be confirmed',
  }[status];
}

function fallbackText(plan, write) {
  const status = { off: 'offline', ready: 'available', exhausted: 'at limit', 'no-subscription': 'subscription unavailable' };
  const slots = plan.chatAccounts.map(account => {
    const time = account.until && new Date(account.until).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const detail = status[account.status] ?? account.status;
    return `${account.name} ${detail}${time ? ' until ' + time : ''}`;
  }).join(', ');
  const access = write ? '' : ' CoS gets a read-only instruction. Codex enforces access in its sandbox.';
  if (plan.route.provider === 'chat') return `Codex slots are unavailable. CoS chooses a slot at launch (${slots}).${access}`;
  if (plan.chatStatus === 'exhausted') return `CoS fallback is paused while its slots are at their limits (${slots}).${access}`;
  return `If Codex reaches a limit, Orchestra tries another slot, then CoS with its latest ChatGPT model on high (${slots}).${access}`;
}

export function connectTasks(invoke) {
  const $ = id => document.getElementById(`task-${id}`);
  const folder = $('folder');
  const prompt = $('prompt');
  const start = $('start');
  const preset = $('preset');
  const worker = $('worker');
  const correction = $('correction');
  let visible = false, settingsLoaded = false, loadingSettings = false, polling = false, started = false, sending = false;
  let clock, plan, planEffort, reviewing = false, requestedWorker, visibleLaunch = '';
  let folders = [], presets = [], editor, previousStatus;

  const settings = () => ({ folder: folder.value, write: $('mode').value === 'write', effort: $('effort').value || null });
  const selectedPreset = () => presets.find(row => String(row.id) === preset.value);

  function notice(target, message, error = false) {
    const node = $(target);
    if (node.textContent !== message) node.textContent = message;
    node.classList.toggle('tone-alert', error);
    node.hidden = !message && target !== 'start-status';
  }

  function updateFolders(selected = folder.value) {
    const options = [...new Set([...folders, selected].filter(Boolean))];
    folder.replaceChildren(new Option('Choose a recent folder', ''), ...options.map(path => new Option(path, path)));
    folder.value = selected;
    available();
  }

  function updatePresets(id = preset.value) {
    preset.replaceChildren(new Option('Choose a preset', ''), ...presets.map(row => new Option(row.name, row.id)));
    preset.value = id === '' || presets.some(row => String(row.id) === String(id)) ? id : '';
    $('preset-edit').disabled = !selectedPreset();
  }

  function available() {
    start.disabled = !plan || planEffort !== settings().effort || reviewing || started || !folder.value || !prompt.value.trim();
  }

  async function loadSettings() {
    if (loadingSettings) return;
    loadingSettings = true;
    $('preset-new').disabled = true;
    try {
      const data = await invoke('task_settings');
      folders = data.folders;
      presets = data.presets;
      settingsLoaded = true;
      updateFolders();
      updatePresets();
    } catch (error) {
      notice('preset-status', String(error), true);
    } finally {
      loadingSettings = false;
      $('preset-new').disabled = false;
    }
  }

  async function preview() {
    if (!invoke || reviewing) return;
    reviewing = true;
    const effort = settings().effort;
    $('preview-refresh').disabled = true;
    $('route').textContent = 'Checking Orchestra…';
    $('fallback').textContent = '';
    available();
    try {
      plan = await invoke('task_preview', { effort });
      planEffort = effort;
      $('route').textContent = routeText(plan.route, true);
      $('fallback').textContent = fallbackText(plan, settings().write);
    } catch (error) {
      plan = null;
      $('route').textContent = String(error);
    } finally {
      reviewing = false;
      $('preview-refresh').disabled = false;
      if (settings().effort !== effort) preview();
      available();
    }
  }

  function editPreset(row) {
    editor = row?.id ?? null;
    const name = $('preset-name');
    name.value = row?.name ?? '';
    $('template').value = row?.titleTemplate ?? '';
    $('preset-delete').hidden = !row;
    $('preset-delete').textContent = 'Delete preset';
    $('preset-editor').hidden = false;
    notice('preset-status', '');
    name.focus();
  }

  function closeEditor() {
    editor = undefined;
    $('preset-editor').hidden = true;
  }

  async function changePreset(remove) {
    if (!invoke || editor === undefined) return;
    if (remove && $('preset-delete').textContent !== 'Confirm delete') {
      $('preset-delete').textContent = 'Confirm delete';
      return;
    }
    const id = editor;
    const fields = { ...settings(), id, name: $('preset-name').value.trim(), titleTemplate: $('template').value.trim() };
    if (!remove && (!fields.folder || !fields.name)) {
      notice('preset-status', 'Choose a project folder and enter a preset name.', true);
      return;
    }
    const controls = [...$('presets').querySelectorAll('button, input, select')];
    controls.forEach(control => { control.disabled = true; });
    try {
      presets = remove ? await invoke('task_preset_delete', { id }) : await invoke('task_preset_save', { preset: fields });
      updatePresets(remove ? '' : id ?? presets.at(-1)?.id);
      closeEditor();
      notice('preset-status', remove ? 'Preset deleted.' : 'Preset saved.');
    } catch (error) {
      notice('preset-status', String(error), true);
    } finally {
      controls.forEach(control => { control.disabled = false; });
      $('preset-edit').disabled = !selectedPreset();
    }
  }

  function rows(target, data) {
    const key = JSON.stringify(data);
    const list = $(target);
    if (list.dataset.rows === key) return;
    list.dataset.rows = key;
    const occurrences = new Map();
    replaceContent(list, data.map(({ id, title, state, detail, status }) => {
      const occurrence = (occurrences.get(id) ?? 0) + 1;
      occurrences.set(id, occurrence);
      const resolved = resolveTitle({ title }, 'Orchestra run');
      return `<li data-motion-row="${esc(id)}:${occurrence}">
        <strong title="${esc(resolved.original)}">${esc(resolved.text)}</strong><span class="task-note">${esc(detail)}</span>
        <span class="task-note ${esc(state)}">${esc(status)}</span>
        ${originalTitleHtml(resolved)}
      </li>`;
    }).join(''));
  }

  function showStatus(data) {
    const key = JSON.stringify(data.workers);
    if (worker.dataset.workers !== key) {
      const selected = worker.value;
      worker.dataset.workers = key;
      worker.replaceChildren(new Option('Choose a worker', ''), ...data.workers.map(job => {
        const title = resolveTitle(job, 'Orchestra run');
        const option = new Option([title.text, job.project, job.account && `CoS ${job.account}`].filter(Boolean).join(' · '), job.id);
        option.title = title.original;
        return option;
      }));
      if (data.workers.some(job => job.id === selected)) worker.value = selected;
      else if (selected && correction.value.trim()) {
        notice('follow-status', 'The selected worker stopped. Choose a worker for this correction.', true);
      }
    }
    if (requestedWorker && data.workers.some(job => job.id === requestedWorker)) {
      worker.value = requestedWorker;
      requestedWorker = null;
      notice('follow-status', '');
    }
    $('no-worker').hidden = data.workers.length > 0;
    $('follow-form').hidden = !data.workers.length;
    $('send').disabled = sending || !worker.value;
    $('no-runs').hidden = data.runs.length > 0;
    rows('deliveries', data.followUps.map(row => ({
      id: JSON.stringify([row.workerId, row.preview]), title: row.title, detail: row.preview,
      state: row.status, status: deliveryText(row.status),
    })));
    rows('runs', data.runs.map(row => ({
      id: row.id, title: row.title, state: row.state,
      detail: row.route ? [routeText(row.route), row.route.fallback ? 'Fallback from Codex' : '',
        row.route.switchedFrom ? `Switched from ${row.route.switchedFrom}` : ''].filter(Boolean).join(' · ') : '',
      status: { starting: 'Starting', running: 'Running', finished: 'Finished', failed: `Failed (exit ${row.exit})`,
        stopped: 'Stopped before reporting a route' }[row.state],
    })));
    if (visibleLaunch && data.runs.some(run => run.id === visibleLaunch && run.state !== 'starting')) {
      visibleLaunch = '';
      notice('start-status', '');
    }
  }

  async function poll() {
    if (!visible || document.hidden || !invoke || polling) return;
    polling = true;
    const requested = requestedWorker;
    try {
      previousStatus = await invoke('task_status');
      showStatus(previousStatus);
      if (requestedWorker && requestedWorker === requested) {
        requestedWorker = null;
        notice('follow-status', 'That CoS worker has already stopped.', true);
      }
    } catch (error) {
      notice('follow-status', String(error), true);
    } finally {
      polling = false;
    }
  }

  $('presets-toggle').addEventListener('click', event => {
    $('presets').hidden = !$('presets').hidden;
    $('presets-toggle').setAttribute('aria-expanded', String(!$('presets').hidden));
    enterView($('presets'), !$('presets').hidden && event.detail > 0);
  });
  preset.addEventListener('change', () => {
    closeEditor();
    notice('preset-status', '');
    const row = selectedPreset();
    $('preset-edit').disabled = !row;
    if (!row) return;
    $('mode').value = row.write ? 'write' : 'read';
    if (plan) $('fallback').textContent = fallbackText(plan, row.write);
    $('effort').value = row.effort ?? '';
    updateFolders(row.folder);
    if (settings().effort !== planEffort) preview();
  });
  $('preset-new').addEventListener('click', () => editPreset());
  $('preset-edit').addEventListener('click', () => editPreset(selectedPreset()));
  $('preset-save').addEventListener('click', () => changePreset(false));
  $('preset-delete').addEventListener('click', () => changePreset(true));
  $('preset-cancel').addEventListener('click', closeEditor);
  for (const id of ['preset-name', 'template']) $(id).addEventListener('keydown', event => {
    if (event.key === 'Enter') { event.preventDefault(); changePreset(false); }
  });
  $('browse').addEventListener('click', async () => {
    $('browse').disabled = true;
    try {
      const selected = await invoke('task_browse', { folder: folder.value || null });
      if (selected) {
        folders = [selected, ...folders.filter(path => path !== selected)];
        updateFolders(selected);
      }
    } catch (error) {
      notice('start-status', String(error), true);
    } finally {
      $('browse').disabled = !invoke;
    }
  });
  $('preview-refresh').addEventListener('click', preview);
  $('effort').addEventListener('change', preview);
  $('mode').addEventListener('change', () => {
    if (plan && !reviewing) $('fallback').textContent = fallbackText(plan, settings().write);
  });
  folder.addEventListener('change', available);
  prompt.addEventListener('input', available);
  worker.addEventListener('change', () => { $('send').disabled = sending || !worker.value; });
  $('form').addEventListener('submit', async event => {
    event.preventDefault();
    if (start.disabled) return;
    const task = settings();
    const text = prompt.value;
    const title = taskTitle(selectedPreset()?.titleTemplate ?? '', task.folder, text);
    started = true;
    available();
    notice('start-status', 'Starting Orchestra…');
    try {
      visibleLaunch = await invoke('task_launch', { task, title, prompt: text });
      if (prompt.value === text) prompt.value = '';
      notice('start-status', 'Task launched in the background.');
      poll();
    } catch (error) {
      notice('start-status', String(error), true);
    } finally {
      started = false;
      available();
    }
  });
  $('follow-form').addEventListener('submit', async event => {
    event.preventDefault();
    const id = worker.value;
    const message = correction.value;
    if (!invoke || sending || !id || !message.trim()) return;
    sending = $('send').disabled = true;
    notice('follow-status', 'Queueing follow-up…');
    try {
      await invoke('task_follow_up', { worker: id, message });
      if (correction.value === message && worker.value === id) correction.value = '';
      notice('follow-status', 'Queued for the next turn.');
      poll();
    } catch (error) {
      notice('follow-status', String(error), true);
    } finally {
      sending = false;
      $('send').disabled = !worker.value;
    }
  });

  if (!invoke) {
    $('route').textContent = 'Open Agents to preview and start a task.';
    $('browse').disabled = $('preview-refresh').disabled = $('preset-new').disabled = true;
  }
  document.addEventListener('visibilitychange', poll);
  return (open, id) => {
    visible = open;
    clearInterval(clock);
    if (!visible || !invoke) return;
    if (id) requestedWorker = id;
    if (previousStatus) showStatus(previousStatus);
    if (!settingsLoaded) loadSettings();
    preview();
    poll();
    clock = setInterval(poll, 2500);
  };
}
