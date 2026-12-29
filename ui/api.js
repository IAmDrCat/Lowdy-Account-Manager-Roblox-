// Bridge to the Rust backend. When opened in a normal browser (no Tauri),
// a demo backend with sample data is used so the UI can be previewed.

const T = window.__TAURI__;
export const isDemo = !T;

export async function api(cmd, args = {}) {
  if (T) return T.core.invoke(cmd, args);
  return demo(cmd, args);
}

export function listen(event, cb) {
  if (T) return T.event.listen(event, (e) => cb(e.payload));
  (demoListeners[event] ||= []).push(cb);
}

// ------------------------------------------------------------------ demo backend

const demoListeners = {};
const emit = (ev, p) => (demoListeners[ev] || []).forEach((cb) => cb(p));
const now = Date.now();
const min = 60_000;
const uid = () => Math.random().toString(36).slice(2, 10) + '-' + Math.random().toString(36).slice(2, 6);

const games = [
  { placeId: 1000000001, universeId: 994732206, name: 'Adventure game', creator: 'Example Studio', favorite: true, lastPlayed: now - 20 * min, playing: 412883 },
  { placeId: 1000000002, universeId: 3317771874, name: 'Pet game', creator: 'Example Studio', favorite: true, lastPlayed: now - 3 * 60 * min, playing: 98211 },
  { placeId: 1000000003, universeId: 383310974, name: 'Roleplay game', creator: 'Example Studio', favorite: false, lastPlayed: now - 26 * 60 * min, playing: 145004 },
  { placeId: 1000000004, universeId: 1686885941, name: 'Town game', creator: 'Example Studio', favorite: false, lastPlayed: now - 3 * 24 * 60 * min, playing: 501220 },
  { placeId: 1000000005, universeId: 245683, name: 'Racing game', creator: 'Example Studio', favorite: false, lastPlayed: null, playing: 23110 },
];
const folders = [
  { id: 'f1', name: 'Farming', color: '#22c55e', order: 0 },
  { id: 'f2', name: 'Traders', color: '#f59e0b', order: 1 },
  { id: 'f3', name: 'Main', color: '#7c5cff', order: 2 },
];
const mk = (i, username, display, extra = {}) => ({
  id: 'a' + i, userId: 1000000 + i * 7919, username, displayName: display, alias: '', notes: '', folder: null, tags: [],
  color: null, favorite: false, autoRejoin: false, addedAt: now - i * 86400000, lastLaunched: now - i * 3 * 60 * min,
  lastChecked: now - 5 * min, sessionOk: true, robux: Math.floor(Math.random() * 4000), premium: false, avatarUrl: null, order: i, ...extra,
});
const accounts = [
  mk(1, 'NovaStrike_01', 'Nova', { folder: 'f3', favorite: true, premium: true, robux: 18450, tags: ['main'], alias: 'Main', notes: 'Trading account. 2FA on.', hasLogin: true }),
  mk(2, 'farm_alpha', 'Alpha', { folder: 'f1', autoRejoin: true, tags: ['grind', 'afk'] }),
  mk(3, 'farm_bravo', 'Bravo', { folder: 'f1', autoRejoin: true, tags: ['grind', 'afk'] }),
  mk(4, 'farm_charlie', 'Charlie', { folder: 'f1', autoRejoin: true, tags: ['grind', 'afk'] }),
  mk(5, 'farm_delta', 'Delta', { folder: 'f1', autoRejoin: true, tags: ['grind'], sessionOk: false }),
  mk(6, 'PetVaultKeeper', 'Keeper', { folder: 'f2', tags: ['pets', 'storage'], robux: 920 }),
  mk(7, 'hunter_x', 'Hunter', { folder: 'f2', tags: ['pets'], premium: true }),
  mk(8, 'mapleleaf_rp', 'Maple', { tags: ['rp'] }),
  mk(9, 'quietbuilder42', 'Builder', { tags: [] }),
];
const presence = {
  a1: { userPresenceType: 1, lastLocation: 'Website', userId: accounts[0].userId },
  a2: { userPresenceType: 2, placeId: 1000000001, gameId: '0f1e2d3c-1111-2222-3333-444455556666', lastLocation: 'Adventure game', userId: accounts[1].userId },
  a3: { userPresenceType: 2, lastLocation: 'Adventure game', userId: accounts[2].userId },
  a4: { userPresenceType: 0, userId: accounts[3].userId },
  a7: { userPresenceType: 2, lastLocation: 'Pet game', userId: accounts[6].userId },
  a9: { userPresenceType: 3, lastLocation: 'Studio', userId: accounts[8].userId },
};
const bf = { kind: 'place', placeId: 1000000001, jobId: null };
const sess = (id, label, extra) => ({ accountId: id, label, target: bf, targetLabel: 'Adventure game', pid: null, status: 'running', startedAt: now - 47 * min, restarts: 0, lastInGame: now, location: 'Adventure game', nextRejoinAt: null, message: null, ...extra });
let sessions = {
  sessions: [
    sess('a2', 'farm_alpha', { pid: 14212, memoryMb: 925 }),
    sess('a3', 'farm_bravo', { pid: 15880, memoryMb: 1100, startedAt: now - 3 * 60 * min, restarts: 2 }),
    sess('a4', 'farm_charlie', { status: 'rejoining', nextRejoinAt: now + 18_000, location: null, restarts: 1 }),
    sess('a7', 'hunter_x', { pid: 9120, memoryMb: 850, target: { kind: 'place', placeId: 1000000002 }, targetLabel: 'Pet game', location: 'Pet game', startedAt: now - 12 * min }),
  ],
  untracked: 0,
};
const logs = [
  { at: now - 1 * min, level: 'warn', message: "farm_charlie's client closed. Rejoining in 20s." },
  { at: now - 12 * min, level: 'info', message: 'Launching hunter_x → Pet game' },
  { at: now - 47 * min, level: 'info', message: 'Launching farm_alpha → Adventure game' },
  { at: now - 50 * min, level: 'warn', message: '1 account session(s) have expired. Log in to them again.' },
];
const history = accounts.slice(0, 6).map((a, i) => ({ at: now - i * 37 * min, accountId: a.id, account: a.username, targetLabel: i % 3 ? 'Adventure game' : 'Pet game', ok: i !== 4, message: i === 4 ? "This account's session has expired." : i === 2 ? 'Auto-rejoin' : '' }));
let settings = {
  multiRoblox: true, launchDelaySecs: 8, renameWindows: true, lowPriority: false, autoRejoin: true, rejoinOnDisconnect: true,
  rejoinAfterMinutes: 3, autoLockMinutes: 0, minimizeToTray: false, presenceIntervalSecs: 45, accent: '#e5396b', theme: 'raspberry', density: 'comfortable', view: 'grid', lastTarget: '',
  notifications: true, discordWebhook: '', discordEnabled: false, autoUpdate: true, fpsLimit: 0, teleportFix: false, minimizeClients: false, startWithWindows: false,
};
let presets = [
  { id: 'p1', name: 'Farm squad → Adventure game', accountIds: ['a2', 'a3', 'a4', 'a5'], target: bf, targetLabel: 'Adventure game', tile: true },
  { id: 'p2', name: 'Traders online', accountIds: ['a6', 'a7'], target: { kind: 'app' }, targetLabel: 'Roblox app', tile: false },
];
// enrich demo accounts with history + flags
accounts.forEach((a, i) => {
  a.hasTotp = a.id === 'a1';
  a.playSecs = [5400, 412000, 388000, 260000, 91000, 7200, 45000, 0, 0][i];
  a.needsAttention = a.id === 'a5';
  const base = a.robux || 0;
  a.robuxHistory = Array.from({ length: 10 }, (_, k) => [now - (9 - k) * 3600000, Math.max(0, Math.round(base * (0.6 + 0.05 * k) + (k % 3) * 40))]);
});
let unlocked = false;
let bw = 'missing';
const bwLogins = [
  { id: 'b1', name: 'Roblox main', username: 'NovaStrike_01', hasTotp: true, accountId: 'a1' },
  { id: 'b2', name: 'Roblox', username: 'farm_delta', hasTotp: false, accountId: 'a5' },
  { id: 'b3', name: 'roblox.com', username: 'farm_echo', hasTotp: false, accountId: null },
  { id: 'b4', name: 'roblox.com (old)', username: 'old_account_2016', hasTotp: false, accountId: null },
];
let exists = true;
const servers = Array.from({ length: 24 }, (_, i) => ({ id: crypto.randomUUID?.() || uid(), maxPlayers: 12, playing: Math.max(1, 12 - Math.floor(i / 2)), fps: 59.8 - i * 0.3, ping: 40 + i * 9 }));
const changed = () => setTimeout(() => emit('data-changed'), 10);

