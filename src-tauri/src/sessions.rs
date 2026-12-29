//! Launching clients, tracking which Roblox process belongs to which account,
//! and the watchdog that powers auto-rejoin.

use crate::error::{now_ms, AppError, Res};
use crate::launcher::{launch_uri, new_tracker, Target};
use crate::platform;
use crate::roblox::Presence;
use crate::state::AppState;
use crate::vault::HistoryEntry;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum SessionStatus {
    Queued,
    Launching,
    Running,
    Exited,
    Rejoining,
    Failed,
}

#[derive(Clone, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub account_id: String,
    pub label: String,
    pub target: Target,
    pub target_label: String,
    pub pid: Option<u32>,
    pub status: SessionStatus,
    pub started_at: u64,
    pub restarts: u32,
    pub last_in_game: Option<u64>,
    pub location: Option<String>,
    pub next_rejoin_at: Option<u64>,
    pub message: Option<String>,
    /// Memory the client uses, in MB.
    pub memory_mb: Option<u64>,
    #[serde(skip)]
    pub user_closed: bool,
    /// Which launch request this is. A launch only goes ahead while its session
    /// still carries its token, so cancelling or relaunching can't be overtaken
    /// by work that was queued earlier.
    #[serde(skip)]
    pub token: u64,
    /// The client that was running when this launch was queued, to go back to
    /// if the launch is cancelled.
    #[serde(skip)]
    pub previous: Option<Box<Session>>,
    /// Clients that already existed when this one was started.
    #[serde(skip)]
    pub before: HashSet<u32>,
    /// Id Lowdy put on the client's command line.
    #[serde(skip)]
    pub tracker: String,
    /// Play time has been counted up to here.
    #[serde(skip)]
    pub counted_at: u64,
}

impl Session {
    fn new(account_id: String, label: String, target: Target, target_label: String, status: SessionStatus) -> Self {
        Self {
            account_id,
            label,
            target,
            target_label,
            pid: None,
            status,
            started_at: now_ms(),
            restarts: 0,
            last_in_game: None,
            location: None,
            next_rejoin_at: None,
            message: None,
            memory_mb: None,
            user_closed: false,
            token: next_token(),
            previous: None,
            before: HashSet::new(),
            tracker: String::new(),
            counted_at: now_ms(),
        }
    }

    /// The person closed or cancelled this one: stop anything still under way
    /// for it and don't bring it back.
    pub fn close(&mut self) {
        self.user_closed = true;
        self.next_rejoin_at = None;
        self.token = next_token();
        if self.status != SessionStatus::Running || self.pid.is_none() {
            self.status = SessionStatus::Exited;
        }
    }

    /// Whole seconds of play time not counted yet; marks them as counted.
    fn take_play_secs(&mut self, now: u64) -> u64 {
        let secs = now.saturating_sub(self.counted_at) / 1000;
        self.counted_at += secs * 1000;
        secs
    }

    /// Wait before trying again: 10 s, doubling up to 160 s.
    fn schedule_rejoin(&mut self, now: u64, why: Option<String>) -> u64 {
        let wait = 10_000u64 * (1u64 << self.restarts.min(4));
        self.pid = None;
        self.status = SessionStatus::Rejoining;
        self.next_rejoin_at = Some(now + wait);
        self.message = why;
        wait / 1000
    }
}

fn next_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionsPayload {
    pub sessions: Vec<Session>,
    pub untracked: usize,
}

/// Running Roblox clients and the bytes of memory each uses.
fn roblox_clients(sys: &System) -> HashMap<u32, u64> {
    sys.processes()
        .iter()
        .filter(|(_, p)| platform::is_roblox_process(&p.name().to_string_lossy()))
        .map(|(pid, p)| (pid.as_u32(), p.memory()))
        .collect()
}

fn refresh(sys: &mut System) -> HashMap<u32, u64> {
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_memory());
    roblox_clients(sys)
}

