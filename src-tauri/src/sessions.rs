//! Launching clients, tracking which Roblox process belongs to which account,
//! and the watchdog that powers auto-rejoin.

use crate::error::{now_ms, AppError, Res};
use crate::launcher::{launch_uri, Target};
use crate::platform;
use crate::roblox::Presence;
use crate::state::AppState;
use crate::vault::HistoryEntry;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Duration;
use sysinfo::{Pid, ProcessesToUpdate, System};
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
    #[serde(skip)]
    pub user_closed: bool,
}

#[derive(Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionsPayload {
    pub sessions: Vec<Session>,
    pub untracked: usize,
}

pub fn roblox_pids(sys: &System) -> HashSet<u32> {
    sys.processes()
        .iter()
        .filter(|(_, p)| platform::is_roblox_process(&p.name().to_string_lossy()))
        .map(|(pid, _)| pid.as_u32())
        .collect()
}

fn fresh_pids() -> HashSet<u32> {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    roblox_pids(&sys)
}

pub fn kill_pid(pid: u32) -> bool {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    sys.process(Pid::from_u32(pid)).map(|p| p.kill()).unwrap_or(false)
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

pub fn payload(st: &AppState) -> SessionsPayload {
    let mut sessions: Vec<Session> = st.sessions.lock().unwrap().values().cloned().collect();
    sessions.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    let tracked: HashSet<u32> = sessions.iter().filter_map(|s| s.pid).collect();
    let untracked = fresh_pids().difference(&tracked).count();
    SessionsPayload { sessions, untracked }
}

pub fn emit_sessions(app: &AppHandle) {
    let st = app.state::<AppState>();
    let _ = app.emit("sessions", payload(&st));
}

fn set_session(st: &AppState, account_id: &str, f: impl FnOnce(&mut Session)) {
    if let Some(s) = st.sessions.lock().unwrap().get_mut(account_id) {
        f(s);
    }
}

/// Mark accounts as queued so the UI shows them immediately.
pub fn queue(st: &AppState, items: &[(String, String)], target: &Target, target_label: &str) {
    let mut sessions = st.sessions.lock().unwrap();
    for (id, label) in items {
        let restarts = sessions.get(id).map(|s| s.restarts).unwrap_or(0);
        let running_pid = sessions.get(id).and_then(|s| if s.status == SessionStatus::Running { s.pid } else { None });
        sessions.insert(
            id.clone(),
            Session {
                account_id: id.clone(),
                label: label.clone(),
                target: target.clone(),
                target_label: target_label.to_string(),
                pid: running_pid,
                status: SessionStatus::Queued,
                started_at: now_ms(),
                restarts,
                last_in_game: None,
                location: None,
                next_rejoin_at: None,
                message: None,
                user_closed: false,
            },
        );
    }
}

/// Launch one account into a target. Launches are serialized so each new
/// Roblox process can be matched to the account that started it.
pub async fn launch_one(app: AppHandle, account_id: String, target: Target, target_label: String, is_rejoin: bool) -> Res<()> {
    let st = app.state::<AppState>();
    let _guard = st.launch_lock.lock().await;
    if !is_rejoin && st.cancel_queue.load(Ordering::SeqCst) {
        st.sessions.lock().unwrap().remove(&account_id);
        emit_sessions(&app);
        return Ok(());
    }
    let settings = st.settings();
    let (cookie, meta) = st.secret(&account_id)?;
    let label = meta.label();

    // One client per account: close the old one first.
    let old_pid = st.sessions.lock().unwrap().get(&account_id).and_then(|s| s.pid);
    if let Some(pid) = old_pid {
        set_session(&st, &account_id, |s| s.user_closed = true);
        kill_pid(pid);
        tokio::time::sleep(Duration::from_millis(800)).await;
    }

    if settings.multi_roblox {
        if let Err(e) = st.ensure_multi() {
            st.log(&app, "warn", e.to_string());
        }
    }

    {
        let mut sessions = st.sessions.lock().unwrap();
        let entry = sessions.entry(account_id.clone()).or_insert_with(|| Session {
            account_id: account_id.clone(),
            label: label.clone(),
            target: target.clone(),
            target_label: target_label.clone(),
            pid: None,
            status: SessionStatus::Launching,
            started_at: now_ms(),
            restarts: 0,
            last_in_game: None,
            location: None,
            next_rejoin_at: None,
            message: None,
            user_closed: false,
        });
        entry.status = SessionStatus::Launching;
        entry.pid = None;
        entry.label = label.clone();
        entry.target = target.clone();
        entry.target_label = target_label.clone();
        entry.user_closed = false;
        entry.message = None;
        entry.last_in_game = None;
        if is_rejoin {
            entry.restarts += 1;
        }
    }
    emit_sessions(&app);

    let before = fresh_pids();
    let ticket = match st.rbx.auth_ticket(&cookie, target.place_id()).await {
        Ok(t) => t,
        Err(e) => {
            if matches!(e, AppError::SessionExpired) {
                st.mark_expired(&app, &account_id);
            }
            fail_session(&app, &st, &account_id, &label, &target, &target_label, &e.to_string());
            return Err(e);
        }
    };

    let uri = launch_uri(&ticket, &target);
    if let Err(e) = open::that_detached(&uri) {
        let msg = format!("Couldn't start Roblox. Is it installed? ({e})");
        fail_session(&app, &st, &account_id, &label, &target, &target_label, &msg);
        return Err(AppError::Msg(msg));
    }
    st.log(&app, "info", format!("Launching {label} → {target_label}"));

    // Wait for the new client process to appear.
    let claimed: HashSet<u32> = st.sessions.lock().unwrap().values().filter_map(|s| s.pid).collect();
    let mut found = None;
    for _ in 0..90 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = fresh_pids();
        if let Some(p) = now.difference(&before).filter(|p| !claimed.contains(p)).min() {
            found = Some(*p);
            break;
        }
    }

    set_session(&st, &account_id, |s| {
        s.pid = found;
        s.status = SessionStatus::Running;
        s.started_at = now_ms();
        s.message = if found.is_none() {
            Some("Started, but Lowdy couldn't find the client process. Auto-rejoin is off for this launch.".into())
        } else {
            None
        };
    });

    if let Some(pid) = found {
        if settings.low_priority {
            platform::set_low_priority(pid, true);
        }
        if settings.rename_windows {
            let title = format!("Roblox · {label}");
            tauri::async_runtime::spawn(async move {
                for _ in 0..40 {
                    if platform::set_window_title(pid, &title) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(750)).await;
                }
            });
        }
    }

    let _ = st.write(|d| {
        if let Ok(a) = d.account_mut(&account_id) {
            a.meta.last_launched = Some(now_ms());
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
    Ok(())
}

fn fail_session(app: &AppHandle, st: &AppState, id: &str, label: &str, target: &Target, target_label: &str, msg: &str) {
    set_session(st, id, |s| {
        s.status = SessionStatus::Failed;
        s.message = Some(msg.to_string());
    });
    let _ = st.write(|d| {
        d.push_history(HistoryEntry {
            at: now_ms(),
            account_id: id.to_string(),
            account: label.to_string(),
            target: Some(target.clone()),
            target_label: target_label.to_string(),
            ok: false,
            message: msg.to_string(),
        });
        Ok(())
    });
    st.log(app, "error", format!("{label}: {msg}"));
    emit_sessions(app);
}

/// Launch several accounts one after another in the background.
pub fn launch_many(app: AppHandle, ids: Vec<String>, target: Target, target_label: String) -> Res<usize> {
    let st = app.state::<AppState>();
    let items: Vec<(String, String)> = st.read(|d| {
        Ok(ids
            .iter()
            .filter_map(|id| d.account(id).ok().map(|a| (id.clone(), a.meta.label())))
            .collect())
    })?;
    st.cancel_queue.store(false, Ordering::SeqCst);
    queue(&st, &items, &target, &target_label);
    emit_sessions(&app);
    let n = items.len();
    tauri::async_runtime::spawn(async move {
        for (id, _) in items {
            let _ = launch_one(app.clone(), id, target.clone(), target_label.clone(), false).await;
        }
    });
    Ok(n)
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
            sys.refresh_processes(ProcessesToUpdate::All, true);
            let alive = roblox_pids(&sys);
            let unlocked = st.unlocked();
            let settings = st.settings();
            let rejoin_flags: HashMap<String, bool> = st
                .read(|d| Ok(d.accounts.iter().map(|a| (a.meta.id.clone(), a.meta.auto_rejoin)).collect()))
                .unwrap_or_default();
            let now = now_ms();
            let mut to_rejoin: Vec<(String, Target, String)> = Vec::new();
            let mut logs: Vec<(String, String)> = Vec::new();

            {
                let mut sessions = st.sessions.lock().unwrap();
                for s in sessions.values_mut() {
                    match s.status {
                        SessionStatus::Running => {
                            if let Some(pid) = s.pid {
                                if !alive.contains(&pid) {
                                    s.pid = None;
                                    s.status = SessionStatus::Exited;
                                    let wants = settings.auto_rejoin && *rejoin_flags.get(&s.account_id).unwrap_or(&false) && !s.user_closed;
                                    if wants {
                                        if now.saturating_sub(s.started_at) > 10 * 60_000 {
                                            s.restarts = 0;
                                        }
                                        let backoff = 10_000u64 * (1u64 << s.restarts.min(4));
                                        s.status = SessionStatus::Rejoining;
                                        s.next_rejoin_at = Some(now + backoff);
                                        logs.push(("warn".into(), format!("{}'s client closed. Rejoining in {}s.", s.label, backoff / 1000)));
                                    } else if !s.user_closed {
                                        logs.push(("info".into(), format!("{}'s client closed.", s.label)));
                                    }
                                }
                            }
                        }
                        SessionStatus::Rejoining => {
                            if unlocked && s.next_rejoin_at.map(|t| now >= t).unwrap_or(true) {
                                s.next_rejoin_at = None;
                                s.status = SessionStatus::Launching;
                                let t = if s.restarts >= 2 { s.target.without_job() } else { s.target.clone() };
                                to_rejoin.push((s.account_id.clone(), t, s.target_label.clone()));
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
            for (id, t, label) in to_rejoin {
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = launch_one(app2, id, t, label, true).await;
                });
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

            let tracked: HashSet<u32> = st.sessions.lock().unwrap().values().filter_map(|s| s.pid).collect();
            let mut sessions: Vec<Session> = st.sessions.lock().unwrap().values().cloned().collect();
            sessions.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
            let p = SessionsPayload { sessions, untracked: alive.difference(&tracked).count() };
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
    if let Some(cookie) = st.any_cookie() {
        let ids: Vec<u64> = accounts.iter().map(|a| a.1).collect();
        for chunk in ids.chunks(50) {
            if let Ok(list) = st.rbx.presence(&cookie, chunk).await {
                for p in list {
                    by_user.insert(p.user_id, p);
                }
            }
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
    for (id, uid, cookie, _) in accounts.iter().filter(|a| running.contains(&a.0)) {
        if let Ok(mut list) = st.rbx.presence(cookie, &[*uid]).await {
            if let Some(p) = list.pop() {
                by_user.insert(*uid, p);
            }
        } else {
            let _ = id;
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
                } else if settings.auto_rejoin && settings.rejoin_on_disconnect && *auto {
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
