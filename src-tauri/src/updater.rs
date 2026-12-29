//! Auto-update. Lowdy checks GitHub Releases for a newer signed build a few
//! seconds after start and then every few hours. When one is found the UI shows
//! a banner. With "Install updates automatically" on, the update is installed
//! straight away as long as no Roblox client launched by Lowdy is busy, so
//! auto-rejoin is never interrupted mid-session.

use crate::error::{AppError, Res};
use crate::sessions::SessionStatus;
use crate::state::AppState;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const FIRST_CHECK: Duration = Duration::from_secs(8);
/// How often to look for a good moment to install an update that's waiting.
const RETRY_EVERY: Duration = Duration::from_secs(10 * 60);
/// Check GitHub again after this many of those (6 hours).
const CHECK_EVERY: u32 = 36;

#[derive(Default)]
pub struct UpdateState {
    pending: Mutex<Option<Update>>,
    installing: AtomicBool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current: String,
    pub notes: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    downloaded: u64,
    total: Option<u64>,
}

fn err(e: impl std::fmt::Display) -> AppError {
    AppError::Msg(format!("Update failed: {e}"))
}

fn busy(app: &AppHandle) -> bool {
    // A sign-in or browser window is open; closing it would lose the person's place.
    if app.webview_windows().len() > 1 {
        return true;
    }
    let st = app.state::<AppState>();
    let sessions = st.sessions.lock().unwrap();
    sessions.values().any(|s| {
        matches!(
            s.status,
            SessionStatus::Queued | SessionStatus::Launching | SessionStatus::Running | SessionStatus::Rejoining
        )
    })
}

/// Ask GitHub for a newer version. Emits `update-available` when there is one.
pub async fn check(app: &AppHandle) -> Res<Option<UpdateInfo>> {
    let update = app.updater().map_err(err)?.check().await.map_err(err)?;
    let Some(update) = update else { return Ok(None) };
    let info = UpdateInfo {
        version: update.version.clone(),
        current: update.current_version.clone(),
        notes: update.body.clone().filter(|b| !b.trim().is_empty()),
    };
    *app.state::<UpdateState>().pending.lock().unwrap() = Some(update);
    let _ = app.emit("update-available", &info);
    Ok(Some(info))
}

/// Download, install and restart. On Windows the installer closes Lowdy itself.
pub async fn install(app: &AppHandle) -> Res<()> {
    let us = app.state::<UpdateState>();
    if us.installing.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let pending = us.pending.lock().unwrap().take();
    let update = match pending {
        Some(u) => Some(u),
        None => app.updater().map_err(err)?.check().await.map_err(err)?,
    };
    let Some(update) = update else {
        us.installing.store(false, Ordering::SeqCst);
        return Err(AppError::Msg("Lowdy is already up to date.".into()));
    };

    let mut downloaded = 0u64;
    let handle = app.clone();
    let res = update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = handle.emit("update-progress", Progress { downloaded, total });
            },
            || {},
        )
        .await;
    if let Err(e) = res {
        us.installing.store(false, Ordering::SeqCst);
        return Err(err(e));
    }
    app.restart();
}

/// Background loop: check soon after start, then every few hours.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        let mut round = 0u32;
        loop {
            let first = round % CHECK_EVERY == 0;
            if first {
                let _ = check(&app).await;
            }
            let waiting = app.state::<UpdateState>().pending.lock().unwrap().is_some();
            // Right after a check it's fine to go ahead. Later, don't restart
            // Lowdy while someone is using it.
            let in_use = !first && app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false));
            if waiting && app.state::<AppState>().auto_update_on() && !busy(&app) && !in_use {
                let _ = install(&app).await;
            }
            round = round.wrapping_add(1);
            tokio::time::sleep(RETRY_EVERY).await;
        }
    });
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Res<Option<UpdateInfo>> {
    check(&app).await
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Res<()> {
    install(&app).await
}