/// The new client for a launch: the one with our id on its command line, or
/// else, when `guess` allows it, one that wasn't there before.
fn find_client(sys: &mut System, tracker: &str, fresh: &[u32], guess: bool) -> Option<u32> {
    if fresh.is_empty() {
        return None;
    }
    let pids: Vec<Pid> = fresh.iter().map(|p| Pid::from_u32(*p)).collect();
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), false, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
    let ours = pids.iter().find(|p| {
        !tracker.is_empty() && sys.process(**p).is_some_and(|p| p.cmd().iter().any(|a| a.to_string_lossy().contains(tracker)))
    });
    ours.map(|p| p.as_u32()).or_else(|| fresh.iter().min().copied().filter(|_| guess))
}

/// Close one Roblox client. Windows reuses process ids, so anything that isn't
/// a Roblox client is left alone.
pub fn kill_pid(pid: u32) -> bool {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    sys.process(Pid::from_u32(pid))
        .filter(|p| platform::is_roblox_process(&p.name().to_string_lossy()))
        .map(|p| p.kill())
        .unwrap_or(false)
}

pub fn kill_all_roblox() -> usize {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes()
        .values()
        .filter(|p| platform::is_roblox_process(&p.name().to_string_lossy()))
        .filter(|p| p.kill())
        .count()
}

/// Close every client and stop everything that would bring one back.
pub fn close_everything(st: &AppState) -> usize {
    st.sessions.lock().unwrap().values_mut().for_each(Session::close);
    kill_all_roblox()
}

fn sorted(st: &AppState) -> Vec<Session> {
    let mut sessions: Vec<Session> = st.sessions.lock().unwrap().values().cloned().collect();
    sessions.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    sessions
}

pub fn payload(st: &AppState) -> SessionsPayload {
    let sessions = sorted(st);
    let tracked: HashSet<u32> = sessions.iter().filter_map(|s| s.pid).collect();
    let untracked = st.alive.lock().unwrap().keys().filter(|p| !tracked.contains(p)).count();
    SessionsPayload { sessions, untracked }
}

/// Clients to arrange or minimize, in the order the list shows them. Clients
/// Lowdy didn't start come last.
pub fn window_pids(st: &AppState) -> Vec<u32> {
    let mut pids: Vec<u32> = sorted(st).iter().filter_map(|s| s.pid).collect();
    let mut others: Vec<u32> = st.alive.lock().unwrap().keys().copied().filter(|p| !pids.contains(p)).collect();
    others.sort_unstable();
    pids.extend(others);
    pids
}

pub fn emit_sessions(app: &AppHandle) {
    let st = app.state::<AppState>();
    let _ = app.emit("sessions", payload(&st));
}

/// Change a session, but only while it still belongs to this launch.
fn update(st: &AppState, account_id: &str, token: u64, f: impl FnOnce(&mut Session)) -> bool {
    match st.sessions.lock().unwrap().get_mut(account_id) {
        Some(s) if s.token == token => {
            f(s);
            true
        }
        _ => false,
    }
}

/// Mark accounts as queued so the UI shows them immediately. Returns each
/// account with the token its launch must present.
pub fn queue(st: &AppState, items: &[(String, String)], target: &Target, target_label: &str) -> Vec<(String, u64)> {
    let mut sessions = st.sessions.lock().unwrap();
    items
        .iter()
        .map(|(id, label)| {
            let mut s = Session::new(id.clone(), label.clone(), target.clone(), target_label.to_string(), SessionStatus::Queued);
            if let Some(old) = sessions.remove(id) {
                s.pid = old.pid;
                s.previous = match old.status {
                    SessionStatus::Running => Some(Box::new(old)),
                    SessionStatus::Queued => old.previous,
                    _ => None,
                };
            }
            let token = s.token;
            sessions.insert(id.clone(), s);
            (id.clone(), token)
        })
        .collect()
}

/// Drop launches that haven't started. Accounts whose client was still running
/// keep it.
pub fn cancel_queued(sessions: &mut HashMap<String, Session>) {
    let queued: Vec<String> = sessions.values().filter(|s| s.status == SessionStatus::Queued).map(|s| s.account_id.clone()).collect();
    for id in queued {
        if let Some(prev) = sessions.remove(&id).and_then(|s| s.previous) {
            sessions.insert(id, *prev);
        }
    }
}

