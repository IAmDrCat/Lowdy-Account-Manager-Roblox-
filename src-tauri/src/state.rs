use crate::bitwarden::FoundLogin;
use crate::error::{now_ms, AppError, Res};
use crate::platform::{self, MultiInstance};
use crate::roblox::{Presence, Rbx};
use crate::sessions::Session;
use crate::vault::{AccountMeta, Settings, Vault, VaultData};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// Roblox's shared cookie file, held open while the teleport fix is on.
    pub cookie_lock: Mutex<Option<std::fs::File>>,
    /// Running Roblox clients and their memory use, kept fresh by the watchdog.
    pub alive: Mutex<HashMap<u32, u64>>,
    /// Settings and auto-rejoin flags from the last time the vault was open, so
    /// clients are still looked after (and rejoined later) while it's locked.
    last_settings: Mutex<Settings>,
    last_rejoin: Mutex<HashMap<String, bool>>,
    /// Sessions Roblox replaced while the vault was locked: (old, new).
    pending_cookies: Mutex<Vec<(String, String)>>,
    /// Roblox logins read from Bitwarden, only while they're being imported.
    pub found_logins: Mutex<Vec<FoundLogin>>,
    /// Held during an imported login's sign-in, with when the last one started,
    /// so they go one at a time and spaced out.
    pub import_turn: tokio::sync::Mutex<Option<tokio::time::Instant>>,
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
            cookie_lock: Mutex::new(None),
            alive: Mutex::new(HashMap::new()),
            last_settings: Mutex::new(Settings::default()),
            last_rejoin: Mutex::new(HashMap::new()),
            pending_cookies: Mutex::new(Vec::new()),
            found_logins: Mutex::new(Vec::new()),
            import_turn: tokio::sync::Mutex::new(None),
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
        match self.read(|d| Ok(d.settings.clone())) {
            Ok(s) => {
                *self.last_settings.lock().unwrap() = s.clone();
                s
            }
            Err(_) => self.last_settings.lock().unwrap().clone(),
        }
    }

    /// Which accounts have auto-rejoin on.
    pub fn rejoin_flags(&self) -> HashMap<String, bool> {
        match self.read(|d| Ok(d.accounts.iter().map(|a| (a.meta.id.clone(), a.meta.auto_rejoin)).collect::<HashMap<_, _>>())) {
            Ok(f) => {
                *self.last_rejoin.lock().unwrap() = f.clone();
                f
            }
            Err(_) => self.last_rejoin.lock().unwrap().clone(),
        }
    }

    /// Lock the vault and drop everything read from it.
    pub fn lock(&self) {
        self.vault.lock().unwrap().lock();
        self.rbx.forget();
        self.presence.lock().unwrap().clear();
        self.found_logins.lock().unwrap().clear();
    }

    /// Roblox replaced a session: save the new one in place of the old.
    pub fn cookie_replaced(&self, old: &str, new: &str) {
        let swap = |d: &mut VaultData| {
            match d.accounts.iter_mut().find(|a| a.cookie == old) {
                Some(a) => {
                    a.cookie = new.to_string();
                    Ok(())
                }
                // Not a saved account (yet), so there's nothing to write.
                None => Err(AppError::Msg("no such session".into())),
            }
        };
        if let Err(AppError::Locked) = self.write(swap) {
            self.pending_cookies.lock().unwrap().push((old.into(), new.into()));
        }
    }

    /// Save sessions that were replaced while the vault was locked.
    pub fn apply_pending_cookies(&self) {
        let list = std::mem::take(&mut *self.pending_cookies.lock().unwrap());
        for (old, new) in list {
            self.cookie_replaced(&old, &new);
        }
    }

    pub fn auto_update_on(&self) -> bool {
        self.auto_update.load(Ordering::SeqCst)
    }

    pub fn secret(&self, id: &str) -> Res<(String, AccountMeta)> {
        self.read(|d| {
            let a = d.account(id)?;
            Ok((a.cookie.clone(), a.meta.clone()))
        })
    }

    /// (id, cookie) of every account that isn't known to be expired.
    pub fn usable_cookies(&self) -> Vec<(String, String)> {
        self.read(|d| Ok(d.accounts.iter().filter(|a| a.meta.session_ok != Some(false)).map(|a| (a.meta.id.clone(), a.cookie.clone())).collect()))
            .unwrap_or_default()
    }

    /// A cookie from any account that isn't known to be expired.
    pub fn any_cookie(&self) -> Option<String> {
        self.usable_cookies().into_iter().next().map(|c| c.1)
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

    /// Lock or release Roblox's shared cookie file.
    pub fn set_teleport_fix(&self, on: bool) -> Res<()> {
        let mut f = self.cookie_lock.lock().unwrap();
        if !on {
            *f = None;
        } else if f.is_none() {
            *f = Some(platform::lock_cookie_file()?);
        }
        Ok(())
    }

    /// Write the frame rate limit to Roblox's settings, or put back the cap
    /// Roblox had when the limit has been turned off.
    pub fn apply_frame_cap(&self) -> Res<()> {
        let s = self.settings();
        if s.fps_limit > 0 {
            let old = platform::set_frame_cap(s.fps_limit as i64)?;
            if s.fps_original.is_none() {
                self.write(|d| {
                    d.settings.fps_original = Some(old);
                    Ok(())
                })?;
            }
        } else if let Some(old) = s.fps_original {
            platform::set_frame_cap(old)?;
            self.write(|d| {
                d.settings.fps_original = None;
                Ok(())
            })?;
        }
        Ok(())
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
        let was_ok = self.write(|d| {
            let m = &mut d.account_mut(id)?.meta;
            let label = (m.session_ok != Some(false)).then(|| m.label());
            m.session_ok = Some(false);
            Ok(label)
        });
        if let Ok(Some(label)) = was_ok {
            crate::extras::event(app, "Session expired", &format!("{label} was signed out by Roblox. Log in to it again in Lowdy."));
        }
        let _ = app.emit("data-changed", ());
    }
}