async function demo(cmd, a) {
  await new Promise((r) => setTimeout(r, 120));
  const byId = (id) => accounts.find((x) => x.id === id);
  switch (cmd) {
    case 'vault_status': return { exists, unlocked, mode: exists ? 'os' : null, osProtectionAvailable: true };
    case 'vault_unlock': unlocked = true; return { exists: true, unlocked, mode: 'os', osProtectionAvailable: true };
    case 'vault_create': exists = true; unlocked = true; return { exists, unlocked, mode: a.password ? 'password' : 'os', osProtectionAvailable: true };
    case 'vault_lock': unlocked = false; return { exists, unlocked, mode: 'os', osProtectionAvailable: true };
    case 'reset_vault': exists = false; unlocked = false; return { exists, unlocked, mode: null, osProtectionAvailable: true };
    case 'get_snapshot':
      return { accounts: [...accounts].sort((x, y) => x.order - y.order), folders, games, settings, history, logs, sessions, presence, presets, version: "1.3.0 (demo)" };
    case 'save_preset': { const old = presets.find((p) => p.id === a.id); if (old) { Object.assign(old, { name: a.name, accountIds: a.accountIds, target: a.target, targetLabel: a.targetLabel, tile: a.tile }); changed(); return old; } const p = { id: uid(), name: a.name, accountIds: a.accountIds, target: a.target, targetLabel: a.targetLabel, tile: a.tile }; presets.push(p); changed(); return p; }
    case 'refresh_games': case 'focus_session': return null;
    case 'minimize_windows': return 3;
    case 'delete_preset': presets.splice(presets.findIndex((p) => p.id === a.id), 1); changed(); return null;
    case 'run_preset': { const p = presets.find((x) => x.id === a.id); if (p) await demo('launch', { ids: p.accountIds, target: p.target, targetLabel: p.targetLabel }); return p ? p.accountIds.length : 0; }
    case 'set_totp': { const x = byId(a.id); if (x) x.hasTotp = true; changed(); return null; }
    case 'clear_totp': { const x = byId(a.id); if (x) x.hasTotp = false; changed(); return null; }
    case 'totp_code': { const t = Math.floor(Date.now() / 1000); return { code: String(((byId(a.id)?.userId || 7) * 7 + Math.floor(t / 30)) % 1000000).padStart(6, '0'), seconds: 30 - (t % 30) }; }
    case 'mark_attention': { const x = byId(a.id); if (x) x.needsAttention = a.needs; changed(); return null; }
    case 'panic_button': sessions.sessions.forEach((s) => { s.status = 'exited'; s.pid = null; }); emit('sessions', { ...sessions }); unlocked = false; emit('vault-locked'); return 3;
    case 'update_accounts':
      for (const id of a.ids) {
        const x = byId(id); const p = a.patch;
        if (p.alias !== undefined) x.alias = p.alias;
        if (p.notes !== undefined) x.notes = p.notes;
        if (p.folder !== undefined) x.folder = p.folder || null;
        if (p.tags) x.tags = p.tags;
        if (p.addTags) p.addTags.forEach((t) => !x.tags.includes(t) && x.tags.push(t));
        if (p.removeTags) x.tags = x.tags.filter((t) => !p.removeTags.includes(t));
        if (p.color !== undefined) x.color = p.color || null;
        if (p.favorite !== undefined) x.favorite = p.favorite;
        if (p.autoRejoin !== undefined) x.autoRejoin = p.autoRejoin;
      }
      changed(); return null;
    case 'reorder_accounts': a.ids.forEach((id, i) => (byId(id).order = i)); changed(); return null;
    case 'remove_accounts': a.ids.forEach((id) => accounts.splice(accounts.indexOf(byId(id)), 1)); changed(); return null;
    case 'create_folder': { const f = { id: uid(), name: a.name, color: a.color, order: folders.length }; folders.push(f); changed(); return f; }
    case 'update_folder': Object.assign(folders.find((f) => f.id === a.id), { name: a.name, color: a.color }); changed(); return null;
    case 'delete_folder': folders.splice(folders.findIndex((f) => f.id === a.id), 1); accounts.forEach((x) => x.folder === a.id && (x.folder = null)); changed(); return null;
    case 'resolve_target': {
      const id = Number(String(a.input).match(/\d{5,}/)?.[0]);
      const g = games.find((x) => x.placeId === id) || games[0];
      return { target: { kind: 'place', placeId: g.placeId, jobId: a.jobId || null }, label: g.name + (a.jobId ? ' · server ' + a.jobId.slice(0, 8) : ''), game: g };
    }
    case 'resolve_user': { const n = String(a.username).replace(/^@/, '').trim(); if (!n) throw 'Enter a username.'; return { target: { kind: 'follow', userId: 123456, username: n }, label: `Following ${n}`, game: null }; }
    case 'list_servers': return { data: a.descending ? servers : [...servers].reverse(), nextPageCursor: null };
    case 'search_games': return games.filter((g) => g.name.toLowerCase().includes(a.query.toLowerCase())).map((g) => ({ ...g, rootPlaceId: g.placeId, visits: 1e9 }));
    case 'add_game': { const g = games.find((x) => x.placeId === a.placeId); if (g && a.favorite) g.favorite = true; changed(); return g; }
    case 'set_game_favorite': games.find((g) => g.placeId === a.placeId).favorite = a.favorite; changed(); return null;
    case 'remove_game': games.splice(games.findIndex((g) => g.placeId === a.placeId), 1); changed(); return null;
    case 'launch':
      for (const id of a.ids) {
        sessions.sessions = sessions.sessions.filter((s) => s.accountId !== id);
        sessions.sessions.push(sess(id, byId(id).username, { status: 'queued', pid: null, target: a.target, targetLabel: a.targetLabel, startedAt: Date.now(), location: null }));
      }
      emit('sessions', { ...sessions });
      a.ids.forEach((id, i) => setTimeout(() => {
        const s = sessions.sessions.find((x) => x.accountId === id); if (!s) return;
        s.status = 'running'; s.pid = 20000 + i; s.startedAt = Date.now(); emit('sessions', { ...sessions });
      }, 1200 * (i + 1)));
      return a.ids.length;
    case 'kill_session': { const s = sessions.sessions.find((x) => x.accountId === a.accountId); if (s) { s.status = 'exited'; s.pid = null; } emit('sessions', { ...sessions }); return null; }
    case 'close_all_roblox': sessions.sessions.forEach((s) => { s.status = 'exited'; s.pid = null; }); emit('sessions', { ...sessions }); return 3;
    case 'clear_sessions': sessions.sessions = sessions.sessions.filter((s) => !['exited', 'failed'].includes(s.status)); emit('sessions', { ...sessions }); return null;
    case 'cancel_launches': sessions.sessions = sessions.sessions.filter((s) => s.status !== 'queued'); emit('sessions', { ...sessions }); return null;
    case 'update_settings': settings = a.settings; return settings;
    case 'tile_windows': return 3;
    case 'refresh_accounts': case 'refresh_presence': return null;
    case 'relogin_account': { const x = accounts.find((y) => y.id === a.id); if (x) { x.sessionOk = true; } changed(); return null; }
    case 'save_passkey': { const x = byId(a.id); if (x) x.passkeyId = 'demo'; changed(); return null; }
    case 'login_passkey': { const x = byId(a.id); if (!x) throw 'Not available in the browser preview. Run the Lowdy app to use this.'; x.sessionOk = true; x.passkeyId = 'demo'; changed(); return x; }
    case 'bitwarden_status': return { status: bw, email: bw === 'locked' ? 'you@example.com' : null, server: null };
    case 'bitwarden_install': bw = 'unauthenticated'; return null;
    case 'bitwarden_login': bw = 'locked'; return demo('bitwarden_status');
    case 'bitwarden_read': if (a.password === 'wrong') throw 'Bitwarden: Invalid master password.'; return bwLogins;
    case 'bitwarden_sign_in': {
      await new Promise((r) => setTimeout(r, 900));
      const l = bwLogins.find((x) => x.id === a.id);
      if (l.id === 'b4') return { result: 'failed', username: l.username, message: 'Incorrect username or password.' };
      const x = byId(l.accountId);
      if (x) { x.sessionOk = true; changed(); return { result: 'updated', username: l.username, message: '' }; }
      accounts.push(mk(accounts.length + 1, l.username, l.username)); changed();
      return { result: 'added', username: l.username, message: '' };
    }
    case 'bitwarden_done': return null;
    case 'forget_login': { const x = accounts.find((y) => y.id === a.id); if (x) x.hasLogin = false; changed(); return null; }
    case 'open_payouts': throw 'Opens in the Lowdy app. This is a browser preview.';
    case 'test_notification': return null;
    case 'clear_browser_session': changed(); return null;
    case 'add_account_browser': case 'add_account_cookie': case 'add_account_login': case 'import_cookies': case 'import_ram': case 'rotate_session':
    case 'export_backup': case 'import_backup': case 'open_account_browser': case 'vault_change_password': case 'open_external':
      throw 'Not available in the browser preview. Run the Lowdy app to use this.';
    default: throw 'Unknown command ' + cmd;
  }
}