fn is_transient(e: &AppError) -> bool {
    match e {
        AppError::Http(_) | AppError::RateLimited => true,
        AppError::Msg(m) => m.starts_with("Roblox returned HTTP 5"),
        _ => false,
    }
}

/// Settings that apply to a client once its process is known.
fn setup_client(st: &AppState, pid: u32, label: &str) {
    let settings = st.settings();
    if settings.low_priority {
        platform::set_low_priority(pid, true);
    }
    if settings.rename_windows || settings.minimize_clients {
        let title = format!("Roblox · {label}");
        tauri::async_runtime::spawn(async move {
            for _ in 0..40 {
                if settings.rename_windows && platform::set_window_title(pid, &title) && !settings.minimize_clients {
                    break;
                }
                if settings.minimize_clients && platform::minimize_window(pid) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(750)).await;
            }
        });
    }
}

/// Launch one account into a target. Launches are serialized so each new
/// Roblox process can be matched to the account that started it.
async fn launch_one(app: AppHandle, account_id: String, target: Target, target_label: String, token: u64, is_rejoin: bool) {
    let st = app.state::<AppState>();
    let _guard = st.launch_lock.lock().await;
    // Cancelled, closed, removed or replaced by a newer launch while waiting.
    let mut old_pid = None;
    if !update(&st, &account_id, token, |s| old_pid = s.pid) {
        emit_sessions(&app);
        return;
    }
    let settings = st.settings();
    let (cookie, meta) = match st.secret(&account_id) {
        Ok(x) => x,
        Err(AppError::Locked) if is_rejoin => {
            // Locked in the meantime: the watchdog picks it up after unlocking.
            update(&st, &account_id, token, |s| {
                s.schedule_rejoin(now_ms(), None);
            });
            emit_sessions(&app);
            return;
        }
        Err(e) => return launch_failed(&app, &account_id, token, &target, &target_label, is_rejoin, e),
    };
    let label = meta.label();

    // One client per account: close the old one first.
    if let Some(pid) = old_pid {
        count_play(&st, &account_id);
        kill_pid(pid);
        tokio::time::sleep(Duration::from_millis(800)).await;
    }

    if settings.multi_roblox {
        if let Err(e) = st.ensure_multi() {
            st.log(&app, "warn", e.to_string());
        }
        if settings.teleport_fix {
            if let Err(e) = st.set_teleport_fix(true) {
                st.log(&app, "warn", e.to_string());
            }
        }
    }
    if let Err(e) = st.apply_frame_cap() {
        st.log(&app, "warn", format!("Couldn't set the frame rate limit: {e}"));
    }

    let tracker = new_tracker();
    let mut sys = System::new();
    let before: HashSet<u32> = refresh(&mut sys).into_keys().collect();
    let going = update(&st, &account_id, token, |s| {
        s.status = SessionStatus::Launching;
        s.pid = None;
        s.previous = None;
        s.label = label.clone();
        s.target = target.clone();
        s.target_label = target_label.clone();
        s.message = None;
        s.last_in_game = None;
        s.location = None;
        s.memory_mb = None;
        s.next_rejoin_at = None;
        s.started_at = now_ms();
        s.before = before.clone();
        s.tracker = tracker.clone();
        if is_rejoin {
            s.restarts += 1;
        }
    });
    emit_sessions(&app);
    if !going {
        return;
    }

    let mut tries = 0;
    let ticket = loop {
        match st.rbx.auth_ticket(&cookie, target.place_id()).await {
            Ok(t) => break t,
            Err(e) if is_transient(&e) && tries < 2 => {
                tries += 1;
                tokio::time::sleep(Duration::from_secs(3 * tries)).await;
            }
            Err(e) => return launch_failed(&app, &account_id, token, &target, &target_label, is_rejoin, e),
        }
    };
    if !update(&st, &account_id, token, |_| {}) {
        return;
    }

    let uri = launch_uri(&ticket, &target, &tracker);
    if let Err(e) = open::that_detached(&uri) {
        let e = AppError::Msg(format!("Couldn't start Roblox. Is it installed? ({e})"));
        return launch_failed(&app, &account_id, token, &target, &target_label, is_rejoin, e);
    }
    st.log(&app, "info", format!("Launching {label} → {target_label}"));

    // Wait for the new client process to appear.
    let mut found = None;
    for _ in 0..90 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let claimed: HashSet<u32> = st.sessions.lock().unwrap().values().filter_map(|s| s.pid).collect();
        let fresh: Vec<u32> = refresh(&mut sys).into_keys().filter(|p| !before.contains(p) && !claimed.contains(p)).collect();
        found = find_client(&mut sys, &tracker, &fresh, true);
        if found.is_some() {
            break;
        }
    }

    let kept = update(&st, &account_id, token, |s| {
        s.pid = found;
        s.status = SessionStatus::Running;
        s.started_at = now_ms();
        s.counted_at = s.started_at;
        s.message = found.is_none().then(|| "Waiting for Roblox to open. It may be updating.".into());
    });
    if !kept {
        // Closed while it was starting.
        if let Some(pid) = found {
            kill_pid(pid);
        }
        emit_sessions(&app);
        return;
    }
    if let Some(pid) = found {
        setup_client(&st, pid, &label);
    }

    let _ = st.write(|d| {
        if let Ok(a) = d.account_mut(&account_id) {
            a.meta.last_launched = Some(now_ms());
            a.meta.needs_attention = false;
        }
        if let Some(p) = target.place_id() {
            d.touch_game(p);
        }
        d.push_history(HistoryEntry {
            at: now_ms(),
            account_id: account_id.clone(),
            account: label.clone(),
            target: Some(target.clone()),
            target_label: target_label.clone(),
            ok: true,
            message: if is_rejoin { "Auto-rejoin".into() } else { String::new() },
        });
        Ok(())
    });
    emit_sessions(&app);
    let _ = app.emit("data-changed", ());

    // Space launches out so Roblox isn't overwhelmed.
    let delay = settings.launch_delay_secs.clamp(2, 120) as u64;
    tokio::time::sleep(Duration::from_secs(delay)).await;
}

