use crate::error::{now_ms, Res};
use crate::platform::{self, MultiInstance};
use crate::roblox::{Presence, Rbx};
use crate::sessions::Session;
use crate::vault::{AccountMeta, Settings, Vault, VaultData};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub at: u64,
    pub level: String,
    pub message: String,
}

pub struct AppState {
    pub vault: Mutex<Vault>,
    pub rbx: Rbx,
    pub sessions: Mutex<HashMap<String, Session>>,
    pub presence: Mutex<HashMap<String, Presence>>,
    pub logs: Mutex<VecDeque<LogLine>>,
    pub launch_lock: tokio::sync::Mutex<()>,
    pub multi: Mutex<Option<MultiInstance>>,
    pub minimize_to_tray: AtomicBool,
    pub auto_update: AtomicBool,
    pub cancel_queue: AtomicBool,
}

impl AppState {
    pub fn new(vault: Vault) -> Self {
        Self {
            vault: Mutex::new(vault),
            rbx: Rbx::new(),
            sessions: Mutex::new(HashMap::new()),
            presence: Mutex::new(HashMap::new()),
            logs: Mutex::new(VecDeque::new()),
            launch_lock: tokio::sync::Mutex::new(()),
            multi: Mutex::new(None),
            minimize_to_tray: AtomicBool::new(false),
            auto_update: AtomicBool::new(false),
            cancel_queue: AtomicBool::new(false),
        }
    }

    /// Read from the unlocked vault.
    pub fn read<T>(&self, f: impl FnOnce(&VaultData) -> Res<T>) -> Res<T> {
        let v = self.vault.lock().unwrap();
        f(v.data()?)
    }

    /// Change the unlocked vault and save it.
    pub fn write<T>(&self, f: impl FnOnce(&mut VaultData) -> Res<T>) -> Res<T> {
        let mut v = self.vault.lock().unwrap();
        let out = f(v.data_mut()?)?;
        v.save()?;
        Ok(out)
    }

    pub fn unlocked(&self) -> bool {
        self.vault.lock().unwrap().data.is_some()
    }

    pub fn settings(&self) -> Settings {
        self.read(|d| Ok(d.settings.clone())).unwrap_or_default()
    }

    pub fn secret(&self, id: &str) -> Res<(String, AccountMeta)> {
        self.read(|d| {
            let a = d.account(id)?;
            Ok((a.cookie.clone(), a.meta.clone()))
        })
    }

    /// A cookie from any account that isn't known to be expired.
    pub fn any_cookie(&self) -> Option<String> {
        self.read(|d| {
            Ok(d.accounts
                .iter()
                .filter(|a| a.meta.session_ok != Some(false))
                .map(|a| a.cookie.clone())
                .next())
        })
        .ok()
        .flatten()
    }

    pub fn ensure_multi(&self) -> Res<()> {
        let mut m = self.multi.lock().unwrap();
        if m.is_none() {
            *m = Some(platform::enable_multi_instance()?);
        }
        Ok(())
    }

    pub fn disable_multi(&self) {
        *self.multi.lock().unwrap() = None;
    }

    pub fn log(&self, app: &AppHandle, level: &str, message: impl Into<String>) {
        let line = LogLine { at: now_ms(), level: level.into(), message: message.into() };
        {
            let mut l = self.logs.lock().unwrap();
            l.push_front(line.clone());
            l.truncate(500);
        }
        let _ = app.emit("log", line);
    }

    pub fn mark_expired(&self, app: &AppHandle, id: &str) {
        let _ = self.write(|d| {
            d.account_mut(id)?.meta.session_ok = Some(false);
            Ok(())
        });
        let _ = app.emit("data-changed", ());
    }
}
