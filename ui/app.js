import { api, listen, isDemo } from './api.js';
import { icon } from './icons.js';

// ================================================================== helpers

const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
const fmtNum = (n) => (n == null ? '—' : Number(n).toLocaleString());
const short = (n) => (n == null ? '—' : n >= 1e6 ? (n / 1e6).toFixed(1).replace(/\.0$/, '') + 'M' : n >= 1e3 ? (n / 1e3).toFixed(1).replace(/\.0$/, '') + 'K' : String(n));
function fmtDur(ms) {
  if (ms < 0) ms = 0;
  const s = Math.floor(ms / 1000), m = Math.floor(s / 60), h = Math.floor(m / 60), d = Math.floor(h / 24);
  if (d) return `${d}d ${h % 24}h`;
  if (h) return `${h}h ${m % 60}m`;
  if (m) return `${m}m ${s % 60}s`;
  return `${s}s`;
}
function ago(t) {
  if (!t) return 'never';
  const ms = Date.now() - t;
  if (ms < 60_000) return 'just now';
  const m = Math.floor(ms / 60_000), h = Math.floor(m / 60), d = Math.floor(h / 24);
  if (d) return `${d}d ago`;
  if (h) return `${h}h ago`;
  return `${m}m ago`;
}
const fmtMem = (mb) => (mb == null ? '—' : mb >= 1024 ? (mb / 1024).toFixed(1) + ' GB' : mb + ' MB');
const clock = (t) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

function sparkline(pts, w = 200, h = 40) {
  const vals = (pts || []).map((p) => p[1]);
  if (vals.length < 2) return '<div class="spark-empty muted small">Not enough history yet</div>';
  const min = Math.min(...vals), max = Math.max(...vals), span = max - min || 1;
  const step = w / (vals.length - 1);
  const pad = 3;
  const xy = vals.map((v, i) => [i * step, pad + (h - pad * 2) * (1 - (v - min) / span)]);
  const line = xy.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`).join(' ');
  const area = `${line} L${w} ${h} L0 ${h} Z`;
  return `<svg class="spark" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none"><path class="spark-area" d="${area}"/><path class="spark-line" d="${line}"/></svg>`;
}

function cookieAge(a) {
  const base = a.loginAt || a.addedAt || a.lastChecked;
  if (!base) return null;
  const days = Math.floor((Date.now() - base) / 86400000);
  return days;
}
const errText = (e) => (typeof e === 'string' ? e : e?.message || String(e));
const COLORS = ['#e5396b', '#4f7bff', '#38bdf8', '#22c55e', '#f59e0b', '#ef4444', '#ec4899', '#14b8a6', '#a3a3a3'];

// ================================================================== state

const S = {
  status: null,
  snap: null,
  view: 'accounts',
  folder: 'all', // all | fav | none | <folder id>
  tag: null,
  filter: 'all',
  search: '',
  sort: 'custom',
  selected: new Set(),
  lastClicked: null,
  drawer: null,
  target: null, // { target, label, game }
  resolving: false,
  servers: { game: null, placeId: null, list: [], cursor: null, desc: true, loading: false, hideFull: true, error: null },
  gameSearch: { q: '', results: [], loading: false },
  activityTab: 'history',
  sessionView: 'table',
  lastActivity: Date.now(),
};

const acct = (id) => S.snap?.accounts.find((a) => a.id === id);
const folderOf = (id) => S.snap?.folders.find((f) => f.id === id);
const sessionOf = (id) => S.snap?.sessions.sessions.find((s) => s.accountId === id);
const presenceOf = (id) => S.snap?.presence?.[id];
const nameOf = (a) => a.alias || a.displayName || a.username;

function statusOf(a) {
  const s = sessionOf(a.id);
  const p = presenceOf(a.id);
  if (a.sessionOk === false) return { key: 'expired', label: 'Session expired' };
  if (a.needsAttention) return { key: 'attention', label: 'Needs attention' };
  if (s && ['queued', 'launching', 'rejoining'].includes(s.status)) return { key: s.status, label: { queued: 'Queued', launching: 'Launching…', rejoining: 'Rejoining' }[s.status] };
  if (p?.userPresenceType === 2) return { key: 'ingame', label: p.lastLocation ? `In ${p.lastLocation}` : 'In game' };
  if (s?.status === 'running') return { key: 'ingame', label: s.location ? `In ${s.location}` : 'Client running' };
  if (p?.userPresenceType === 3) return { key: 'studio', label: 'In Studio' };
  if (p?.userPresenceType === 1) return { key: 'online', label: 'Online' };
  return { key: 'offline', label: a.lastLaunched ? `Played ${ago(a.lastLaunched)}` : 'Offline' };
}

// ================================================================== updates

function renderUpdate() {
  const el = $('#update');
  const u = S.update;
  if (!u || (S.updateDismissed && !S.updating)) { el.hidden = true; return; }
  el.hidden = false;
  if (S.updating) {
    const p = S.updateProgress;
    const pct = p?.total ? Math.min(100, Math.round((p.downloaded / p.total) * 100)) : null;
    el.innerHTML = `${icon('download')}<div class="grow"><b>Updating to Lowdy ${esc(u.version)}…</b>
      <p class="muted small">${pct === null ? 'Downloading' : `Downloading ${pct}%`}. Lowdy restarts by itself when it's done.</p>
      <div class="update-bar"><i style="width:${pct ?? 8}%"></i></div></div>`;
    return;
  }
  el.innerHTML = `${icon('download')}<div class="grow"><b>Lowdy ${esc(u.version)} is ready</b>
    <p class="muted small">You have ${esc(u.current)}. Roblox clients that are open keep running while Lowdy restarts.</p></div>
    <button class="btn ghost sm" data-act="dismiss-update">Later</button>
    <button class="btn primary sm" data-act="install-update">Restart &amp; update</button>`;
}

async function installUpdate() {
  if (S.updating) return;
  S.updating = true;
  renderUpdate();
  try {
    await api('install_update');
  } catch (e) {
    S.updating = false;
    renderUpdate();
    toast(errText(e), 'error', 7000);
  }
}

// ================================================================== toasts & modals

function toast(msg, kind = 'info', ms = 3800) {
  const el = document.createElement('div');
  el.className = `toast ${kind}`;
  el.innerHTML = `${icon(kind === 'error' ? 'alert' : kind === 'success' ? 'check' : 'zap')}<span>${esc(msg)}</span>`;
  $('#toasts').append(el);
  setTimeout(() => el.classList.add('out'), ms);
  setTimeout(() => el.remove(), ms + 400);
}

async function run(fn, ok) {
  try {
    const r = await fn();
    if (ok) toast(typeof ok === 'function' ? ok(r) : ok, 'success');
    return r;
  } catch (e) {
    toast(errText(e), 'error', 6000);
    throw e;
  }
}

let closeModal = null;

/** Generic modal. `body` is HTML; resolves with form values or null. */
function modal({ title, body, confirm = 'Save', danger = false, wide = false, cancel = 'Cancel', onOpen }) {
  return new Promise((resolve) => {
    const root = $('#modal-root');
    // Only one at a time: opening another cancels the first.
    closeModal?.();
    root.innerHTML = `
      <div class="modal-backdrop"></div>
      <form class="modal ${wide ? 'wide' : ''}" autocomplete="off">
        <h3>${esc(title)}</h3>
        <div class="modal-body">${body}</div>
        <div class="modal-actions">
          ${cancel ? `<button type="button" class="btn ghost" data-m="cancel">${esc(cancel)}</button>` : ''}
          ${confirm ? `<button type="submit" class="btn ${danger ? 'danger' : 'primary'}">${esc(confirm)}</button>` : ''}
        </div>
      </form>`;
    root.classList.add('open');
    const form = $('form', root);
    const close = (v) => { root.classList.remove('open'); root.innerHTML = ''; closeModal = null; resolve(v); };
    closeModal = () => close(null);
    $('.modal-backdrop', root).onclick = () => close(null);
    $('[data-m=cancel]', root)?.addEventListener('click', () => close(null));
    // Braces matter: returning false from an on* handler cancels the key press.
    form.onkeydown = (e) => { if (e.key === 'Escape') close(null); };
    form.onsubmit = (e) => {
      e.preventDefault();
      const v = Object.fromEntries(new FormData(form).entries());
      $$('input[type=checkbox]', form).forEach((c) => (v[c.name] = c.checked));
      close(v);
    };
    onOpen?.(form, close);
    setTimeout(() => ($('[autofocus]', form) || $('input,textarea,select', form))?.focus(), 30);
  });
}

const confirmBox = (title, text, confirm = 'Confirm', danger = true) =>
  modal({ title, body: `<p class="muted">${text}</p>`, confirm, danger }).then((v) => v !== null);

// ================================================================== data

let refetchTimer = null;
async function refetch() {
  if (!S.status?.unlocked) return;
  try {
    S.snap = await api('get_snapshot');
    S.selected.forEach((id) => { if (!acct(id)) S.selected.delete(id); });
    applyAppearance();
    renderAll();
  } catch (e) {
    if (String(e).includes('locked')) await boot();
  }
}
const refetchSoon = () => { clearTimeout(refetchTimer); refetchTimer = setTimeout(refetch, 80); };

function applyAppearance() {
  const s = S.snap?.settings;
  if (!s) return;
  document.body.dataset.theme = s.theme || 'raspberry';
  // Accent swatch (if the user picked one) overrides the theme accent.
  document.body.style.setProperty('--accent', s.accent || '#e5396b');
  document.body.classList.toggle('compact', s.density === 'compact');
}

async function saveSettings(patch) {
  if (!S.snap) return;
  // Apply right away, so a second change made before this one is saved builds on it.
  const next = (S.snap.settings = { ...S.snap.settings, ...patch });
  try {
    const saved = await run(() => api('update_settings', { settings: next }));
    if (S.snap?.settings === next) S.snap.settings = saved;
  } catch (e) {
    await refetch(); // show what was really saved
    throw e;
  }
  applyAppearance();
}

// ================================================================== lock screen

async function boot() {
  S.status = await api('vault_status');
  if (S.status.unlocked) return enterApp();
  if (S.status.exists && S.status.mode !== 'password') {
    try {
      S.status = await api('vault_unlock', { password: null });
      return enterApp();
    } catch (e) {
      return renderLock(errText(e));
    }
  }
  renderLock();
}