fn launch_failed(app: &AppHandle, id: &str, token: u64, target: &Target, target_label: &str, is_rejoin: bool, e: AppError) {
    let st = app.state::<AppState>();
    match e {
        AppError::SessionExpired => st.mark_expired(app, id),
        AppError::NeedsCheck => {
            let _ = st.write(|d| {
                d.account_mut(id)?.meta.needs_attention = true;
                Ok(())
            });
            let _ = app.emit("data-changed", ());
        }
        _ => {}
    }
    let msg = e.to_string();
    let mut label = String::new();
    // A dropped connection shouldn't end auto-rejoin for the night: try again.
    if is_rejoin && is_transient(&e) {
        let mut secs = 0;
        update(&st, id, token, |s| {
            label = s.label.clone();
            secs = s.schedule_rejoin(now_ms(), Some(msg.clone()));
        });
        if secs > 0 {
            st.log(app, "warn", format!("{label}: {msg} Trying again in {secs}s."));
        }
        return emit_sessions(app);
    }
    let mine = update(&st, id, token, |s| {
        label = s.label.clone();
        s.status = SessionStatus::Failed;
        s.pid = None;
        s.message = Some(msg.clone());
    });
    if mine {
        let _ = st.write(|d| {
            d.push_history(HistoryEntry {
                at: now_ms(),
                account_id: id.to_string(),
                account: label.clone(),
                target: Some(target.clone()),
                target_label: target_label.to_string(),
                ok: false,
                message: msg.clone(),
            });
            Ok(())
        });
        st.log(app, "error", format!("{label}: {msg}"));
        if is_rejoin {
            crate::extras::event(app, "Auto-rejoin stopped", &format!("{label}: {msg}"));
        }
    }
    emit_sessions(app);
}

/// Launch several accounts one after another in the background, then arrange
/// the windows if asked to.
pub fn launch_many(app: AppHandle, ids: Vec<String>, target: Target, target_label: String, tile: bool) -> Res<usize> {
    let st = app.state::<AppState>();
    let mut seen = HashSet::new();
    let items: Vec<(String, String)> = st.read(|d| {
        Ok(ids
            .iter()
            .filter(|id| seen.insert(id.to_string()))
            .filter_map(|id| d.account(id).ok().map(|a| (id.clone(), a.meta.label())))
            .collect())
    })?;
    let queued = queue(&st, &items, &target, &target_label);
    emit_sessions(&app);
    let n = items.len();
    tauri::async_runtime::spawn(async move {
        for (id, token) in queued {
            launch_one(app.clone(), id, target.clone(), target_label.clone(), token, false).await;
        }
        if tile {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let _ = platform::tile_windows(&window_pids(&app.state::<AppState>()));
        }
    });
    Ok(n)
}

/// Add uncounted play time for one account's client (or all of them) to the vault.
fn count_play(st: &AppState, only: &str) -> bool {
    if !st.unlocked() {
        return false;
    }
    let now = now_ms();
    let times: Vec<(String, Option<u64>, u64)> = st
        .sessions
        .lock()
        .unwrap()
        .values_mut()
        .filter(|s| s.status == SessionStatus::Running && s.pid.is_some() && (only.is_empty() || s.account_id == only))
        .map(|s| (s.account_id.clone(), s.target.place_id(), s.take_play_secs(now)))
        .filter(|t| t.2 > 0)
        .collect();
    save_play(st, &times)
}

fn save_play(st: &AppState, times: &[(String, Option<u64>, u64)]) -> bool {
    !times.is_empty()
        && st
            .write(|d| {
                for (id, place, secs) in times {
                    if let Ok(a) = d.account_mut(id) {
                        a.meta.play_secs += secs;
                    }
                    if let Some(g) = d.games.iter_mut().find(|g| Some(g.place_id) == *place) {
                        g.play_secs += secs;
                    }
                }
                Ok(())
            })
            .is_ok()
}

/// How long a launch may go without a client before Lowdy gives up on it.
const CLIENT_WAIT_MS: u64 = 5 * 60_000;

/// What the watchdog should do after looking at one session.
#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// The client is gone (or never came).
    Closed,
    Adopted(u32),
}

/// Compare a running session with the clients that exist. `candidate` finds a
/// client that belongs to this session and isn't claimed.
fn check_client(s: &mut Session, alive: &HashMap<u32, u64>, now: u64, installing: bool, candidate: impl FnOnce(&Session) -> Option<u32>) -> Step {
    if s.pid.is_some_and(|p| alive.contains_key(&p)) {
        return Step::Nothing;
    }
    let age = now.saturating_sub(s.started_at);
    // When Roblox updates itself, the first client hands over to an installer
    // and then to a new client, so a quick exit isn't a crash yet.
    let starting = if s.pid.is_none() { age < CLIENT_WAIT_MS } else { installing || age < 20_000 };
    if starting || s.pid.is_none() {
        if let Some(p) = candidate(s) {
            s.pid = Some(p);
            s.message = None;
            s.started_at = now;
            s.counted_at = now;
            return Step::Adopted(p);
        }
    }
    if starting {
        if s.pid.take().is_some() {
            s.memory_mb = None;
            s.message = Some("Waiting for Roblox to open. It may be updating.".into());
            // Wait a short while unless an update really is running.
            if !installing {
                s.started_at = now.saturating_sub(CLIENT_WAIT_MS - 20_000);
            }
        }
        return Step::Nothing;
    }
    s.memory_mb = None;
    Step::Closed
}