function renderLock(error = '') {
  document.body.classList.add('locked');
  const first = !S.status.exists;
  const needsPw = S.status.mode === 'password';
  const subtitle = first
    ? 'Your logins are encrypted on this PC and never leave it. Choose how to protect them.'
    : needsPw
    ? 'Enter your master password to unlock your accounts.'
    : 'Locked. Unlock with your Windows account to reopen your accounts.';
  const unlockForm = needsPw
    ? `<form id="unlock-form">
          <input type="password" name="pw" placeholder="Master password" autocomplete="current-password" autofocus required>
          <button class="btn primary block">${icon('lock')} Unlock</button>
        </form>`
    : `<form id="unlock-form">
          <button class="btn primary block">${icon('shield')} Unlock with Windows</button>
        </form>`;
  $('#lock').innerHTML = `
    <div class="lock-card">
      <div class="lock-logo">${icon('logo')}</div>
      <h1>${first ? 'Welcome to Lowdy' : 'Lowdy is locked'}</h1>
      <p class="muted">${subtitle}</p>
      ${first ? `
        <div class="choice-grid">
          <button class="choice" data-mode="password">${icon('key')}<b>Master password</b><span>Strongest. You type it when Lowdy opens.</span></button>
          <button class="choice" data-mode="os" ${S.status.osProtectionAvailable ? '' : 'disabled'}>${icon('shield')}<b>Windows account</b><span>No password. Only your Windows user can open the vault.</span></button>
        </div>
        <form id="create-form" class="hidden">
          <input type="password" name="pw" placeholder="Master password (6+ characters)" autocomplete="new-password" required minlength="6">
          <input type="password" name="pw2" placeholder="Confirm password" autocomplete="new-password" required>
          <button class="btn primary block">Create vault</button>
        </form>` : unlockForm}
      <p class="lock-error">${esc(error)}</p>
      ${!first ? `<button class="link lock-reset" id="lock-reset">Can't unlock? Start over</button>` : ''}
      ${isDemo ? '<p class="muted small">Browser preview: any value unlocks the demo data.</p>' : ''}
    </div>`;
  const err = (m) => ($('.lock-error').textContent = m);
  $$('.choice').forEach((b) => (b.onclick = async () => {
    if (b.dataset.mode === 'os') {
      try { S.status = await api('vault_create', { password: null }); enterApp(); } catch (e) { err(errText(e)); }
    } else {
      $('#create-form').classList.remove('hidden');
      $('.choice-grid').classList.add('hidden');
      $('#create-form input').focus();
    }
  }));
  const cf = $('#create-form');
  if (cf) cf.onsubmit = async (e) => {
    e.preventDefault();
    const { pw, pw2 } = Object.fromEntries(new FormData(cf));
    if (pw !== pw2) return err("The passwords don't match.");
    err('Creating vault…');
    try { S.status = await api('vault_create', { password: pw }); enterApp(); } catch (x) { err(errText(x)); }
  };
  const reset = $('#lock-reset');
  if (reset) reset.onclick = async () => {
    const ok = await confirmBox(
      'Start over?',
      "This deletes the locked vault and its saved logins on this PC, then lets you set it up again. It can't be undone. If you have an encrypted backup, you can restore it afterward from Settings. The Roblox accounts themselves are not affected.",
      'Delete vault & start over',
    );
    if (!ok) return;
    try { S.status = await api('reset_vault'); renderLock(); } catch (x) { err(errText(x)); }
  };
  const uf = $('#unlock-form');
  if (uf) {
    setTimeout(() => ($('input', uf) || $('button', uf))?.focus(), 50);
    uf.onsubmit = async (e) => {
      e.preventDefault();
      const btn = $('button', uf);
      if (btn) btn.disabled = true;
      err('Unlocking…');
      const pw = $('input', uf) ? new FormData(uf).get('pw') : null;
      try {
        S.status = await api('vault_unlock', { password: pw });
        await enterApp();
      } catch (x) {
        console.error('unlock failed', x);
        err(errText(x) || 'Unlock failed. Try quitting Lowdy from the tray and reopening it.');
        $('input', uf)?.select();
      } finally {
        if (btn) btn.disabled = false;
      }
    };
  }
}

async function enterApp() {
  document.body.classList.remove('locked');
  $('#lock').innerHTML = '';
  S.snap = await api('get_snapshot');
  S.lastActivity = Date.now();
  applyAppearance();
  if (S.snap.settings.lastTarget && !S.target) {
    $('#target-input').value = S.snap.settings.lastTarget;
    resolveTarget(true);
  }
  renderAll();
  const stale = S.snap.accounts.some((a) => !a.lastChecked || Date.now() - a.lastChecked > 15 * 60_000);
  if (stale && !isDemo) api('refresh_accounts', { ids: null }).catch(() => {});
}

async function lockNow() {
  S.status = await api('vault_lock');
  S.snap = null;
  S.selected.clear();
  S.drawer = null;
  S.target = null;
  // Leave nothing from the vault behind the lock screen.
  closeModal?.();
  for (const id of ['#palette', '#sidebar', '#content', '#drawer', '#bulk', '#toasts']) $(id).innerHTML = '';
  $('#palette').classList.remove('open');
  $('#bulk').classList.remove('show');
  $('#target-input').value = '';
  $('#job-input').value = '';
  $('#search').value = S.search = '';
  document.body.classList.remove('drawer-open');
  renderLock();
}

// ================================================================== rendering

function renderAll(now = false) {
  if (!S.snap) return;
  renderSidebar();
  renderHeader();
  renderTargetChip();
  renderContent(now);
  renderDrawer();
  renderBulk();
}

function counts() {
  const a = S.snap.accounts;
  const running = S.snap.sessions.sessions.filter((s) => ['running', 'launching', 'queued', 'rejoining'].includes(s.status)).length;
  return { total: a.length, fav: a.filter((x) => x.favorite).length, none: a.filter((x) => !x.folder || !folderOf(x.folder)).length, running };
}

function renderSidebar() {
  if (!S.snap) return;
  const c = counts();
  const nav = [
    ['accounts', 'users', 'Accounts', c.total],
    ['sessions', 'zap', 'Sessions', c.running || ''],
    ['servers', 'server', 'Servers', ''],
    ['games', 'gamepad', 'Games', ''],
    ['activity', 'activity', 'Activity', ''],
    ['settings', 'settings', 'Settings', ''],
  ];
  const tags = [...new Set(S.snap.accounts.flatMap((a) => a.tags))].sort();
  const fcount = (id) => S.snap.accounts.filter((a) => a.folder === id).length;
  const folderItem = (key, label, ic, n, color) => `
    <button class="side-item ${S.view === 'accounts' && S.folder === key ? 'active' : ''}" data-folder="${key}" data-drop="${key}">
      ${color ? `<span class="dot" style="background:${esc(color)}"></span>` : icon(ic)}
      <span class="grow">${esc(label)}</span><span class="count">${n}</span>
    </button>`;
  $('#sidebar').innerHTML = `
    <div class="brand">${icon('logo')}<span>Lowdy</span>${isDemo ? '<em>preview</em>' : ''}</div>
    <nav>${nav.map(([v, ic, l, n]) => `
      <button class="nav-item ${S.view === v ? 'active' : ''}" data-view="${v}">${icon(ic)}<span class="grow">${l}</span>${n !== '' ? `<span class="count ${v === 'sessions' && n ? 'live' : ''}">${n}</span>` : ''}</button>`).join('')}
    </nav>
    <div class="side-section">
      <div class="side-head"><span>Folders</span><button class="icon-btn sm" data-act="new-folder" title="New folder">${icon('plus')}</button></div>
      ${folderItem('all', 'All accounts', 'layers', c.total)}
      ${folderItem('fav', 'Favorites', 'star', c.fav)}
      ${S.snap.folders.sort((a, b) => a.order - b.order).map((f) => folderItem(f.id, f.name, 'folder', fcount(f.id), f.color)).join('')}
      ${folderItem('none', 'Unsorted', 'folder', c.none)}
    </div>
    ${S.snap.presets.length ? `<div class="side-section">
      <div class="side-head"><span>Presets</span></div>
      ${S.snap.presets.map((p) => `
        <div class="preset" data-preset="${p.id}">
          <button class="preset-run" data-act="run-preset" title="Launch ${esc(p.name)}">${icon('play')}<span class="grow">${esc(p.name)}</span><span class="count">${p.accountIds.length}</span></button>
          <button class="icon-btn sm" data-act="edit-preset" title="Edit preset">${icon('more')}</button>
        </div>`).join('')}
    </div>` : ''}
    ${tags.length ? `<div class="side-section">
      <div class="side-head"><span>Tags</span></div>
      <div class="tag-cloud">${tags.map((t) => `<button class="tag ${S.tag === t ? 'on' : ''}" data-tag="${esc(t)}">#${esc(t)}</button>`).join('')}</div>
    </div>` : ''}
    <div class="side-foot">
      <span class="pill ${S.snap.settings.multiRoblox ? 'ok' : ''}" title="Multi-Roblox lets several clients run at once">${icon('layers')} Multi ${S.snap.settings.multiRoblox ? 'on' : 'off'}</span>
      <div class="row-gap">
        <button class="icon-btn" data-act="panic" title="Panic: close all Roblox and lock (Ctrl+Shift+P)">${icon('power')}</button>
        <button class="icon-btn" data-act="lock" title="Lock vault">${icon('lock')}</button>
      </div>
    </div>`;
}

const TITLES = { accounts: 'Accounts', sessions: 'Sessions', servers: 'Server browser', games: 'Games', activity: 'Activity', settings: 'Settings' };

function renderHeader() {
  if (!S.snap) return;
  let sub = '';
  if (S.view === 'accounts') {
    const f = S.folder === 'all' ? 'All accounts' : S.folder === 'fav' ? 'Favorites' : S.folder === 'none' ? 'Unsorted' : folderOf(S.folder)?.name || 'Folder';
    const robux = visibleAccounts().reduce((n, a) => n + (a.robux || 0), 0);
    sub = f + (S.tag ? ` · #${S.tag}` : '') + (robux ? ` · ${fmtNum(robux)} Robux` : '');
  }
  $('#view-title').innerHTML = `<h1>${TITLES[S.view]}</h1>${sub ? `<span class="crumb">${esc(sub)}</span>` : ''}`;
}

function renderTargetChip() {
  if (!S.snap) return;
  const chip = $('#target-chip');
  const t = S.target;
  if (S.resolving) chip.innerHTML = `<span class="spinner"></span>`;
  else if (t) chip.innerHTML = t.game?.iconUrl ? `<img src="${esc(t.game.iconUrl)}" alt="">` : icon(t.target.kind === 'follow' ? 'user' : t.target.kind === 'app' ? 'home' : 'gamepad');
  else chip.innerHTML = icon('link');
  $('#target-label').textContent = t ? t.label : S.resolving ? 'Looking it up…' : 'No game selected';
  $('#target-label').classList.toggle('muted', !t);
  const n = S.selected.size;
  const btn = $('#launch-btn');
  btn.innerHTML = `${icon('play')} ${n ? `Launch ${n}` : 'Launch'}`;
  const typed = !!$('#target-input').value.trim();
  btn.disabled = !(t || typed) || !n;
  btn.title = !(t || typed) ? 'Pick a game first' : !n ? 'Select accounts to launch' : '';
}

/** The focused field in `el`, if redrawing would get in the way of using it. */
function editing(el) {
  const f = document.activeElement;
  return el.contains(f) && f.matches('textarea,select,input:not([type=checkbox])') ? f : null;
}

/** Redraw `el` and put focus, text and cursor back where they were. */
function redraw(el, html) {
  const f = el.contains(document.activeElement) ? document.activeElement : null;
  const fields = 'input,textarea,select,button';
  const same = (x) => ['name', 'data-act', 'data-setting', 'data-setting-text', 'data-setting-local', 'data-field', 'data-tag', 'data-color', 'data-filter', 'data-job', 'data-place'].every((k) => x.getAttribute(k) === f.getAttribute(k))
    && x.tagName === f.tagName && x.closest('[data-id]')?.dataset.id === f.closest('[data-id]')?.dataset.id;
  const typed = f?.matches('textarea,input:not([type=checkbox])') ? { value: f.value, at: f.type === 'number' ? null : [f.selectionStart, f.selectionEnd] } : null;
  el.innerHTML = html;
  const next = f && $$(fields, el).find(same);
  if (!next) return;
  if (typed) next.value = typed.value;
  next.focus({ preventScroll: true });
  if (typed?.at) next.setSelectionRange(...typed.at);
}

/**
 * Updates from the background wait while someone is typing or has a list open.
 * Pass `now` when the redraw is the answer to something they just did.
 */
function renderContent(now = false) {
  if (!S.snap) return;
  const el = $('#content');
  if (el.dataset.view === S.view && ((now !== true && (S.pressing || editing(el))) || document.body.classList.contains('dragging'))) {
    el.dataset.dirty = '1';
    return;
  }
  el.dataset.dirty = '';
  const moved = el.dataset.view !== S.view;
  el.dataset.view = S.view;
  const views = { accounts: viewAccounts, sessions: viewSessions, servers: viewServers, games: viewGames, activity: viewActivity, settings: viewSettings };
  if (moved) el.innerHTML = views[S.view]();
  else redraw(el, views[S.view]());
}

// ------------------------------------------------------------------ accounts view

function visibleAccounts() {
  const q = S.search.trim().toLowerCase();
  let list = S.snap.accounts.filter((a) => {
    if (S.folder === 'fav' && !a.favorite) return false;
    if (S.folder === 'none' && a.folder && folderOf(a.folder)) return false;
    if (!['all', 'fav', 'none'].includes(S.folder) && a.folder !== S.folder) return false;
    if (S.tag && !a.tags.includes(S.tag)) return false;
    const st = statusOf(a).key;
    const sess = sessionOf(a.id);
    if (S.filter === 'ingame' && st !== 'ingame') return false;
    if (S.filter === 'online' && !['online', 'ingame', 'studio'].includes(st)) return false;
    if (S.filter === 'running' && !(sess && ['running', 'launching', 'queued', 'rejoining'].includes(sess.status))) return false;
    if (S.filter === 'expired' && a.sessionOk !== false) return false;
    if (S.filter === 'attention' && !a.needsAttention && a.sessionOk !== false) return false;
    if (S.filter === 'rejoin' && !a.autoRejoin) return false;
    if (q) {
      const hay = [a.username, a.displayName, a.alias, a.notes, String(a.userId), ...a.tags, folderOf(a.folder)?.name].join(' ').toLowerCase();
      if (!q.split(/\s+/).every((w) => hay.includes(w.replace(/^#/, '')))) return false;
    }
    return true;
  });
  const by = {
    name: (a, b) => nameOf(a).localeCompare(nameOf(b)),
    robux: (a, b) => (b.robux ?? -1) - (a.robux ?? -1),
    playtime: (a, b) => (b.playSecs ?? 0) - (a.playSecs ?? 0),
    recent: (a, b) => (b.lastLaunched ?? 0) - (a.lastLaunched ?? 0),
    status: (a, b) => rank(a) - rank(b),
    custom: (a, b) => (b.favorite - a.favorite) || a.order - b.order,
  };
  const rank = (a) => ({ ingame: 0, launching: 1, queued: 1, rejoining: 1, studio: 2, online: 3, offline: 4, attention: 5, expired: 6 })[statusOf(a).key] ?? 7;
  return list.sort(by[S.sort] || by.custom);
}

function avatar(a, size = '') {
  const st = statusOf(a).key;
  const initials = esc(nameOf(a).slice(0, 2).toUpperCase());
  const hue = (a.userId * 47) % 360;
  return `<div class="avatar ${size} st-${st}" style="--h:${hue}">
    ${a.avatarUrl ? `<img src="${esc(a.avatarUrl)}" alt="">` : ''}<span>${initials}</span><i class="ring"></i></div>`;
}

function sessionBadge(a) {
  const s = sessionOf(a.id);
  if (!s) return '';
  if (s.status === 'running' && !s.pid) return `<span class="run-badge" title="${esc(s.message)}">${icon('clock')}Opening</span>`;
  if (s.status === 'running') return `<span class="run-badge" title="PID ${s.pid}"><i class="live-dot"></i><span data-since="${s.startedAt}">${fmtDur(Date.now() - s.startedAt)}</span></span>`;
  if (s.status === 'rejoining') return `<span class="run-badge warn">${icon('rotate')}<span data-until="${s.nextRejoinAt || 0}">…</span></span>`;
  if (s.status === 'queued' || s.status === 'launching') return `<span class="run-badge">${icon('clock')}${s.status === 'queued' ? 'Queued' : 'Starting'}</span>`;
  if (s.status === 'failed') return `<span class="run-badge bad" title="${esc(s.message)}">${icon('alert')}Failed</span>`;
  return '';
}

function card(a) {
  const st = statusOf(a);
  const f = folderOf(a.folder);
  const stripe = a.color || f?.color;
  const sel = S.selected.has(a.id);
  return `
  <article class="card ${sel ? 'selected' : ''} ${S.drawer === a.id ? 'open' : ''}" data-id="${a.id}" draggable="true" style="${stripe ? `--stripe:${esc(stripe)}` : ''}">
    <button class="check" data-act="select" aria-label="Select">${icon('check')}</button>
    <button class="fav ${a.favorite ? 'on' : ''}" data-act="fav" aria-label="Favorite">${icon('star')}</button>
    <div class="card-top">
      ${avatar(a)}
      <div class="who">
        <div class="name">${esc(nameOf(a))}${a.premium ? `<span class="prem" title="Premium">${icon('crown')}</span>` : ''}</div>
        <div class="handle">@${esc(a.username)}</div>
      </div>
    </div>
    <div class="status st-${st.key}">${st.key === 'expired' ? icon('alert') : '<i></i>'}<span>${esc(st.label)}</span></div>
    <div class="card-meta">
      <span class="robux" title="Robux">${icon('robux')}${a.robux == null ? '—' : short(a.robux)}</span>
      ${a.autoRejoin ? `<span class="mini" title="Auto-rejoin on">${icon('rotate')}</span>` : ''}
      ${sessionBadge(a)}
    </div>
    ${a.tags.length ? `<div class="tags">${a.tags.slice(0, 4).map((t) => `<span class="tag sm">#${esc(t)}</span>`).join('')}</div>` : ''}
    <div class="card-actions">
      ${a.sessionOk === false
        ? `<button class="btn sm warn grow" data-act="relogin">${icon('key')} ${a.hasLogin ? 'Re-login' : 'Log in again'}</button>`
        : `<button class="btn sm primary grow" data-act="play" ${S.target ? '' : 'disabled title="Pick a game in the bar above"'}>${icon('play')} Play</button>`}
      <button class="btn sm ghost" data-act="details" aria-label="Details">${icon('more')}</button>
    </div>
  </article>`;
}

function row(a) {
  const st = statusOf(a);
  const f = folderOf(a.folder);
  return `
  <tr class="${S.selected.has(a.id) ? 'selected' : ''}" data-id="${a.id}" draggable="true">
    <td class="c-check"><button class="check" data-act="select">${icon('check')}</button></td>
    <td><div class="row-who">${avatar(a, 'sm')}<div><div class="name">${esc(nameOf(a))}${a.premium ? `<span class="prem">${icon('crown')}</span>` : ''}</div><div class="handle">@${esc(a.username)}</div></div></div></td>
    <td><div class="status st-${st.key}">${st.key === 'expired' ? icon('alert') : '<i></i>'}<span>${esc(st.label)}</span></div></td>
    <td>${sessionBadge(a) || '<span class="muted">—</span>'}</td>
    <td class="num">${fmtNum(a.robux)}</td>
    <td>${f ? `<span class="folder-chip"><span class="dot" style="background:${esc(f.color)}"></span>${esc(f.name)}</span>` : '<span class="muted">—</span>'}</td>
    <td>${a.tags.map((t) => `<span class="tag sm">#${esc(t)}</span>`).join(' ')}</td>
    <td class="c-act">
      <button class="icon-btn ${a.favorite ? 'on' : ''}" data-act="fav">${icon('star')}</button>
      <button class="icon-btn" data-act="play" ${S.target && a.sessionOk !== false ? '' : 'disabled'}>${icon('play')}</button>
      <button class="icon-btn" data-act="details">${icon('more')}</button>
    </td>
  </tr>`;
}

function viewAccounts() {
  const list = visibleAccounts();
  const filters = [['all', 'All'], ['ingame', 'In game'], ['online', 'Online'], ['running', 'Running'], ['rejoin', 'Auto-rejoin'], ['expired', 'Expired'], ['attention', 'Needs attention']];
  const view = S.snap.settings.view;
  const toolbar = `
    <div class="toolbar">
      <div class="chips">${filters.map(([k, l]) => `<button class="chip ${S.filter === k ? 'on' : ''}" data-filter="${k}">${l}</button>`).join('')}</div>
      <div class="grow"></div>
      <label class="select-wrap">Sort
        <select data-setting-local="sort">
          ${[['custom', 'Custom'], ['status', 'Status'], ['name', 'Name'], ['robux', 'Robux'], ['recent', 'Last played'], ['playtime', 'Play time']].map(([k, l]) => `<option value="${k}" ${S.sort === k ? 'selected' : ''}>${l}</option>`).join('')}
        </select>
      </label>
      <div class="seg">
        <button class="${view === 'grid' ? 'on' : ''}" data-act="view-grid" title="Cards">${icon('grid')}</button>
        <button class="${view === 'list' ? 'on' : ''}" data-act="view-list" title="List">${icon('list')}</button>
      </div>
      <button class="btn ghost sm" data-act="refresh-all" title="Check sessions, Robux and avatars">${icon('refresh')} Refresh</button>
    </div>`;
  if (!S.snap.accounts.length) {
    return toolbar + `
      <div class="empty big">
        <div class="empty-art">${icon('users')}</div>
        <h2>Add your first account</h2>
        <p class="muted">Log in through a secure Roblox window. Lowdy stores the session encrypted and never sees your password.</p>
        <div class="row-gap">
          <button class="btn primary" data-act="add-browser">${icon('globe')} Log in with Roblox</button>
          <button class="btn ghost" data-act="add-passkey">${icon('shield')} Windows passkey</button>
          <button class="btn ghost" data-act="add-login">${icon('key')} Username &amp; password</button>
          <button class="btn ghost" data-act="add-cookie">${icon('key')} Paste a cookie</button>
          <button class="btn ghost" data-act="import-bitwarden">${icon('lock')} Import from Bitwarden</button>
          <button class="btn ghost" data-act="import-ram">${icon('upload')} Import from RAM</button>
        </div>
      </div>`;
  }
  if (!list.length) return toolbar + `<div class="empty"><p class="muted">No accounts match these filters.</p><button class="btn ghost sm" data-act="clear-filters">Clear filters</button></div>`;
  if (view === 'list') {
    return toolbar + `<div class="table-wrap"><table class="table accounts">
      <thead><tr><th class="c-check"><button class="check ${list.every((a) => S.selected.has(a.id)) ? 'all' : ''}" data-act="select-all">${icon('check')}</button></th><th>Account</th><th>Status</th><th>Client</th><th class="num">Robux</th><th>Folder</th><th>Tags</th><th></th></tr></thead>
      <tbody>${list.map(row).join('')}</tbody></table></div>`;
  }
  return toolbar + `<div class="grid">${list.map(card).join('')}</div>`;
}

// ------------------------------------------------------------------ sessions view

function sessionTiles(ss) {
  const tile = (s) => {
    const a = acct(s.accountId);
    const cls = { running: 'ok', rejoining: 'warn', launching: 'info', queued: '', exited: 'off', failed: 'bad' }[s.status] || '';
    return `<div class="sess-tile ${cls}" data-id="${s.accountId}">
      <div class="sess-top">${a ? avatar(a, 'sm') : ''}<div class="grow"><div class="name">${esc(a ? nameOf(a) : s.label)}</div><div class="handle">${esc(s.location || s.targetLabel)}</div></div>
        <button class="icon-btn sm" data-act="focus" title="Show window" ${s.pid ? '' : 'disabled'}>${icon('eye')}</button>
        <button class="icon-btn sm danger" data-act="kill" title="Close" ${['exited', 'failed'].includes(s.status) ? 'disabled' : ''}>${icon('power')}</button></div>
      <div class="sess-foot">
        <span class="sess-state">${s.status === 'running' ? '<i class="live-dot"></i>Running' : s.status === 'rejoining' ? 'Rejoining' : s.status[0].toUpperCase() + s.status.slice(1)}</span>
        <span class="mono">${s.status === 'running' ? `<span data-since="${s.startedAt}">${fmtDur(Date.now() - s.startedAt)}</span>` : s.status === 'rejoining' ? `<span data-until="${s.nextRejoinAt || 0}">…</span>` : '—'}</span>
      </div>
    </div>`;
  };
  return `<div class="sess-tiles">${ss.map(tile).join('')}</div>`;
}

function viewSessions() {
  const ss = S.snap.sessions.sessions;
  const by = (k) => ss.filter((s) => s.status === k).length;
  const stat = (n, l, ic, cls = '') => `<div class="stat ${cls}">${icon(ic)}<div><b>${n}</b><span>${l}</span></div></div>`;
  const pill = (s) => ({
    running: `<span class="pill ok"><i class="live-dot"></i>Running</span>`,
    launching: `<span class="pill info"><span class="spinner xs"></span>Launching</span>`,
    queued: `<span class="pill">${icon('clock')}Queued</span>`,
    rejoining: `<span class="pill warn">${icon('rotate')}Rejoin in <span data-until="${s.nextRejoinAt || 0}">…</span></span>`,
    exited: `<span class="pill">Closed</span>`,
    failed: `<span class="pill bad" title="${esc(s.message)}">${icon('alert')}Failed</span>`,
  })[s.status];
  const rows = ss.map((s) => {
    const a = acct(s.accountId);
    return `<tr data-id="${s.accountId}">
      <td><div class="row-who">${a ? avatar(a, 'sm') : ''}<div><div class="name">${esc(a ? nameOf(a) : s.label)}</div><div class="handle">${a ? '@' + esc(a.username) : ''}</div></div></div></td>
      <td>${pill(s)}${s.message ? `<div class="small muted clip" title="${esc(s.message)}">${esc(s.message)}</div>` : ''}</td>
      <td><div>${esc(s.location || s.targetLabel)}</div>${s.location && s.location !== s.targetLabel ? `<div class="small muted">${esc(s.targetLabel)}</div>` : ''}</td>
      <td class="num">${s.status === 'running' ? `<span data-since="${s.startedAt}">${fmtDur(Date.now() - s.startedAt)}</span>` : '—'}</td>
      <td class="num">${s.restarts || 0}</td>
      <td class="num" title="${s.pid ? `PID ${s.pid}` : ''}">${fmtMem(s.memoryMb)}</td>
      <td><label class="switch sm" title="Auto-rejoin for this account"><input type="checkbox" data-act="toggle-rejoin" ${a?.autoRejoin ? 'checked' : ''}><i></i></label></td>
      <td class="c-act">
        <button class="icon-btn" data-act="focus" title="Show window" ${s.pid ? '' : 'disabled'}>${icon('eye')}</button>
        <button class="icon-btn" data-act="rejoin-now" title="Relaunch">${icon('rotate')}</button>
        <button class="icon-btn danger" data-act="kill" title="Close client" ${['exited', 'failed'].includes(s.status) ? 'disabled' : ''}>${icon('power')}</button>
      </td></tr>`;
  }).join('');
  return `
    <div class="stats">
      ${stat(by('running'), 'Running', 'zap', 'accent')}
      ${stat(by('rejoining') + by('launching') + by('queued'), 'Starting / rejoining', 'rotate')}
      ${stat(ss.reduce((n, s) => n + (s.restarts || 0), 0), 'Auto-rejoins', 'refresh')}
      ${stat(fmtMem(ss.reduce((n, s) => n + (s.memoryMb || 0), 0) || null), 'Memory in use', 'activity')}
      ${stat(S.snap.sessions.untracked, 'Untracked clients', 'eye')}
    </div>
    <div class="toolbar">
      <button class="btn ghost sm" data-act="tile">${icon('tile')} Arrange windows</button>
      <button class="btn ghost sm" data-act="minimize-all">${icon('chevron')} Minimize all</button>
      <button class="btn ghost sm" data-act="cancel-queue">${icon('x')} Cancel queue</button>
      <button class="btn ghost sm" data-act="clear-sessions">Clear finished</button>
      <div class="seg"><button class="${S.sessionView !== 'tiles' ? 'on' : ''}" data-act="sess-table" title="Table">${icon('list')}</button><button class="${S.sessionView === 'tiles' ? 'on' : ''}" data-act="sess-tiles" title="Live tiles">${icon('grid')}</button></div>
      <div class="grow"></div>
      <button class="btn danger sm" data-act="close-all">${icon('power')} Close all Roblox</button>
    </div>
    ${!ss.length
      ? `<div class="empty"><div class="empty-art">${icon('zap')}</div><h2>No clients running</h2><p class="muted">Select accounts, pick a game in the bar above, and press Launch.</p></div>`
      : S.sessionView === 'tiles'
      ? sessionTiles(ss)
      : `<div class="table-wrap"><table class="table">
        <thead><tr><th>Account</th><th>Status</th><th>Game</th><th class="num">Uptime</th><th class="num">Rejoins</th><th class="num">Memory</th><th>Auto-rejoin</th><th></th></tr></thead>
        <tbody>${rows}</tbody></table></div>`}
    ${!S.snap.settings.autoRejoin ? `<div class="note">${icon('alert')} Auto-rejoin is turned off in Settings, so closed clients won't restart.</div>` : ''}`;
}

// ------------------------------------------------------------------ servers view

function viewServers() {
  const sv = S.servers;
  const g = sv.game;
  const favs = S.snap.games.filter((x) => x.favorite);
  let list = sv.list;
  if (sv.hideFull) list = list.filter((s) => s.playing < s.maxPlayers);
  const n = S.selected.size;
  return `
    <div class="server-head">
      <form class="inline-form" data-form="server-place">
        <input name="place" placeholder="Place ID or game link" value="${esc(sv.placeId ?? '')}">
        <button class="btn primary">${icon('search')} Load servers</button>
      </form>
      ${favs.length ? `<div class="chips">${favs.map((f) => `<button class="chip game-chip" data-act="servers-for" data-place="${f.placeId}">${f.iconUrl ? `<img src="${esc(f.iconUrl)}" alt="">` : ''}${esc(f.name)}</button>`).join('')}</div>` : ''}
    </div>
    ${g ? `
      <div class="game-banner">
        ${gameIcon(g, 'lg')}
        <div class="grow"><h2>${esc(g.name)}</h2><div class="muted">${esc(g.creator || '')} · ${fmtNum(g.playing)} playing · place ${g.placeId}</div></div>
        <div class="row-gap">
          <button class="btn ghost sm" data-act="spread" ${n > 1 ? '' : 'disabled'} title="Put each selected account in a different server">${icon('shuffle')} Spread ${n || ''}</button>
          <button class="btn primary sm" data-act="join-smallest" ${n ? '' : 'disabled'}>${icon('play')} ${n ? `Join smallest with ${n}` : 'Select accounts to join'}</button>
        </div>
      </div>
      <div class="toolbar">
        <div class="seg text">
          <button class="${sv.desc ? 'on' : ''}" data-act="sort-desc">Most players</button>
          <button class="${!sv.desc ? 'on' : ''}" data-act="sort-asc">Fewest players</button>
        </div>
        <label class="switch-row"><label class="switch sm"><input type="checkbox" data-act="hide-full" ${sv.hideFull ? 'checked' : ''}><i></i></label>Hide full</label>
        <div class="grow"></div>
        <span class="muted small">${list.length} server${list.length === 1 ? '' : 's'}</span>
        <button class="btn ghost sm" data-act="servers-refresh">${icon('refresh')} Refresh</button>
      </div>
      ${sv.error ? `<div class="note bad">${icon('alert')} ${esc(sv.error)}</div>` : ''}
      <div class="server-list">
        ${list.map((s) => `
          <div class="server" data-job="${esc(s.id)}">
            <div class="fill"><div class="bar"><i style="width:${Math.min(100, (s.playing / Math.max(1, s.maxPlayers)) * 100)}%"></i></div><span><b>${s.playing}</b>/${s.maxPlayers}</span></div>
            <span class="muted small">${s.ping != null ? Math.round(s.ping) + ' ms' : '—'}</span>
            <span class="muted small">${s.fps != null ? Math.round(s.fps) + ' fps' : '—'}</span>
            <code class="job" title="${esc(s.id)}">${esc(s.id.slice(0, 8))}…</code>
            <button class="icon-btn" data-act="copy-job" title="Copy server ID">${icon('copy')}</button>
            <button class="icon-btn" data-act="target-job" title="Use as launch target">${icon('link')}</button>
            <button class="btn sm primary" data-act="join-job" ${n ? '' : 'disabled'}>${icon('play')} Join${n ? ` (${n})` : ''}</button>
          </div>`).join('')}
        ${sv.loading ? '<div class="empty"><span class="spinner"></span></div>' : ''}
        ${!sv.loading && sv.cursor ? `<button class="btn ghost block" data-act="servers-more">Load more</button>` : ''}
        ${!sv.loading && !list.length && !sv.error ? '<div class="empty"><p class="muted">No servers found.</p></div>' : ''}
      </div>` : `
      <div class="empty big"><div class="empty-art">${icon('server')}</div><h2>Browse a game's servers</h2>
      <p class="muted">Enter a place ID or paste a game link, or pick a favorite. Then join a specific server, the emptiest one, or spread your accounts across servers.</p></div>`}`;
}

const gameIcon = (g, size = '') =>
  `<div class="game-icon ${size}" style="--h:${(g.placeId * 13) % 360}">${g.iconUrl ? `<img src="${esc(g.iconUrl)}" alt="">` : ''}<span>${esc((g.name || '?').slice(0, 1))}</span></div>`;

// ------------------------------------------------------------------ games view

function gameTile(g, mode = 'lib') {
  return `<div class="game-tile" data-place="${g.placeId || g.rootPlaceId}">
    ${gameIcon({ ...g, placeId: g.placeId || g.rootPlaceId }, 'xl')}
    ${mode === 'lib' ? `<button class="fav ${g.favorite ? 'on' : ''}" data-act="game-fav">${icon('star')}</button>` : ''}
    <div class="gt-name" title="${esc(g.name)}">${esc(g.name)}</div>
    <div class="gt-sub muted">${esc(g.creator || '')}${g.playing != null ? ` · ${short(g.playing)} playing` : ''}</div>
    ${g.playSecs ? `<div class="gt-sub muted">${fmtDur(g.playSecs * 1000)} played</div>` : ''}
    <div class="gt-actions">
      <button class="btn sm primary grow" data-act="game-target">${icon('play')} Use</button>
      <button class="icon-btn" data-act="servers-for" data-place="${g.placeId || g.rootPlaceId}" title="Servers">${icon('server')}</button>
      ${mode === 'lib' ? `<button class="icon-btn" data-act="game-remove" title="Remove">${icon('trash')}</button>` : `<button class="icon-btn" data-act="game-add" title="Add to favorites">${icon('star')}</button>`}
    </div>
  </div>`;
}

function viewGames() {
  const gs = S.snap.games;
  const favs = gs.filter((g) => g.favorite);
  const recent = gs.filter((g) => !g.favorite).sort((a, b) => (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0));
  const r = S.gameSearch;
  return `
    <form class="inline-form wide" data-form="game-search">
      <input name="q" placeholder="Search Roblox games or enter a place ID…" value="${esc(r.q)}">
      <button class="btn primary">${icon('search')} Search</button>
    </form>
    ${r.loading ? '<div class="empty"><span class="spinner"></span></div>' : ''}
    ${r.results.length ? `<h3 class="section-title">Results <button class="link" data-act="clear-search">Clear</button></h3><div class="game-grid">${r.results.map((g) => gameTile(g, 'search')).join('')}</div>` : ''}
    <h3 class="section-title">${icon('star')} Favorites</h3>
    ${favs.length ? `<div class="game-grid">${favs.map((g) => gameTile(g)).join('')}</div>` : '<p class="muted small pad">Star a game to pin it here and in the server browser.</p>'}
    <h3 class="section-title">${icon('clock')} Recent</h3>
    ${recent.length ? `<div class="game-grid">${recent.map((g) => gameTile(g)).join('')}</div>` : '<p class="muted small pad">Games you launch show up here.</p>'}`;
}

// ------------------------------------------------------------------ activity view

function viewActivity() {
  const tab = S.activityTab;
  const h = S.snap.history;
  const l = S.snap.logs;
  return `
    <div class="toolbar"><div class="seg text">
      <button class="${tab === 'history' ? 'on' : ''}" data-act="tab-history">Launch history</button>
      <button class="${tab === 'log' ? 'on' : ''}" data-act="tab-log">Event log</button>
    </div></div>
    ${tab === 'history'
      ? (h.length ? `<div class="table-wrap"><table class="table"><thead><tr><th>When</th><th>Account</th><th>Destination</th><th>Result</th><th></th></tr></thead><tbody>
        ${h.map((e) => `<tr data-id="${esc(e.accountId)}"><td class="muted">${new Date(e.at).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })}</td><td>${esc(e.account)}</td><td>${esc(e.targetLabel)}</td>
        <td>${e.ok ? `<span class="pill ok">${icon('check')}${e.message ? esc(e.message) : 'Launched'}</span>` : `<span class="pill bad" title="${esc(e.message)}">${icon('alert')}${esc(e.message).slice(0, 60)}</span>`}</td>
        <td class="c-act">${e.target ? `<button class="icon-btn" data-act="history-target" data-idx="${h.indexOf(e)}" title="Use this destination">${icon('link')}</button>` : ''}</td></tr>`).join('')}
        </tbody></table></div>` : '<div class="empty"><p class="muted">No launches yet.</p></div>')
      : `<div class="log">${l.length ? l.map((x) => `<div class="log-line ${x.level}"><span class="muted mono">${clock(x.at)}</span><span>${esc(x.message)}</span></div>`).join('') : '<p class="muted">Nothing logged yet.</p>'}</div>`}`;
}

// ------------------------------------------------------------------ settings view

function viewSettings() {
  const s = S.snap.settings;
  const mode = S.status?.mode;
  const sw = (key, title, desc) => `
    <div class="set-row"><div><b>${title}</b><p class="muted small">${desc}</p></div>
    <label class="switch"><input type="checkbox" data-setting="${key}" ${s[key] ? 'checked' : ''}><i></i></label></div>`;
  const num = (key, title, desc, min, max, unit) => `
    <div class="set-row"><div><b>${title}</b><p class="muted small">${desc}</p></div>
    <div class="num-input"><input type="number" min="${min}" max="${max}" value="${s[key]}" data-setting="${key}"><span>${unit}</span></div></div>`;
  return `
  <div class="settings">
    <section class="panel">
      <h3>${icon('shield')} Security</h3>
      <div class="set-row"><div><b>Vault protection</b><p class="muted small">${mode === 'password' ? 'Protected by your master password (Argon2id + XChaCha20-Poly1305).' : mode === 'os' ? 'Protected by your Windows account. Anyone signed in as you on this PC can open Lowdy.' : 'Not protected. Set a master password.'}</p></div>
        <button class="btn ghost sm" data-act="change-password">${icon('key')} ${mode === 'password' ? 'Change password' : 'Set master password'}</button></div>
      ${mode === 'password' ? `
      <div class="set-row"><div><b>Auto-lock</b><p class="muted small">Lock the vault after this long without activity. Auto-rejoin pauses while locked.</p></div>
        <select data-setting="autoLockMinutes">${[[0, 'Never'], [5, '5 minutes'], [15, '15 minutes'], [30, '30 minutes'], [60, '1 hour'], [240, '4 hours']].map(([v, l]) => `<option value="${v}" ${s.autoLockMinutes == v ? 'selected' : ''}>${l}</option>`).join('')}</select></div>
      <div class="set-row"><div><b>Remove master password</b><p class="muted small">Switch to Windows account protection.</p></div><button class="btn ghost sm" data-act="remove-password">Remove</button></div>` : ''}
      <div class="set-row"><div><b>Encrypted backup</b><p class="muted small">Export everything to a password-protected file you can restore on any PC.</p></div>
        <div class="row-gap"><button class="btn ghost sm" data-act="export-backup">${icon('download')} Export</button><button class="btn ghost sm" data-act="import-backup">${icon('upload')} Restore</button></div></div>
    </section>

    <section class="panel">
      <h3>${icon('play')} Launching</h3>
      ${sw('multiRoblox', 'Multi-Roblox', 'Run several Roblox clients at the same time. Close Roblox completely before turning this on.')}
      ${num('launchDelaySecs', 'Delay between launches', 'Time between each account when launching several at once.', 2, 120, 'sec')}
      ${sw('renameWindows', 'Name client windows', 'Title each Roblox window with its account name so you can tell them apart.')}
      ${sw('minimizeClients', 'Minimize clients after launch', 'Each Roblox window minimizes itself once it opens. Handy for accounts you leave running.')}
      <div class="set-row"><div><b>Frame rate limit</b><p class="muted small">Sets Roblox's own maximum frame rate before each launch. A low limit makes many clients much lighter on your PC. It also applies when you play normally. Turning it off puts your old limit back.</p></div>
        <select data-setting="fpsLimit">${[...new Set([0, 15, 30, 60, 120, 144, 240, s.fpsLimit || 0])].sort((x, y) => x - y).map((v) => `<option value="${v}" ${(s.fpsLimit || 0) === v ? 'selected' : ''}>${v ? `${v} FPS` : 'Off'}</option>`).join('')}</select></div>
      ${sw('teleportFix', 'Teleport fix (experimental)', 'Try this if clients show error 773 or swap accounts when a game moves them to another place. It stops clients from sharing one cookie file. Needs Multi-Roblox.')}
      ${sw('lowPriority', 'Low CPU priority', 'Run Roblox clients at below-normal priority so your PC stays responsive.')}
    </section>

    <section class="panel">
      <h3>${icon('rotate')} Auto-rejoin</h3>
      ${sw('autoRejoin', 'Enable auto-rejoin', 'Relaunch clients that close or crash for accounts with auto-rejoin turned on.')}
      ${sw('rejoinOnDisconnect', 'Rejoin when disconnected', "Restart a client if its account hasn't been in a game for a while (kicked, error 277, frozen).")}
      ${num('rejoinAfterMinutes', 'Disconnected for', 'How long an account can be out of a game before its client is restarted.', 1, 60, 'min')}
      ${num('presenceIntervalSecs', 'Status check interval', 'How often Lowdy checks online status with Roblox.', 20, 600, 'sec')}
    </section>

    <section class="panel">
      <h3>${icon('eye')} Appearance &amp; app</h3>
      <div class="set-row"><div><b>Theme</b></div>
        <div class="theme-row">${[['raspberry', 'Raspberry'], ['graphite', 'Graphite'], ['blue', 'Blue'], ['emerald', 'Emerald'], ['mono', 'Mono']].map(([k, l]) => `<button class="theme-dot ${(s.theme || 'raspberry') === k ? 'on' : ''}" data-theme="${k}" title="${l}"><span data-th="${k}"></span>${l}</button>`).join('')}</div></div>
      <div class="set-row"><div><b>Accent color</b><p class="muted small">Overrides the theme's accent.</p></div>
        <div class="swatches">${COLORS.map((c) => `<button class="swatch ${s.accent === c ? 'on' : ''}" style="background:${c}" data-accent="${c}"></button>`).join('')}</div></div>
      <div class="set-row"><div><b>Density</b></div>
        <div class="seg text"><button class="${s.density !== 'compact' ? 'on' : ''}" data-act="density-comfortable">Comfortable</button><button class="${s.density === 'compact' ? 'on' : ''}" data-act="density-compact">Compact</button></div></div>
      ${sw('startWithWindows', 'Start with Windows', 'Lowdy opens in the tray when you sign in to Windows. With a master password, it opens its window so you can unlock it.')}
      ${sw('minimizeToTray', 'Keep running in the tray', 'Closing the window hides Lowdy to the system tray so auto-rejoin keeps working.')}
    </section>

    <section class="panel">
      <h3>${icon('alert')} Notifications</h3>
      ${sw('notifications', 'Desktop notifications', 'Get notified when a client closes, rejoins, or an account hits a lock, and on big Robux changes.')}
      ${sw('discordEnabled', 'Discord webhook', 'Also send those alerts to a Discord channel via a webhook URL.')}
      <div class="set-row"><div class="grow"><b>Webhook URL</b><p class="muted small">Channel → Edit → Integrations → Webhooks → Copy URL.</p>
        <input class="webhook-input" data-setting-text="discordWebhook" value="${esc(s.discordWebhook || '')}" placeholder="https://discord.com/api/webhooks/…"></div></div>
      <div class="set-row"><div><b>Test</b><p class="muted small">Send a test to your enabled channels.</p></div><button class="btn ghost sm" data-act="test-notif">Send test</button></div>
    </section>

    <section class="panel">
      <h3>${icon('upload')} Import</h3>
      <div class="set-row"><div><b>Bitwarden</b><p class="muted small">Find the Roblox logins in your Bitwarden vault and sign in to the ones you pick.</p></div><button class="btn ghost sm" data-act="import-bitwarden">Import logins</button></div>
      <div class="set-row"><div><b>Roblox Account Manager</b><p class="muted small">Import AccountData.json from ic3w0lf's RAM, including aliases, descriptions and groups.</p></div><button class="btn ghost sm" data-act="import-ram">Import file</button></div>
      <div class="set-row"><div><b>Cookies</b><p class="muted small">Paste text containing .ROBLOSECURITY cookies, one or many.</p></div><button class="btn ghost sm" data-act="import-cookies">Paste cookies</button></div>
    </section>

    <section class="panel about">
      <div class="brand big">${icon('logo')}<span>Lowdy</span></div>
      <p class="muted small">Version ${esc(S.snap.version)}. Not affiliated with or endorsed by Roblox Corporation.
      Your .ROBLOSECURITY cookies are full logins: Lowdy keeps them encrypted on this PC and only sends them to roblox.com. Never share them or paste them into tools you don't trust.</p>
      ${sw('autoUpdate', 'Install updates automatically', "Lowdy checks for new versions on start and every few hours. When this is on, updates install by themselves while no Roblox clients are running. When it's off, you get a banner and choose when.")}
      <div class="set-row"><div><b>Updates</b><p class="muted small">${S.update ? `Lowdy ${esc(S.update.version)} is available.` : 'Check GitHub for a newer version now.'}</p></div>
        <button class="btn ghost sm" data-act="${S.update ? 'install-update' : 'check-update'}">${icon('download')} ${S.update ? 'Restart & update' : 'Check for updates'}</button></div>
      <p class="muted small">Shortcuts: <kbd>Ctrl</kbd>+<kbd>K</kbd> command palette · <kbd>Ctrl</kbd>+<kbd>1</kbd>–<kbd>6</kbd> switch pages · <kbd>Ctrl</kbd>+<kbd>Enter</kbd> launch · <kbd>Ctrl</kbd>+<kbd>A</kbd> select all · <kbd>Ctrl</kbd>+<kbd>F</kbd> search · <kbd>Esc</kbd> clear selection</p>
    </section>
  </div>`;
}

// ------------------------------------------------------------------ drawer

function renderDrawer() {
  const d = $('#drawer');
  const a = S.drawer && acct(S.drawer);
  document.body.classList.toggle('drawer-open', !!a);
  if (!a) { d.innerHTML = ''; return; }
  if (d.dataset.id === a.id && (S.pressing || editing(d))) { d.dataset.dirty = '1'; return; }
  const scroll = d.dataset.id === a.id ? d.scrollTop : 0;
  d.dataset.dirty = '';
  d.dataset.id = a.id;
  const st = statusOf(a);
  const s = sessionOf(a.id);
  const p = presenceOf(a.id);
  redraw(d, `
    <div class="drawer-head">
      <button class="icon-btn" data-act="close-drawer" aria-label="Close">${icon('x')}</button>
    </div>
    <div class="profile">
      ${avatar(a, 'xl')}
      <h2>${esc(a.displayName || a.username)}${a.premium ? `<span class="prem">${icon('crown')}</span>` : ''}</h2>
      <div class="handle">@${esc(a.username)} · <button class="link" data-act="copy-uid">${a.userId}</button></div>
      <div class="status st-${st.key}">${st.key === 'expired' ? icon('alert') : '<i></i>'}<span>${esc(st.label)}</span></div>
    </div>
    <div class="kv">
      <div><span>Robux</span><b>${fmtNum(a.robux)}</b></div>
      <div><span>Premium</span><b>${a.premium == null ? '—' : a.premium ? 'Yes' : 'No'}</b></div>
      <div><span>Last played</span><b>${ago(a.lastLaunched)}</b></div>
      <div><span>Play time</span><b>${a.playSecs ? fmtDur(a.playSecs * 1000) : '—'}</b></div>
      <div><span>Signed in for</span><b>${cookieAge(a) == null ? '—' : cookieAge(a) + 'd'}</b></div>
      ${s?.status === 'running' ? `<div><span>Client</span><b>PID ${s.pid ?? '?'} · <span data-since="${s.startedAt}">${fmtDur(Date.now() - s.startedAt)}</span></b></div>` : ''}
      ${p?.userPresenceType === 2 && p.lastLocation ? `<div><span>Playing</span><b>${esc(p.lastLocation)}</b></div>` : ''}
    </div>
    ${(() => {
      const h = a.robuxHistory || [];
      const delta = h.length >= 2 ? h[h.length - 1][1] - h[0][1] : 0;
      return `<div class="trend">
        <div class="trend-head"><span class="muted small">Robux trend</span>${delta ? `<span class="delta ${delta > 0 ? 'up' : 'down'}">${delta > 0 ? '+' : ''}${fmtNum(delta)}</span>` : ''}</div>
        ${sparkline(h)}
      </div>`;
    })()}
    ${a.needsAttention ? `<div class="attention-row">${icon('alert')}<span class="grow">Flagged: hit a human-check / lock. Open the browser to clear it.</span><button class="link" data-act="clear-attention">Clear flag</button></div>` : ''}
    <div class="drawer-actions">
      ${a.sessionOk === false
        ? `<button class="btn warn block" data-act="relogin">${icon('key')} ${a.passkeyId ? 'Log in with Windows passkey' : a.hasLogin ? 'Re-login with saved password' : 'Log in again'}</button>
           ${a.passkeyId
             ? `<button class="btn ghost block" data-act="${a.hasLogin ? 'relogin-password' : 'add-browser'}">${a.hasLogin ? 'Use saved password' : 'Log in another way'}</button>`
             : `<button class="btn ghost block" data-act="relogin-passkey">${icon('shield')} Use a Windows passkey</button>`}`
        : `<button class="btn primary block" data-act="play" ${S.target ? '' : 'disabled'}>${icon('play')} ${S.target ? `Play ${esc(S.target.label)}` : 'Pick a game to play'}</button>`}
      <div class="btn-row">
        <button class="btn ghost sm" data-act="browser" title="Open roblox.com logged in as this account">${icon('globe')} Browser</button>
        <button class="btn ghost sm" data-act="profile" title="Open profile page">${icon('external')} Profile</button>
        <button class="btn ghost sm" data-act="refresh-one">${icon('refresh')} Refresh</button>
      </div>
      ${p?.userPresenceType === 2 && p.gameId && p.placeId ? `<div class="btn-row">
        <button class="btn ghost sm" data-act="target-here" title="Set this account's server as the destination">${icon('link')} Use this server</button>
        <button class="btn ghost sm" data-act="bring-here" title="Launch the selected accounts into this account's server">${icon('users')} Bring selected here</button>
      </div>` : ''}
      ${a.sessionOk === false || a.passkeyId ? '' : `<button class="btn ghost sm" data-act="save-passkey" title="Add a passkey for this account to the Windows passkey manager (Windows Hello)">${icon('shield')} Save Windows passkey</button>`}
    </div>
    <div class="fields">
      <label>Alias<input data-field="alias" value="${esc(a.alias)}" placeholder="Nickname shown instead of display name"></label>
      <label>Folder<select data-field="folder"><option value="">Unsorted</option>${S.snap.folders.map((f) => `<option value="${f.id}" ${a.folder === f.id ? 'selected' : ''}>${esc(f.name)}</option>`).join('')}</select></label>
      <label>Tags<div class="tag-editor">${a.tags.map((t) => `<span class="tag">#${esc(t)}<button data-act="rm-tag" data-tag="${esc(t)}">${icon('x')}</button></span>`).join('')}<input data-field="new-tag" placeholder="Add tag, press Enter"></div></label>
      <label>Color<div class="swatches">${['', ...COLORS].map((c) => `<button class="swatch ${(a.color || '') === c ? 'on' : ''} ${c ? '' : 'none'}" style="${c ? `background:${c}` : ''}" data-act="acct-color" data-color="${c}"></button>`).join('')}</div></label>
      <label>Notes<textarea data-field="notes" rows="4" placeholder="Anything you want to remember">${esc(a.notes)}</textarea></label>
      <div class="set-row tight"><div><b>Auto-rejoin</b><p class="muted small">Relaunch if this client closes or disconnects.</p></div><label class="switch"><input type="checkbox" data-act="toggle-rejoin" ${a.autoRejoin ? 'checked' : ''}><i></i></label></div>
    </div>
    ${a.hasLogin ? `<div class="saved-login">${icon('key')}<span class="grow">Password saved in vault</span><button class="link" data-act="forget-login">Forget</button></div>` : ''}
    ${a.passkeyId ? `<div class="saved-login">${icon('shield')}<span class="grow">Passkey saved in Windows</span>${a.sessionOk === false ? '' : '<button class="link" data-act="save-passkey">Save again</button>'}</div>` : ''}
    <div class="totp-block" id="totp-block">
      ${a.hasTotp
        ? `<div class="totp-head"><span class="muted small">Authenticator code</span><button class="link" data-act="clear-totp">Remove</button></div>
           <div class="totp-code" data-totp="${a.id}"><code data-act="copy-code" title="Copy code">••• •••</code><div class="totp-ring"><span></span></div></div>
           <p class="muted small">Your code to type when Roblox asks. Lowdy never submits it for you.</p>`
        : `<button class="btn ghost sm block" data-act="add-totp">${icon('key')} Add 2FA key (for codes)</button>`}
    </div>
    <div class="drawer-links">
      <button class="btn ghost sm" data-act="payouts" title="Open Roblox's official group-payout page to move your own Robux">${icon('robux')} Group payouts</button>
      <button class="btn ghost sm" data-act="clear-browser" title="Wipe this account's saved browser session (cookies, trusted-device, on-device passkey state)">${icon('refresh')} Reset browser session</button>
    </div>
    <div class="danger-zone">
      <button class="btn ghost sm" data-act="rotate" title="Signs this account out on every other device and browser, and keeps Lowdy signed in">${icon('shield')} Sign out other sessions</button>
      <button class="btn ghost sm danger-text" data-act="remove-one">${icon('trash')} Remove</button>
    </div>`);
  d.scrollTop = scroll;
}

// ------------------------------------------------------------------ bulk bar

function renderBulk() {
  if (!S.snap) return;
  const n = S.selected.size;
  const el = $('#bulk');
  el.classList.toggle('show', n > 0 && ['accounts', 'servers'].includes(S.view));
  if (!n) return;
  el.innerHTML = `
    <span class="bulk-count">${n} selected</span>
    <button class="btn sm primary" data-act="bulk-launch" ${S.target ? '' : 'disabled'}>${icon('play')} Launch</button>
    <button class="btn sm ghost" data-act="bulk-preset">${icon('star')} Save preset</button>
    <button class="btn sm ghost" data-act="bulk-move">${icon('folder')} Move</button>
    <button class="btn sm ghost" data-act="bulk-tag">${icon('tag')} Tag</button>
    <button class="btn sm ghost" data-act="bulk-rejoin">${icon('rotate')} Auto-rejoin</button>
    <button class="btn sm ghost" data-act="bulk-refresh">${icon('refresh')} Check</button>
    <button class="btn sm ghost" data-act="bulk-close">${icon('power')} Close</button>
    <button class="btn sm ghost danger-text" data-act="bulk-remove">${icon('trash')}</button>
    <button class="icon-btn" data-act="clear-selection" title="Clear selection">${icon('x')}</button>`;
}

// ================================================================== actions

const targetKey = () => $('#target-input').value.trim() + '\n' + $('#job-input').value.trim();
let resolving = null; // { key, promise } for the text being looked up now

/** Look up what's in the destination bar. Asking twice for the same text waits for the first. */
function resolveTarget(quiet = false) {
  const key = targetKey();
  if (resolving?.key === key) return resolving.promise;
  const [input, job] = key.split('\n');
  S.targetKey = key;
  if (!input) {
    resolving = null;
    S.resolving = false;
    S.target = null;
    renderTargetChip();
    return Promise.resolve();
  }
  const mine = { key };
  resolving = mine;
  S.resolving = true;
  S.target = null; // never launch into the previous game by mistake
  renderTargetChip();
  mine.promise = (async () => {
    let target = null;
    try {
      target = await api('resolve_target', { input, jobId: job || null });
    } catch (e) {
      if (!quiet && resolving === mine) toast(errText(e), 'error');
    }
    if (resolving !== mine) return; // something newer was typed
    resolving = null;
    S.resolving = false;
    S.target = target;
    renderTargetChip();
    renderContent();
    renderDrawer();
    renderBulk();
  })();
  return mine.promise;
}

/** Launch from the bar, after the text in it has been looked up. */
async function launchFromBar() {
  if (!S.selected.size) return toast('Select the accounts to launch first.', 'error');
  if (resolving || targetKey() !== (S.targetKey ?? '\n')) {
    await resolveTarget();
    if (!S.target) return;
  }
  launch([...S.selected]);
}

/** Use a destination that's already known, without looking anything up. */
function setTarget(target, label, game) {
  $('#target-input').value = '';
  $('#job-input').value = '';
  S.targetKey = targetKey();
  resolving = null;
  S.resolving = false;
  S.target = { target, label, game };
  renderAll();
}

function setTargetInput(text, job = '') {
  $('#target-input').value = text;
  $('#job-input').value = job;
  return resolveTarget();
}

/** The server an account is playing in right now. */
function serverOf(id) {
  const p = presenceOf(id);
  const name = nameOf(acct(id));
  return { target: { kind: 'place', placeId: p.placeId, jobId: p.gameId }, label: `${p.lastLocation || 'Place ' + p.placeId} · with ${name}`, game: S.snap.games.find((g) => g.placeId === p.placeId) };
}

async function joinUser() {
  const ids = [...S.selected].filter((id) => acct(id)?.sessionOk !== false);
  if (!ids.length) return toast('Select the account(s) you want to join with first.', 'error');
  const v = await modal({
    title: 'Join a user',
    body: `<p class="muted small">Launch the selected account${ids.length > 1 ? 's' : ''} into whatever server this user is in. Your selected game stays set.</p>
      <label>Username<input name="u" placeholder="Roblox username (no @ needed)" autofocus required></label>`,
    confirm: `Find & join (${ids.length})`,
  });
  if (!v) return;
  const r = await run(() => api('resolve_user', { username: v.u }));
  if (r) launch(ids, r.target, r.label);
}

async function launch(ids, target = S.target?.target, label = S.target?.label) {
  ids = ids.filter((id) => acct(id)?.sessionOk !== false);
  if (!target) return toast('Pick a game first: paste a link or place ID in the bar at the top.', 'error');
  if (!ids.length) return toast('No launchable accounts selected. Expired accounts need to log in again.', 'error');
  const n = await run(() => api('launch', { ids, target, targetLabel: label }));
  toast(n === 1 ? `Launching ${nameOf(acct(ids[0]))}…` : `Launching ${n} accounts one after another…`, 'success');
}

async function addBrowser() {
  toast('A Roblox login window is opening. Log in there and Lowdy will save the account.', 'info', 6000);
  const a = await run(() => api('add_account_browser'));
  if (a) { toast(`Added ${a.username}`, 'success'); S.drawer = a.id; await refetch(); }
}

async function addPasskey() {
  toast('Pick a Roblox passkey in the Windows prompt.', 'info', 6000);
  const a = await run(() => api('login_passkey', { id: null }), (a) => `Signed in as ${a.username}`);
  if (a) { S.drawer = a.id; await refetch(); }
}

async function savePasskey() {
  const a = acct(S.drawer);
  if (!a || S.savingPasskey) return;
  if (a.passkeyId && !(await confirmBox('Save another passkey?', 'Do this if the saved passkey stopped working or you deleted it. The new one replaces it in Windows. The old one may stay listed in your Roblox settings, where you can remove it.', 'Save passkey', false))) return;
  S.savingPasskey = true;
  toast('Confirm with Windows Hello. If a Roblox window opens, choose Add Passkey under Login Methods.', 'info', 9000);
  try {
    await run(() => api('save_passkey', { id: a.id }), `Windows passkey saved for ${nameOf(a)}`);
  } finally {
    S.savingPasskey = false;
  }
}

async function addLogin() {
  const v = await modal({
    title: 'Sign in with username & password',
    body: `<p class="muted small">Credentials are sent only to Roblox. If Roblox asks for a 2-step code, a security key / passkey, the phone-QR, or the human check, a Roblox window opens so you can finish it yourself — Lowdy won't do that part for you.</p>
      <label>Username<input name="username" autocomplete="off" autofocus required></label>
      <label>Password<input type="password" name="password" autocomplete="off" required></label>
      <label class="check-row"><input type="checkbox" name="remember"> Save password in the encrypted vault (lets Lowdy re-login when the cookie expires)</label>`,
    confirm: 'Sign in',
  });
  if (!v) return;
  toast(`Signing in as ${v.username}…`, 'info', 5000);
  const a = await run(() => api('add_account_login', { username: v.username, password: v.password, remember: !!v.remember }), (a) => `Signed in as ${a.username}`);
  if (a) S.drawer = a.id;
}

async function addCookie() {
  const v = await modal({
    title: 'Add account with a cookie',
    body: `<p class="muted small">Paste the account's <code>.ROBLOSECURITY</code> cookie. Only paste cookies from accounts you own.</p>
           <textarea name="cookie" rows="5" class="mono" placeholder="_|WARNING:-DO-NOT-SHARE-THIS.--Sharing-this-will-allow-someone-to-log-in-as-you…" required autofocus></textarea>`,
    confirm: 'Add account',
  });
  if (!v) return;
  const a = await run(() => api('add_account_cookie', { cookie: v.cookie }), (a) => `Added ${a.username}`);
  if (a) S.drawer = a.id;
}

async function importCookies() {
  const v = await modal({
    title: 'Import cookies',
    wide: true,
    body: `<p class="muted small">Paste any text with one or more <code>.ROBLOSECURITY</code> cookies. Lowdy finds and checks each one.</p><textarea name="text" rows="10" class="mono" required autofocus></textarea>`,
    confirm: 'Import',
  });
  if (!v) return;
  const r = await run(() => api('import_cookies', { text: v.text }));
  reportImport(r);
}

/** Import Roblox logins from Bitwarden: set it up if needed, unlock, choose, sign in. */
async function importBitwarden() {
  if (S.importing) return;
  S.importing = true;
  try {
    const logins = await openBitwarden();
    if (!logins) return;
    if (!logins.length) return toast("No Roblox logins found in Bitwarden. Lowdy looks for logins whose website is roblox.com.", 'error', 8000);
    const v = await pickLogins(logins);
    if (v) await signInLogins(logins.filter((l) => v['login-' + l.id]), v.remember);
  } finally {
    S.importing = false;
    api('bitwarden_done').catch(() => {});
  }
}

/** Get to an unlocked vault. Returns the Roblox logins in it, or null if cancelled. */
async function openBitwarden() {
  for (;;) {
    toast('Checking Bitwarden…', 'info', 1500);
    const st = await run(() => api('bitwarden_status'));
    if (!S.snap) return null; // Lowdy was locked meanwhile
    try {
      if (st.status === 'missing') {
        const v = await modal({
          title: 'Set up Bitwarden',
          body: `<p class="muted small">Lowdy reads your vault through Bitwarden's official command-line tool, which isn't on this PC yet. Lowdy can install it with Windows' own installer (winget). A terminal window opens while it installs.</p>
            <p class="muted small">Prefer to do it yourself? Run <code>winget install Bitwarden.CLI</code>, then come back here.</p>`,
          confirm: 'Install',
        });
        if (!v) return null;
        await api('bitwarden_install');
        if ((await api('bitwarden_status')).status === 'missing') toast("Bitwarden's tool still isn't installed.", 'error', 6000);
      } else if (st.status === 'unauthenticated') {
        const v = await modal({
          title: 'Sign in to Bitwarden',
          body: `<p class="muted small">A terminal window opens where Bitwarden asks for your email, master password and any code. You type them into Bitwarden's own tool. You only do this once on this PC.</p>
            <label>Where is your vault?<select name="region">
              <option value="https://bitwarden.com">bitwarden.com</option>
              <option value="https://vault.bitwarden.eu">bitwarden.eu</option>
              <option value="">My own server</option></select></label>
            <label hidden>Server address<input name="server" placeholder="https://vault.example.com"></label>`,
          confirm: 'Open sign-in window',
          onOpen: (form) => {
            const own = form.server.closest('label');
            const known = [...form.region.options].map((o) => o.value);
            if (st.server) {
              form.region.value = known.includes(st.server) ? st.server : '';
              if (!form.region.value) form.server.value = st.server;
            }
            const sync = () => { own.hidden = !!form.region.value; form.server.required = !own.hidden; };
            form.region.onchange = sync;
            sync();
          },
        });
        if (!v) return null;
        await api('bitwarden_login', { server: v.region || v.server });
      } else {
        const v = await modal({
          title: 'Unlock Bitwarden',
          body: `<p class="muted small">${st.email ? `Signed in as ${esc(st.email)}. ` : ''}Lowdy passes your master password to Bitwarden's tool and doesn't save it. It only asks for Roblox logins, then locks the vault again.</p>
            <label>Bitwarden master password<input type="password" name="pw" autocomplete="off" required autofocus></label>`,
          confirm: 'Unlock',
        });
        if (!v) return null;
        toast('Reading your Roblox logins…', 'info', 5000);
        return await api('bitwarden_read', { password: v.pw });
      }
    } catch (e) {
      if (!S.snap) return null;
      toast(errText(e), 'error', 6000); // and ask again
    }
  }
}

function pickLogins(logins) {
  const row = (l) => {
    const a = acct(l.accountId);
    const works = a && a.sessionOk !== false;
    return `<label class="import-row"><input type="checkbox" name="login-${esc(l.id)}" ${works ? '' : 'checked'}>
      <span class="grow"><b>${esc(l.username)}</b><span class="muted small">${esc(l.name)}</span></span>
      ${a ? `<span class="pill ${works ? 'ok' : 'warn'}">${works ? 'Already in Lowdy' : 'Signed out'}</span>` : ''}</label>`;
  };
  return modal({
    title: `${logins.length} Roblox login${logins.length === 1 ? '' : 's'} in Bitwarden`,
    wide: true,
    body: `<p class="muted small">Lowdy signs in to the ones you pick, one at a time with a short pause between them. If Roblox wants a 2-step code or a human check, a Roblox window opens for you to finish it.</p>
      <div class="import-list">${logins.map(row).join('')}</div>
      <label class="check-row"><input type="checkbox" name="remember"> Also save passwords and 2-step keys in Lowdy's encrypted vault (lets Lowdy sign in again when a session expires)</label>`,
    confirm: 'Sign in to selected',
    onOpen: (form) => {
      const btn = $('button[type=submit]', form);
      const count = () => {
        const n = $$('.import-list input:checked', form).length;
        btn.disabled = !n;
        btn.textContent = n ? `Sign in to ${n}` : 'Pick at least one';
      };
      form.addEventListener('change', count);
      count();
    },
  });
}

async function signInLogins(logins, remember) {
  let stopped = false;
  let form = null;
  const closed = modal({
    title: 'Signing in',
    wide: true,
    confirm: null,
    cancel: 'Stop',
    body: `<p class="muted small" data-note>If a Roblox window opens, finish the check there. Close that window to skip the account.</p>
      <div class="import-list">${logins.map((l) => `<div class="import-row"><span class="grow"><b>${esc(l.username)}</b><span class="muted small"></span></span><span class="pill">Waiting</span></div>`).join('')}</div>`,
    onOpen: (f) => (form = f),
  }).then(() => {
    stopped = true;
    api('bitwarden_done').catch(() => {}); // a sign-in still waiting its turn is called off
  });
  const show = (i, kind, label, detail = '') => {
    const r = $$('.import-row', form)[i];
    if (!r) return;
    $('.pill', r).className = `pill ${kind}`;
    $('.pill', r).textContent = label;
    $('.muted', r).textContent = detail;
    r.scrollIntoView({ block: 'nearest' });
  };
  let done = 0;
  let failed = 0;
  let note = '';
  for (let i = 0; i < logins.length && !stopped; i++) {
    show(i, 'info', 'Signing in…');
    S.lastActivity = Date.now(); // don't auto-lock half way
    let r;
    try {
      r = await api('bitwarden_sign_in', { id: logins[i].id, remember: !!remember });
    } catch (e) {
      r = { result: 'failed', message: errText(e) };
    }
    if (!S.snap) return; // Lowdy was locked
    if (r.result === 'added' || r.result === 'updated') {
      done++;
      show(i, 'ok', r.result === 'added' ? 'Added' : 'Signed in', r.username === logins[i].username ? '' : r.username);
    } else if (!stopped) {
      failed++;
      show(i, 'bad', 'Not signed in', r.message);
    }
    if (r.result === 'limited') {
      note = 'Roblox is limiting sign-ins, so Lowdy stopped. Wait a while, then import the rest.';
      break;
    }
  }
  const summary = `${done} account${done === 1 ? '' : 's'} signed in${failed ? `, ${failed} not` : ''}.`;
  if (stopped) return toast(`Import stopped. ${summary}`, 'info', 6000);
  $$('.import-row .pill', form).filter((p) => p.textContent === 'Waiting').forEach((p) => (p.textContent = 'Not tried'));
  $('h3', form).textContent = 'Import finished';
  $('[data-note]', form).textContent = note ? `${summary} ${note}` : summary;
  $('[data-m=cancel]', form).textContent = 'Done';
  await closed;
}

function reportImport(r) {
  if (!r) return;
  toast(`Imported: ${r.added} new, ${r.updated} updated${r.failed.length ? `, ${r.failed.length} failed` : ''}.`, r.failed.length ? 'error' : 'success', 7000);
  if (r.failed.length) console.warn(r.failed);
}

async function folderDialog(f) {
  const v = await modal({
    title: f ? 'Edit folder' : 'New folder',
    body: `<label>Name<input name="name" value="${esc(f?.name || '')}" required autofocus maxlength="40"></label>
      <label>Color<div class="swatches">${COLORS.map((c, i) => `<label class="swatch-radio"><input type="radio" name="color" value="${c}" ${(f ? f.color === c : i === 0) ? 'checked' : ''}><span class="swatch" style="background:${c}"></span></label>`).join('')}</div></label>
      ${f ? '<label class="check-row"><input type="checkbox" name="delete"> Delete this folder (accounts move to Unsorted)</label>' : ''}`,
    confirm: f ? 'Save' : 'Create',
  });
  if (!v) return;
  if (f && v.delete) {
    await run(() => api('delete_folder', { id: f.id }), 'Folder deleted');
    if (S.folder === f.id) S.folder = 'all';
  } else if (f) await run(() => api('update_folder', { id: f.id, name: v.name, color: v.color }));
  else await run(() => api('create_folder', { name: v.name, color: v.color }), `Created ${v.name}`);
}

const patch = (ids, p) => run(() => api('update_accounts', { ids: [...ids], patch: p }));

async function passwordDialog(remove = false) {
  const mode = S.status?.mode;
  const v = await modal({
    title: remove ? 'Remove master password' : mode === 'password' ? 'Change master password' : 'Set master password',
    body: `${mode === 'password' ? '<label>Current password<input type="password" name="current" required autofocus></label>' : ''}
      ${remove ? '<p class="muted small">The vault will be protected by your Windows account instead.</p>' : `
      <label>New password<input type="password" name="pw" minlength="6" required ${mode === 'password' ? '' : 'autofocus'}></label>
      <label>Confirm new password<input type="password" name="pw2" required></label>`}`,
    confirm: remove ? 'Remove password' : 'Save',
    danger: remove,
  });
  if (!v) return;
  if (!remove && v.pw !== v.pw2) return toast("The new passwords don't match.", 'error');
  S.status = await run(() => api('vault_change_password', { current: v.current || null, newPassword: remove ? null : v.pw }), 'Vault protection updated');
  renderContent();
}

async function backupDialog(restore) {
  const v = await modal({
    title: restore ? 'Restore backup' : 'Export encrypted backup',
    body: `<p class="muted small">${restore ? 'Accounts in the backup are merged with the ones you have. An account that still works here keeps its current login.' : 'Choose a password for the backup file. You need it to restore.'}</p>
      <label>Backup password<input type="password" name="pw" minlength="6" required autofocus></label>`,
    confirm: restore ? 'Choose file…' : 'Save as…',
  });
  if (!v) return;
  if (restore) reportImport(await run(() => api('import_backup', { password: v.pw })));
  else {
    const path = await run(() => api('export_backup', { password: v.pw }));
    if (path) toast(`Backup saved to ${path}`, 'success', 6000);
  }
}

async function loadServers(placeOrInput, more = false) {
  const sv = S.servers;
  if (more && sv.loading) return;
  const job = (sv.job = (sv.job || 0) + 1);
  if (!more) {
    let placeId = Number(placeOrInput);
    if (!placeId) {
      try {
        const r = await api('resolve_target', { input: String(placeOrInput), jobId: null });
        if (sv.job !== job) return;
        placeId = r.target.placeId;
        if (!placeId) return toast('That link isn\'t a game.', 'error');
      } catch (e) { return toast(errText(e), 'error'); }
    }
    sv.placeId = placeId;
    sv.list = [];
    sv.cursor = null;
    sv.error = null;
    sv.game = S.snap.games.find((g) => g.placeId === placeId) || { placeId, name: `Place ${placeId}` };
    api('add_game', { placeId, favorite: false }).then((g) => { if (sv.placeId !== placeId) return; sv.game = g; if (S.view === 'servers') renderContent(); }).catch(() => {});
  }
  sv.loading = true;
  if (S.view !== 'servers') S.view = 'servers';
  renderAll(true);
  try {
    const page = await api('list_servers', { placeId: sv.placeId, cursor: more ? sv.cursor : null, descending: sv.desc });
    if (sv.job !== job) return;
    // Pages can overlap while players move between servers.
    const seen = new Set(more ? sv.list.map((s) => s.id) : []);
    sv.list = more ? [...sv.list, ...page.data.filter((s) => !seen.has(s.id))] : page.data;
    sv.error = null;
    sv.cursor = page.nextPageCursor;
  } catch (e) {
    if (sv.job !== job) return;
    sv.error = errText(e);
  }
  sv.loading = false;
  if (S.view === 'servers') renderContent(true);
}

const serverTarget = (job) => ({ kind: 'place', placeId: S.servers.placeId, jobId: job });
const serverLabel = (job) => `${S.servers.game?.name || 'Place ' + S.servers.placeId} · server ${job.slice(0, 8)}`;

// ------------------------------------------------------------------ command palette

function palette() {
  const root = $('#palette');
  const cmds = [
    ...Object.entries(TITLES).map(([v, l]) => ({ label: `Go to ${l}`, icon: 'chevron', run: () => go(v) })),
    { label: 'Add account (log in)', icon: 'plus', run: addBrowser },
    { label: 'Add account with Windows passkey', icon: 'shield', run: addPasskey },
    { label: 'Import logins from Bitwarden', icon: 'lock', run: importBitwarden },
    { label: 'Add account with cookie', icon: 'key', run: addCookie },
    { label: 'Launch selected accounts', icon: 'play', run: () => launch([...S.selected]) },
    { label: 'Select all visible accounts', icon: 'check', run: () => { visibleAccounts().forEach((a) => S.selected.add(a.id)); renderAll(); } },
    { label: 'Arrange Roblox windows', icon: 'tile', run: () => run(() => api('tile_windows'), (n) => `Arranged ${n} windows`) },
    { label: 'Minimize Roblox windows', icon: 'chevron', run: () => actions['minimize-all']() },
    ...S.snap.presets.map((p) => ({ label: `Launch ${p.name}`, hint: 'Preset', icon: 'play', run: () => run(() => api('run_preset', { id: p.id }), (n) => `Launching ${n} account(s)…`) })),
    { label: 'Close all Roblox clients', icon: 'power', run: () => actions['close-all']() },
    { label: 'Refresh all accounts', icon: 'refresh', run: () => run(() => api('refresh_accounts', { ids: null }), 'Accounts refreshed') },
    { label: 'Lock vault', icon: 'lock', run: lockNow },
    ...S.snap.games.map((g) => ({ label: g.name, hint: 'Set as game', icon: 'gamepad', run: () => setTargetInput(String(g.placeId)) })),
    ...S.snap.accounts.map((a) => ({ label: nameOf(a), hint: '@' + a.username, icon: 'user', run: () => { S.view = 'accounts'; S.drawer = a.id; renderAll(); } })),
  ];
  root.innerHTML = `<div class="modal-backdrop"></div><div class="palette"><div class="pal-input">${icon('search')}<input placeholder="Type a command, account or game…"></div><div class="pal-list"></div></div>`;
  root.classList.add('open');
  const input = $('input', root), listEl = $('.pal-list', root);
  let sel = 0, items = cmds;
  const close = () => { root.classList.remove('open'); root.innerHTML = ''; };
  const draw = () => {
    listEl.innerHTML = items.slice(0, 40).map((c, i) => `<button class="pal-item ${i === sel ? 'on' : ''}" data-i="${i}">${icon(c.icon)}<span class="grow">${esc(c.label)}</span>${c.hint ? `<span class="muted small">${esc(c.hint)}</span>` : ''}</button>`).join('') || '<p class="muted pad">No matches</p>';
    $('.pal-item.on', listEl)?.scrollIntoView({ block: 'nearest' });
  };
  const pick = (i) => { const c = items[i]; close(); c?.run(); };
  input.oninput = () => {
    const q = input.value.toLowerCase().trim();
    items = q ? cmds.filter((c) => (c.label + ' ' + (c.hint || '')).toLowerCase().includes(q)) : cmds;
    sel = 0; draw();
  };
  input.onkeydown = (e) => {
    if (e.key === 'ArrowDown') { sel = Math.min(items.length - 1, sel + 1); draw(); e.preventDefault(); }
    else if (e.key === 'ArrowUp') { sel = Math.max(0, sel - 1); draw(); e.preventDefault(); }
    else if (e.key === 'Enter') pick(sel);
    else if (e.key === 'Escape') close();
  };
  listEl.onclick = (e) => { const b = e.target.closest('.pal-item'); if (b) pick(Number(b.dataset.i)); };
  $('.modal-backdrop', root).onclick = close;
  draw();
  input.focus();
}

function go(view) {
  S.view = view;
  // Player counts go stale, so update them when the library is opened.
  if (view === 'games' && S.snap.games.length && Date.now() - (S.gamesAt || 0) > 5 * 60_000) {
    S.gamesAt = Date.now();
    api('refresh_games').catch(() => {});
  }
  renderAll();
  $('#content').scrollTop = 0;
}

// ================================================================== events

function selectAccount(id, e) {
  const list = visibleAccounts().map((a) => a.id);
  if (e?.shiftKey && S.lastClicked && list.includes(S.lastClicked)) {
    const [i, j] = [list.indexOf(S.lastClicked), list.indexOf(id)].sort((x, y) => x - y);
    list.slice(i, j + 1).forEach((x) => S.selected.add(x));
  } else if (S.selected.has(id)) S.selected.delete(id);
  else S.selected.add(id);
  S.lastClicked = id;
  renderContent();
  renderTargetChip();
  renderBulk();
}

const actions = {
  // accounts
  select: (id, e) => selectAccount(id, e),
  'select-all': () => {
    const list = visibleAccounts();
    const all = list.every((a) => S.selected.has(a.id));
    list.forEach((a) => (all ? S.selected.delete(a.id) : S.selected.add(a.id)));
    renderAll();
  },
  fav: (id) => patch([id], { favorite: !acct(id).favorite }),
  play: (id) => launch([id]),
  details: (id) => { S.drawer = S.drawer === id ? null : id; renderContent(); renderDrawer(); },
  relogin: (id) => {
    const a = acct(id || S.drawer);
    if (a?.passkeyId) return actions['relogin-passkey'](a.id);
    if (a?.hasLogin) return actions['relogin-password'](a.id);
    return addBrowser();
  },
  'relogin-passkey': (id) => run(() => api('login_passkey', { id: id || S.drawer }), (a) => `Signed ${a.username} back in`),
  'relogin-password': (id) => run(() => api('relogin_account', { id: id || S.drawer }), 'Signed back in'),
  'save-passkey': savePasskey,
  'add-passkey': addPasskey,
  'view-grid': () => saveSettings({ view: 'grid' }).then(renderContent),
  'view-list': () => saveSettings({ view: 'list' }).then(renderContent),
  'refresh-all': () => run(() => api('refresh_accounts', { ids: null }), 'Accounts refreshed'),
  'clear-filters': () => { S.filter = 'all'; S.tag = null; S.search = ''; $('#search').value = ''; S.folder = 'all'; renderAll(); },
  'add-browser': addBrowser,
  'add-login': addLogin,
  'add-cookie': addCookie,
  'forget-login': () => run(() => api('forget_login', { id: S.drawer }), 'Saved password removed'),
  panic: async () => { if (await confirmBox('Panic: close everything?', 'This closes every Roblox client and locks the vault immediately.', 'Close all & lock')) { await api('panic_button'); lockNow(); } },
  'run-preset': (_, e, el) => run(() => api('run_preset', { id: el.closest('[data-preset]').dataset.preset }), (n) => `Launching ${n} account(s)…`),
  'edit-preset': async (_, e, el) => {
    const p = S.snap.presets.find((x) => x.id === el.closest('[data-preset]').dataset.preset);
    const n = S.selected.size;
    const v = await modal({
      title: 'Edit preset',
      body: `<p class="muted small">${p.accountIds.length} account${p.accountIds.length === 1 ? '' : 's'}: ${esc(p.accountIds.map((id) => acct(id)).filter(Boolean).map(nameOf).join(', '))}<br>Destination: ${esc(p.targetLabel || 'none')}</p>
        <label>Name<input name="name" value="${esc(p.name)}" autofocus required></label>
        <label class="check-row"><input type="checkbox" name="tile" ${p.tile ? 'checked' : ''}> Arrange windows after launching</label>
        ${S.target ? `<label class="check-row"><input type="checkbox" name="retarget" ${p.target ? '' : 'checked'}> Change destination to ${esc(S.target.label)}</label>` : ''}
        ${n ? `<label class="check-row"><input type="checkbox" name="reselect"> Change accounts to the ${n} selected now</label>` : ''}
        <label class="check-row"><input type="checkbox" name="delete"> Delete this preset</label>`,
    });
    if (!v) return;
    if (v.delete) return run(() => api('delete_preset', { id: p.id }), 'Preset deleted');
    await run(() => api('save_preset', {
      id: p.id, name: v.name, tile: !!v.tile,
      accountIds: v.reselect ? [...S.selected] : p.accountIds,
      target: v.retarget ? S.target.target : p.target,
      targetLabel: v.retarget ? S.target.label : p.targetLabel,
    }), 'Preset saved');
  },
  'sess-table': () => { S.sessionView = 'table'; renderContent(); },
  'sess-tiles': () => { S.sessionView = 'tiles'; renderContent(); },
  'clear-attention': () => run(() => api('mark_attention', { id: S.drawer, needs: false }), 'Flag cleared'),
  payouts: () => run(() => api('open_payouts', { groupId: null })),
  'clear-browser': async () => {
    if (await confirmBox('Reset browser session?', "This wipes this account's saved browser session on this PC — cookies, trusted-device and on-device passkey state. The next 'Open in browser' will ask you to sign in again. The account itself isn't affected.", 'Reset session', false))
      run(() => api('clear_browser_session', { id: S.drawer }), 'Browser session cleared');
  },
  'add-totp': async () => {
    const v = await modal({
      title: 'Add authenticator key',
      body: `<p class="muted small">Paste the 2FA setup key (base32) for an account you own. Lowdy shows the current 6-digit code for you to type — it never submits it. Only add keys for your own accounts.</p>
        <label>Setup key<input name="s" class="mono" placeholder="Setup key or otpauth:// link" autofocus required></label>`,
      confirm: 'Save key',
    });
    if (v) await run(() => api('set_totp', { id: S.drawer, secret: v.s }), '2FA key saved');
  },
  'clear-totp': () => run(() => api('clear_totp', { id: S.drawer }), '2FA key removed'),
  'import-cookies': importCookies,
  'import-bitwarden': importBitwarden,
  'import-ram': async () => reportImport(await run(() => api('import_ram'))),
  'new-folder': () => folderDialog(),
  lock: lockNow,
  // drawer
  'close-drawer': () => { S.drawer = null; renderContent(); renderDrawer(); },
  'copy-uid': () => { navigator.clipboard.writeText(String(acct(S.drawer).userId)); toast('User ID copied', 'success'); },
  browser: () => run(() => api('open_account_browser', { id: S.drawer })),
  profile: () => run(() => api('open_external', { url: `https://www.roblox.com/users/${acct(S.drawer).userId}/profile` })),
  'target-here': () => { const h = serverOf(S.drawer); setTarget(h.target, h.label, h.game); toast('Destination set to this server', 'success'); },
  'bring-here': () => {
    const ids = [...S.selected].filter((id) => id !== S.drawer);
    if (!ids.length) return toast('Select the accounts to bring first.', 'error');
    const h = serverOf(S.drawer);
    return launch(ids, h.target, h.label);
  },
  'copy-code': (_, e, el) => { navigator.clipboard.writeText(el.textContent.replace(/\s/g, '')); toast('Code copied', 'success'); },
  'refresh-one': () => run(() => api('refresh_accounts', { ids: [S.drawer] }), 'Account refreshed'),
  'rm-tag': (_, e, el) => patch([S.drawer], { removeTags: [el.dataset.tag] }),
  'acct-color': (_, e, el) => patch([S.drawer], { color: el.dataset.color }),
  'toggle-rejoin': (id, e, el) => patch([id || S.drawer], { autoRejoin: el.checked }),
  rotate: async () => {
    if (await confirmBox('Sign out other sessions?', 'This signs the account out of every other browser, phone and PC, including any copy of its cookie someone else might have. Lowdy stays signed in with a fresh session.', 'Sign out others'))
      run(() => api('rotate_session', { id: S.drawer }), 'Other sessions signed out');
  },
  'remove-one': async () => {
    const a = acct(S.drawer);
    if (await confirmBox(`Remove ${nameOf(a)}?`, "Lowdy will forget this account and its saved login. The Roblox account itself isn't affected.", 'Remove')) {
      await run(() => api('remove_accounts', { ids: [a.id] }), 'Account removed');
      S.selected.delete(a.id);
      S.drawer = null;
    }
  },
  // bulk
  'bulk-launch': () => launch([...S.selected]),
  'bulk-move': async () => {
    const v = await modal({
      title: `Move ${S.selected.size} account(s)`,
      body: `<label>Folder<select name="folder"><option value="">Unsorted</option>${S.snap.folders.map((f) => `<option value="${f.id}">${esc(f.name)}</option>`).join('')}</select></label>`,
      confirm: 'Move',
    });
    if (v) patch(S.selected, { folder: v.folder });
  },
  'bulk-tag': async () => {
    const v = await modal({
      title: `Tag ${S.selected.size} account(s)`,
      body: `<label>Add tags (comma separated)<input name="add" autofocus></label><label>Remove tags<input name="remove"></label>`,
      confirm: 'Apply',
    });
    if (!v) return;
    const split = (s) => s.split(',').map((x) => x.trim().replace(/^#/, '')).filter(Boolean);
    patch(S.selected, { addTags: split(v.add), removeTags: split(v.remove) });
  },
  'bulk-rejoin': () => {
    const on = ![...S.selected].every((id) => acct(id)?.autoRejoin);
    patch(S.selected, { autoRejoin: on }).then(() => toast(`Auto-rejoin ${on ? 'on' : 'off'} for ${S.selected.size} account(s)`, 'success'));
  },
  'bulk-refresh': () => run(() => api('refresh_accounts', { ids: [...S.selected] }), 'Checked'),
  'bulk-close': () => [...S.selected].forEach((id) => api('kill_session', { accountId: id })),
  'bulk-remove': async () => {
    const n = S.selected.size;
    if (await confirmBox(`Remove ${n} account(s)?`, 'Lowdy will forget these accounts and their saved logins.', `Remove ${n}`)) {
      await run(() => api('remove_accounts', { ids: [...S.selected] }), `Removed ${n} account(s)`);
      S.selected.clear();
      S.drawer = null;
    }
  },
  'bulk-preset': async () => {
    const ids = [...S.selected];
    const v = await modal({
      title: 'Save launch preset',
      body: `<p class="muted small">Saves ${ids.length} account${ids.length > 1 ? 's' : ''}${S.target ? ` + ${esc(S.target.label)}` : ' (no game — add one first for one-click launch)'}. Run it anytime from the sidebar.</p>
        <label>Name<input name="name" placeholder="e.g. Farm squad" autofocus required></label>
        <label class="check-row"><input type="checkbox" name="tile" checked> Arrange windows after launching</label>`,
      confirm: 'Save preset',
    });
    if (!v) return;
    await run(() => api('save_preset', { id: null, name: v.name, accountIds: ids, target: S.target?.target || null, targetLabel: S.target?.label || '', tile: !!v.tile }), `Saved "${v.name}"`);
  },
  'clear-selection': () => { S.selected.clear(); renderAll(); },
  // sessions
  tile: () => run(() => api('tile_windows'), (n) => `Arranged ${n} window(s)`),
  'minimize-all': () => run(() => api('minimize_windows'), (n) => `Minimized ${n} window${n === 1 ? '' : 's'}`),
  focus: (id) => run(() => api('focus_session', { accountId: id })),
  'cancel-queue': () => api('cancel_launches'),
  'clear-sessions': () => api('clear_sessions'),
  'close-all': async () => { if (await confirmBox('Close all Roblox clients?', 'Every running Roblox window will be closed, including ones Lowdy did not start. Auto-rejoin will not restart them.', 'Close all')) run(() => api('close_all_roblox'), (n) => `Closed ${n} client(s)`); },
  kill: (id) => api('kill_session', { accountId: id }),
  'rejoin-now': (id) => { const s = sessionOf(id); api('launch', { ids: [id], target: s.target, targetLabel: s.targetLabel }).catch((e) => toast(errText(e), 'error')); },
  // servers
  'servers-for': (_, e, el) => loadServers(el.dataset.place),
  'servers-refresh': () => loadServers(S.servers.placeId),
  'servers-more': () => loadServers(null, true),
  'sort-desc': () => { S.servers.desc = true; loadServers(S.servers.placeId); },
  'sort-asc': () => { S.servers.desc = false; loadServers(S.servers.placeId); },
  'hide-full': (_, e, el) => { S.servers.hideFull = el.checked; renderContent(); },
  'copy-job': (_, e, el) => { navigator.clipboard.writeText(el.closest('[data-job]').dataset.job); toast('Server ID copied', 'success'); },
  'target-job': (_, e, el) => setTargetInput(String(S.servers.placeId), el.closest('[data-job]').dataset.job),
  'join-job': (_, e, el) => { const j = el.closest('[data-job]').dataset.job; launch([...S.selected], serverTarget(j), serverLabel(j)); },
  'join-smallest': () => {
    const ids = [...S.selected];
    const open = S.servers.list.filter((s) => s.maxPlayers - s.playing >= ids.length).sort((a, b) => a.playing - b.playing);
    if (!open.length) return toast('No server has room for all selected accounts. Try Spread instead.', 'error');
    launch(ids, serverTarget(open[0].id), serverLabel(open[0].id));
  },
  spread: async () => {
    const ids = [...S.selected].filter((id) => acct(id)?.sessionOk !== false);
    const open = S.servers.list.filter((s) => s.playing < s.maxPlayers).sort((a, b) => a.playing - b.playing);
    if (open.length < ids.length) return toast(`Only ${open.length} servers loaded with room. Load more servers first.`, 'error');
    for (let i = 0; i < ids.length; i++) await api('launch', { ids: [ids[i]], target: serverTarget(open[i].id), targetLabel: serverLabel(open[i].id) });
    toast(`Spreading ${ids.length} account${ids.length === 1 ? '' : 's'} across different servers…`, 'success');
  },
  // games
  'game-fav': (_, e, el) => { const p = Number(el.closest('[data-place]').dataset.place); api('set_game_favorite', { placeId: p, favorite: !S.snap.games.find((g) => g.placeId === p)?.favorite }); },
  'game-remove': (_, e, el) => run(() => api('remove_game', { placeId: Number(el.closest('[data-place]').dataset.place) })),
  'game-add': (_, e, el) => run(() => api('add_game', { placeId: Number(el.closest('[data-place]').dataset.place), favorite: true }), 'Added to favorites'),
  'game-target': (_, e, el) => { setTargetInput(el.closest('[data-place]').dataset.place); toast('Game set. Select accounts and press Launch.', 'success'); },
  'clear-search': () => { S.gameSearch = { q: '', results: [], loading: false }; renderContent(); },
  // activity
  'tab-history': () => { S.activityTab = 'history'; renderContent(); },
  'tab-log': () => { S.activityTab = 'log'; renderContent(); },
  'history-target': (_, e, el) => {
    const h = S.snap.history[Number(el.dataset.idx)];
    setTarget(h.target, h.targetLabel, S.snap.games.find((g) => g.placeId === h.target.placeId));
    toast(`Game set to ${h.targetLabel}`, 'success');
  },
  // settings
  'change-password': () => passwordDialog(false),
  'remove-password': () => passwordDialog(true),
  'export-backup': () => backupDialog(false),
  'import-backup': () => backupDialog(true),
  'density-comfortable': () => saveSettings({ density: 'comfortable' }).then(renderContent),
  'density-compact': () => saveSettings({ density: 'compact' }).then(renderContent),
  'check-update': async () => {
    if (isDemo) return toast('Updates are checked in the Lowdy app. This is a browser preview.');
    const u = await run(() => api('check_update'));
    if (u === null) toast(`You're on the latest version (${S.snap?.version || ''}).`, 'success');
    if (S.view === 'settings') renderContent();
  },
  'install-update': () => installUpdate(),
  'dismiss-update': () => { S.updateDismissed = true; renderUpdate(); },
  'test-notif': () => run(() => api('test_notification'), 'Test sent to enabled channels'),
};

function bindEvents() {
  // Pictures that don't load give way to the initials behind them.
  document.addEventListener('error', (e) => { if (e.target.matches?.('.avatar img, .game-icon img, .target-chip img, .game-chip img')) e.target.remove(); }, true);

  document.addEventListener('click', (e) => {
    const el = e.target.closest('[data-act],button[data-view],[data-folder],[data-tag],[data-filter],[data-accent],.theme-dot');
    if (!el || el.disabled) return;
    if (el.matches('input[type=checkbox]')) return; // handled on change
    const id = el.closest('[data-id]')?.dataset.id;
    if (el.dataset.theme) {
      const acc = { raspberry: '#e5396b', graphite: '#8b8b94', blue: '#4f7bff', emerald: '#15b877', mono: '#e8e8ea' }[el.dataset.theme];
      return saveSettings({ theme: el.dataset.theme, accent: acc }).then(renderContent);
    }
    if (el.dataset.view) return go(el.dataset.view);
    if (el.dataset.folder) { S.view = 'accounts'; S.folder = el.dataset.folder; return renderAll(); }
    if (el.dataset.tag && !el.dataset.act) { S.view = 'accounts'; S.tag = S.tag === el.dataset.tag ? null : el.dataset.tag; return renderAll(); }
    if (el.dataset.filter) { S.filter = el.dataset.filter; return renderAll(true); }
    if (el.dataset.accent) return saveSettings({ accent: el.dataset.accent }).then(renderContent);
    const fn = actions[el.dataset.act];
    if (fn) { e.preventDefault(); e.stopPropagation(); Promise.resolve(fn(id, e, el)).catch(() => {}); }
  });

  // clicking a card body opens it; ctrl/shift-click selects
  $('#content').addEventListener('click', (e) => {
    if (e.target.closest('button,input,select,a,label')) return;
    const c = e.target.closest('.card[data-id], tr[data-id]');
    if (!c || S.view !== 'accounts') return;
    if (e.ctrlKey || e.metaKey || e.shiftKey || S.selected.size) selectAccount(c.dataset.id, e);
    else actions.details(c.dataset.id);
  });

  // folder context: double-click to edit
  $('#sidebar').addEventListener('dblclick', (e) => {
    const f = e.target.closest('[data-folder]');
    if (f && folderOf(f.dataset.folder)) folderDialog(folderOf(f.dataset.folder));
  });

  document.addEventListener('change', (e) => {
    const el = e.target;
    if (el.matches('input[type=checkbox][data-act]')) {
      const id = el.closest('[data-id]')?.dataset.id;
      actions[el.dataset.act]?.(id, e, el);
    } else if (el.dataset.setting) {
      const v = el.type === 'checkbox' ? el.checked : el.type === 'number' || el.tagName === 'SELECT' ? Number(el.value) : el.value;
      saveSettings({ [el.dataset.setting]: v }).then(() => { renderSidebar(); if (el.dataset.setting === 'multiRoblox' && v) toast('Multi-Roblox is on. If Roblox was already open, close it first.', 'info', 6000); });
    } else if (el.dataset.settingText) {
      saveSettings({ [el.dataset.settingText]: el.value });
    } else if (el.dataset.settingLocal === 'sort') { S.sort = el.value; renderContent(true); }
    else if (el.dataset.field === 'folder') patch([S.drawer], { folder: el.value });
  });

  document.addEventListener('focusout', (e) => {
    const el = e.target;
    if (el.dataset?.field === 'alias' && el.value !== acct(S.drawer)?.alias) patch([S.drawer], { alias: el.value });
    if (el.dataset?.field === 'notes' && el.value !== acct(S.drawer)?.notes) patch([S.drawer], { notes: el.value });
    setTimeout(flush, 0);
  });

  // Redrawing between press and release would swallow the click, so wait for
  // the button to come up.
  const flush = () => {
    if (S.pressing) return;
    if ($('#drawer').dataset.dirty) renderDrawer();
    if ($('#content').dataset.dirty) renderContent();
  };
  document.addEventListener('pointerdown', () => (S.pressing = true), true);
  ['pointerup', 'pointercancel', 'dragend'].forEach((ev) => document.addEventListener(ev, () => { S.pressing = false; setTimeout(flush, 30); }, true));
  window.addEventListener('blur', () => { S.pressing = false; });

  document.addEventListener('keydown', (e) => {
    const el = e.target;
    if (el.dataset?.field === 'new-tag' && e.key === 'Enter') {
      e.preventDefault();
      const t = el.value.trim().replace(/^#/, '');
      if (t) { el.value = ''; el.blur(); patch([S.drawer], { addTags: [t] }); }
      return;
    }
    if (el.dataset?.field === 'alias' && e.key === 'Enter') el.blur();
    if (!S.snap) return;
    const typing = /INPUT|TEXTAREA|SELECT/.test(el.tagName);
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'p') { e.preventDefault(); actions.panic(); }
    else if ($('#modal-root.open') || $('#palette.open')) return; // the shortcuts below act on the page behind
    else if ((e.ctrlKey || e.metaKey) && /^[1-6]$/.test(e.key)) { e.preventDefault(); go(Object.keys(TITLES)[e.key - 1]); }
    else if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); launchFromBar(); }
    else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); palette(); }
    else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') { e.preventDefault(); go('accounts'); $('#search').focus(); }
    else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a' && !typing && S.view === 'accounts') { e.preventDefault(); actions['select-all'](); }
    else if (e.key === 'Escape' && !typing && !$('#modal-root.open') && !$('#palette.open')) {
      if (S.drawer) actions['close-drawer']();
      else if (S.selected.size) actions['clear-selection']();
    }
  });

  document.addEventListener('submit', (e) => {
    const f = e.target.dataset.form;
    if (!f) return;
    e.preventDefault();
    const v = new FormData(e.target);
    if (f === 'server-place') loadServers(v.get('place'));
    if (f === 'game-search') {
      const q = String(v.get('q')).trim();
      if (/^\d+$/.test(q)) return run(() => api('add_game', { placeId: Number(q), favorite: true }), (g) => `Added ${g.name}`);
      S.gameSearch = { q, results: [], loading: true };
      renderContent(true);
      api('search_games', { query: q })
        .then((r) => (S.gameSearch.results = r))
        .catch((x) => toast(errText(x), 'error'))
        .finally(() => { S.gameSearch.loading = false; if (S.view === 'games') renderContent(true); });
    }
  });

  // top bar
  let searchT;
  $('#search').addEventListener('input', (e) => {
    clearTimeout(searchT);
    searchT = setTimeout(() => { S.search = e.target.value; if (S.view !== 'accounts') S.view = 'accounts'; renderAll(); }, 120);
  });
  $('#target-form').addEventListener('submit', (e) => { e.preventDefault(); resolveTarget(); });
  $('#target-input').addEventListener('change', () => resolveTarget());
  $('#job-input').addEventListener('change', () => $('#target-input').value && resolveTarget());
  $('#target-input').addEventListener('input', renderTargetChip);
  $('#launch-btn').addEventListener('click', (e) => { e.preventDefault(); launchFromBar(); });
  $('#follow-btn').addEventListener('click', (e) => { e.preventDefault(); joinUser(); });
  $('#add-btn').addEventListener('click', (e) => { e.stopPropagation(); $('#add-menu').classList.toggle('open'); });
  $('#add-menu').addEventListener('click', () => $('#add-menu').classList.remove('open'));
  document.addEventListener('click', (e) => { if (!e.target.closest('.add-wrap')) $('#add-menu').classList.remove('open'); });
  $('#palette-btn').addEventListener('click', palette);

  // drag accounts onto folders, or onto each other to reorder
  let dragIds = [];
  document.addEventListener('dragstart', (e) => {
    const c = e.target.closest?.('[data-id][draggable]');
    if (!c) return;
    dragIds = S.selected.has(c.dataset.id) ? [...S.selected] : [c.dataset.id];
    e.dataTransfer.setData('text/plain', dragIds.join(','));
    e.dataTransfer.effectAllowed = 'move';
    document.body.classList.add('dragging');
  });
  document.addEventListener('dragend', () => { document.body.classList.remove('dragging'); $$('.drop-hover').forEach((x) => x.classList.remove('drop-hover')); });
  document.addEventListener('dragover', (e) => {
    const t = e.target.closest?.('[data-drop], .card[data-id]');
    if (!t || !dragIds.length) return;
    e.preventDefault();
    $$('.drop-hover').forEach((x) => x !== t && x.classList.remove('drop-hover'));
    t.classList.add('drop-hover');
  });
  document.addEventListener('drop', (e) => {
    const t = e.target.closest?.('[data-drop], .card[data-id]');
    if (!t || !dragIds.length) return;
    e.preventDefault();
    if (t.dataset.drop) {
      const k = t.dataset.drop;
      if (k === 'fav') patch(dragIds, { favorite: true });
      else if (k !== 'all') patch(dragIds, { folder: k === 'none' ? '' : k }).then(() => toast(`Moved ${dragIds.length} account(s)`, 'success'));
    } else if (t.dataset.id && !dragIds.includes(t.dataset.id)) {
      const order = S.snap.accounts.slice().sort((a, b) => a.order - b.order).map((a) => a.id).filter((id) => !dragIds.includes(id));
      order.splice(order.indexOf(t.dataset.id), 0, ...dragIds);
      S.sort = 'custom';
      api('reorder_accounts', { ids: order });
    }
    dragIds = [];
  });

  // idle tracking for auto-lock
  ['mousemove', 'keydown', 'mousedown', 'wheel'].forEach((ev) => document.addEventListener(ev, () => (S.lastActivity = Date.now()), { passive: true }));

  // live timers
  setInterval(() => {
    const now = Date.now();
    $$('[data-since]').forEach((el) => (el.textContent = fmtDur(now - Number(el.dataset.since))));
    $$('[data-until]').forEach((el) => { const t = Number(el.dataset.until); el.textContent = t ? (t > now ? Math.ceil((t - now) / 1000) + 's' : 'now') : '…'; });
    updateTotp();
    const s = S.snap?.settings;
    if (s && S.status?.mode === 'password' && s.autoLockMinutes > 0 && now - S.lastActivity > s.autoLockMinutes * 60_000) lockNow();
  }, 1000);

  // periodic account refresh (Robux, avatars, session validity)
  setInterval(() => { if (S.snap && !isDemo) api('refresh_accounts', { ids: null }).catch(() => {}); }, 20 * 60_000);

  // backend events
  listen('sessions', (p) => {
    if (!S.snap) return;
    S.snap.sessions = p;
    renderSidebar();
    if (['accounts', 'sessions'].includes(S.view)) renderContent();
    if (S.drawer) renderDrawer();
  });
  listen('presence', (p) => {
    if (!S.snap) return;
    S.snap.presence = p;
    if (['accounts', 'sessions'].includes(S.view)) renderContent();
    if (S.drawer) renderDrawer();
  });
  listen('log', (l) => {
    if (!S.snap) return;
    S.snap.logs.unshift(l);
    if (l.level === 'error' || l.level === 'warn') toast(l.message, l.level === 'error' ? 'error' : 'info', 5000);
    if (S.view === 'activity') renderContent();
  });
  listen('data-changed', refetchSoon);
  listen('update-available', (u) => { S.update = u; renderUpdate(); if (S.view === 'settings' && S.snap) renderContent(); });
  listen('update-progress', (p) => { S.updateProgress = p; renderUpdate(); });
  listen('vault-locked', () => lockNow());
  listen('tray-action', (a) => {
    if (a === 'lock') lockNow();
    if (a === 'panic') actions.panic();
    if (a === 'close_all') api('close_all_roblox');
    if (a === 'tile') api('tile_windows').catch((e) => toast(errText(e), 'error'));
  });
}

let totpBusy = false;
async function updateTotp() {
  const el = $('.totp-code[data-totp]');
  if (!el || totpBusy) return;
  totpBusy = true;
  try {
    const { code, seconds } = await api('totp_code', { id: el.dataset.totp });
    const c = $('code', el);
    if (c) c.textContent = code.slice(0, 3) + ' ' + code.slice(3);
    const ring = $('.totp-ring span', el);
    if (ring) ring.style.width = `${(seconds / 30) * 100}%`;
  } catch {} finally { totpBusy = false; }
}

// ================================================================== start

bindEvents();
boot().catch((e) => {
  document.body.classList.add('locked');
  $('#lock').innerHTML = `<div class="lock-card"><h1>Something went wrong</h1><p class="lock-error">${esc(errText(e))}</p></div>`;
});