/// Background loop: detect closed clients, schedule rejoins, refresh presence.
pub fn start_watchdog(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut sys = System::new();
        let mut tick: u64 = 0;
        let mut last_presence: u64 = 0;
        let mut last_payload: Option<SessionsPayload> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            tick += 1;
            let st = app.state::<AppState>();
            let alive = refresh(&mut sys);
            *st.alive.lock().unwrap() = alive.clone();
            let installing = sys.processes().values().any(|p| platform::is_roblox_installer(&p.name().to_string_lossy()));
            let unlocked = st.unlocked();
            let settings = st.settings();
            let rejoin_flags = st.rejoin_flags();
            let now = now_ms();
            let mut to_rejoin: Vec<(String, Target, String, u64)> = Vec::new();
            let mut logs: Vec<(String, String)> = Vec::new();
            let mut adopted: Vec<(u32, String)> = Vec::new();
            let mut played: Vec<(String, Option<u64>, u64)> = Vec::new();

            {
                let mut sessions = st.sessions.lock().unwrap();
                let mut claimed: HashSet<u32> = sessions.values().filter_map(|s| s.pid).collect();
                // While another account is starting, a new client may be its.
                let guess = !sessions.values().any(|s| s.status == SessionStatus::Launching);
                for s in sessions.values_mut() {
                    match s.status {
                        SessionStatus::Running => {
                            let had_client = s.pid.is_some();
                            let step = check_client(s, &alive, now, installing, |s| {
                                let fresh: Vec<u32> = alive.keys().copied().filter(|p| !s.before.contains(p) && !claimed.contains(p)).collect();
                                find_client(&mut sys, &s.tracker, &fresh, guess)
                            });
                            match step {
                                Step::Nothing => {
                                    // Rounded and only now and then, so the list isn't redrawn all the time.
                                    if tick % 5 == 0 || s.memory_mb.is_none() {
                                        s.memory_mb = s.pid.and_then(|p| alive.get(&p)).map(|b| (b / 1_048_576).div_ceil(25) * 25);
                                    }
                                }
                                Step::Adopted(pid) => {
                                    claimed.insert(pid);
                                    adopted.push((pid, s.label.clone()));
                                }
                                Step::Closed => {
                                    if had_client {
                                        played.push((s.account_id.clone(), s.target.place_id(), s.take_play_secs(now)));
                                    }
                                    s.pid = None;
                                    s.status = SessionStatus::Exited;
                                    s.message = None;
                                    let wants = settings.auto_rejoin && *rejoin_flags.get(&s.account_id).unwrap_or(&false) && !s.user_closed;
                                    if wants {
                                        if had_client && now.saturating_sub(s.started_at) > 10 * 60_000 {
                                            s.restarts = 0;
                                        }
                                        let secs = s.schedule_rejoin(now, None);
                                        logs.push(("warn".into(), format!("{}'s client closed. Rejoining in {secs}s.", s.label)));
                                    } else if !had_client {
                                        s.status = SessionStatus::Failed;
                                        s.message = Some("Roblox never opened. Try launching it again.".into());
                                        logs.push(("error".into(), format!("{}: Roblox never opened.", s.label)));
                                    } else if !s.user_closed {
                                        logs.push(("info".into(), format!("{}'s client closed.", s.label)));
                                    }
                                }
                            }
                        }
                        SessionStatus::Queued => {
                            // Its old client closed while it waited.
                            if s.pid.is_some_and(|p| !alive.contains_key(&p)) {
                                s.pid = None;
                                s.previous = None;
                            }
                        }
                        SessionStatus::Rejoining => {
                            let wants = settings.auto_rejoin && *rejoin_flags.get(&s.account_id).unwrap_or(&false);
                            if !wants {
                                // Turned off while waiting.
                                s.close();
                            } else if unlocked && s.next_rejoin_at.map(|t| now >= t).unwrap_or(true) {
                                s.next_rejoin_at = None;
                                s.status = SessionStatus::Launching;
                                s.token = next_token();
                                let t = if s.restarts >= 2 { s.target.without_job() } else { s.target.clone() };
                                to_rejoin.push((s.account_id.clone(), t, s.target_label.clone(), s.token));
                            }
                        }
                        _ => {}
                    }
                }
            }
            for (lvl, msg) in logs {
                if lvl == "warn" {
                    crate::extras::event(&app, "Lowdy", &msg);
                }
                st.log(&app, &lvl, msg);
            }
            for (pid, label) in adopted {
                setup_client(&st, pid, &label);
            }
            // Every five minutes, so a long session isn't lost if Lowdy quits.
            let saved = save_play(&st, &played) | (tick % 150 == 0 && count_play(&st, ""));
            if saved {
                let _ = app.emit("data-changed", ());
            }
            for (id, t, label, token) in to_rejoin {
                tauri::async_runtime::spawn(launch_one(app.clone(), id, t, label, token, true));
            }

            if settings.rename_windows && tick % 5 == 0 {
                let running: Vec<(u32, String)> = st
                    .sessions
                    .lock()
                    .unwrap()
                    .values()
                    .filter_map(|s| s.pid.map(|p| (p, format!("Roblox · {}", s.label))))
                    .collect();
                for (pid, title) in running {
                    platform::set_window_title(pid, &title);
                }
            }

            let interval = settings.presence_interval_secs.clamp(20, 600) as u64 * 1000;
            if unlocked && now.saturating_sub(last_presence) >= interval {
                last_presence = now;
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    presence_sweep(app2).await;
                });
            }

            let p = payload(&st);
            if last_payload.as_ref() != Some(&p) {
                let _ = app.emit("sessions", p.clone());
                last_payload = Some(p);
            }
        }
    });
}

/// Refresh online status for every account, and restart auto-rejoin clients
/// that have been out of a game for too long (disconnected / kicked).
pub async fn presence_sweep(app: AppHandle) {
    let st = app.state::<AppState>();
    let settings = st.settings();
    let accounts: Vec<(String, u64, String, bool)> = match st.read(|d| {
        Ok(d.accounts
            .iter()
            .filter(|a| a.meta.user_id != 0)
            .map(|a| (a.meta.id.clone(), a.meta.user_id, a.cookie.clone(), a.meta.auto_rejoin))
            .collect())
    }) {
        Ok(a) => a,
        Err(_) => return,
    };
    if accounts.is_empty() {
        return;
    }
    let mut by_user: HashMap<u64, Presence> = HashMap::new();
    // Any signed-in account can ask. When one turns out to be expired, the next
    // one takes over, so one dead login doesn't blank everyone's status.
    let ids: Vec<u64> = accounts.iter().map(|a| a.1).collect();
    let mut askers = st.usable_cookies().into_iter();
    let mut asker = askers.next();
    for chunk in ids.chunks(50) {
        while let Some((id, cookie)) = &asker {
            match st.rbx.presence(cookie, chunk).await {
                Ok(list) => by_user.extend(list.into_iter().map(|p| (p.user_id, p))),
                Err(AppError::SessionExpired) => {
                    st.mark_expired(&app, id);
                    asker = askers.next();
                    continue;
                }
                Err(_) => {}
            }
            break;
        }
    }
    // Accounts with a live client: ask with their own session for full detail.
    let running: HashSet<String> = st
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|s| s.status == SessionStatus::Running)
        .map(|s| s.account_id.clone())
        .collect();
    // Only an account's own answer proves it left a game: others may see it as
    // offline because of its privacy settings.
    let mut sure: HashSet<u64> = HashSet::new();
    for (_, uid, cookie, _) in accounts.iter().filter(|a| running.contains(&a.0)) {
        if let Ok(mut list) = st.rbx.presence(cookie, &[*uid]).await {
            if let Some(p) = list.pop() {
                by_user.insert(*uid, p);
                sure.insert(*uid);
            }
        }
    }

    let now = now_ms();
    let mut kills: Vec<(u32, String, u32)> = Vec::new();
    {
        let mut pres = st.presence.lock().unwrap();
        let mut sessions = st.sessions.lock().unwrap();
        for (id, uid, _, auto) in &accounts {
            let Some(p) = by_user.get(uid) else { continue };
            pres.insert(id.clone(), p.clone());
            if let Some(s) = sessions.get_mut(id) {
                if s.status != SessionStatus::Running {
                    continue;
                }
                if p.user_presence_type == 2 {
                    s.last_in_game = Some(now);
                    s.location = p.last_location.clone().filter(|l| !l.is_empty());
                } else if settings.auto_rejoin
                    && settings.rejoin_on_disconnect
                    && *auto
                    && sure.contains(uid)
                    // Opened to the Roblox home screen, so not being in a game is fine.
                    && (s.target != Target::App || s.last_in_game.is_some())
                {
                    let since = s.last_in_game.unwrap_or(s.started_at);
                    let limit = settings.rejoin_after_minutes.max(1) as u64 * 60_000;
                    if now.saturating_sub(since) > limit && now.saturating_sub(s.started_at) > 90_000 {
                        if let Some(pid) = s.pid {
                            kills.push((pid, s.label.clone(), settings.rejoin_after_minutes));
                        }
                    }
                }
            }
        }
        let _ = app.emit("presence", pres.clone());
    }
    for (pid, label, mins) in kills {
        st.log(&app, "warn", format!("{label} hasn't been in a game for {mins} min. Restarting the client."));
        kill_pid(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, status: SessionStatus, pid: Option<u32>) -> Session {
        let mut s = Session::new(id.into(), id.into(), Target::App, "app".into(), status);
        s.pid = pid;
        s
    }

    #[test]
    fn cancelling_keeps_clients_that_were_running() {
        let mut m = HashMap::new();
        let mut q = session("a", SessionStatus::Queued, Some(7));
        q.previous = Some(Box::new(session("a", SessionStatus::Running, Some(7))));
        m.insert("a".to_string(), q);
        m.insert("b".to_string(), session("b", SessionStatus::Queued, None));
        m.insert("c".to_string(), session("c", SessionStatus::Running, Some(9)));
        cancel_queued(&mut m);
        assert_eq!(m["a"].status, SessionStatus::Running);
        assert_eq!(m["a"].pid, Some(7));
        assert!(!m.contains_key("b"));
        assert_eq!(m["c"].pid, Some(9));
    }

    #[test]
    fn closing_takes_the_launch_away() {
        let mut s = session("a", SessionStatus::Launching, None);
        let token = s.token;
        s.close();
        assert!(s.token != token && s.user_closed && s.status == SessionStatus::Exited);
    }

    #[test]
    fn rejoin_waits_longer_each_time() {
        let mut s = session("a", SessionStatus::Running, Some(1));
        assert_eq!(s.schedule_rejoin(0, None), 10);
        s.restarts = 3;
        assert_eq!(s.schedule_rejoin(1000, None), 80);
        assert_eq!(s.next_rejoin_at, Some(81_000));
        s.restarts = 50;
        assert_eq!(s.schedule_rejoin(0, None), 160);
    }

    #[test]
    fn notices_closed_clients_and_handovers() {
        let alive: HashMap<u32, u64> = [(2, 0)].into();
        let start = 10_000_000;
        let new = |pid| {
            let mut s = session("a", SessionStatus::Running, pid);
            s.started_at = start;
            s
        };
        // Still there.
        assert_eq!(check_client(&mut new(Some(2)), &alive, start + 1, false, |_| None), Step::Nothing);
        // Closed after a while, even though another new client exists.
        assert_eq!(check_client(&mut new(Some(1)), &alive, start + 60_000, false, |_| Some(2)), Step::Closed);
        // Swapped for a new process right after starting.
        assert_eq!(check_client(&mut new(Some(1)), &alive, start + 5_000, false, |_| Some(2)), Step::Adopted(2));
        // Quick exit with nothing to replace it: wait a little, then it's closed.
        let mut s = new(Some(1));
        assert_eq!(check_client(&mut s, &alive, start + 5_000, false, |_| None), Step::Nothing);
        assert_eq!(check_client(&mut s, &alive, start + 26_000, false, |_| None), Step::Closed);
        // Roblox is updating: wait for the client that follows.
        let mut s = new(Some(1));
        assert_eq!(check_client(&mut s, &alive, start + 30_000, true, |_| None), Step::Nothing);
        assert_eq!(check_client(&mut s, &alive, start + 120_000, true, |_| Some(2)), Step::Adopted(2));
        // Never opened.
        assert_eq!(check_client(&mut new(None), &alive, start + CLIENT_WAIT_MS + 1, false, |_| None), Step::Closed);
    }

    #[test]
    fn play_time_is_counted_once() {
        let mut s = session("a", SessionStatus::Running, Some(1));
        s.counted_at = 1_000;
        assert_eq!(s.take_play_secs(62_500), 61);
        assert_eq!(s.take_play_secs(62_900), 0);
        assert_eq!(s.take_play_secs(63_000), 1);
    }
}
