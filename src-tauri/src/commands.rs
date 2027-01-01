use crate::bitwarden::{self, FoundLogin};
use crate::error::{fail, now_ms, AppError, Res};
use crate::launcher::{self, Target};
use crate::passkey;
use crate::platform;
use crate::roblox::{AuthUser, GameDetails, Presence, ServerPage};
use crate::sessions::{self, SessionStatus, SessionsPayload};
use crate::state::{AppState, LogLine};
use crate::extras;
use crate::vault::{self, Account, AccountMeta, Folder, Game, HistoryEntry, Preset, Settings, VaultData, VaultStatus};
use futures::stream::{self, StreamExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::webview::Cookie;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;

type St<'a> = State<'a, AppState>;

async fn blocking<T: Send + 'static>(app: &AppHandle, f: impl FnOnce(&AppState) -> Res<T> + Send + 'static) -> Res<T> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        f(&st)
    })
    .await
    .map_err(|e| AppError::Msg(e.to_string()))?
}

fn changed(app: &AppHandle) {
    let _ = app.emit("data-changed", ());
}

fn apply_runtime_settings(st: &AppState, s: &Settings) {
    st.minimize_to_tray.store(s.minimize_to_tray, Ordering::SeqCst);
    st.auto_update.store(s.auto_update, Ordering::SeqCst);
    if s.multi_roblox {
        let _ = st.ensure_multi();
    } else {
        st.disable_multi();
    }
    // Turning it on waits for the next launch if Roblox is using the file now.
    let _ = st.set_teleport_fix(s.multi_roblox && s.teleport_fix);
    // A development build shouldn't add itself to Windows startup.
    if !cfg!(debug_assertions) {
        let _ = platform::set_autostart(s.start_with_windows);
    }
}

// ================================================================== vault

#[tauri::command]
pub fn vault_status(st: St) -> VaultStatus {
    st.vault.lock().unwrap().status()
}

#[tauri::command]
pub async fn vault_create(app: AppHandle, password: Option<String>) -> Res<VaultStatus> {
    blocking(&app, move |st| {
        let mut v = st.vault.lock().unwrap();
        v.create(password.as_deref())?;
        let s = v.data()?.settings.clone();
        drop(v);
        apply_runtime_settings(st, &s);
        Ok(st.vault.lock().unwrap().status())
    })
    .await
}

#[tauri::command]
pub async fn vault_unlock(app: AppHandle, password: Option<String>) -> Res<VaultStatus> {
    let status = blocking(&app, move |st| {
        let mut v = st.vault.lock().unwrap();
        v.unlock(password.as_deref())?;
        let s = v.data()?.settings.clone();
        drop(v);
        apply_runtime_settings(st, &s);
        st.apply_pending_cookies();
        Ok(st.vault.lock().unwrap().status())
    })
    .await?;
    sweep_login_profiles(&app);
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move { sessions::presence_sweep(app2).await });
    Ok(status)
}

/// Delete the vault and start fresh. Used when a Windows-account vault can't be
/// decrypted on this PC (DPAPI failure) and there's no backup to restore.
#[tauri::command]
pub fn reset_vault(app: AppHandle, st: St) -> Res<VaultStatus> {
    let mut v = st.vault.lock().unwrap();
    v.reset()?;
    let status = v.status();
    drop(v);
    st.lock();
    st.sessions.lock().unwrap().clear();
    // Signed-in browser profiles belong to the accounts that were just deleted.
    if let Ok(dir) = app.path().app_data_dir() {
        close_browsers(&app, |_| true);
        remove_dir_soon(dir.join("browser"));
    }
    st.log(&app, "info", "Vault reset. Starting fresh.");
    Ok(status)
}

#[tauri::command]
pub fn vault_lock(app: AppHandle, st: St) -> VaultStatus {
    st.lock();
    st.log(&app, "info", "Vault locked.");
    st.vault.lock().unwrap().status()
}

#[tauri::command]
pub async fn vault_change_password(app: AppHandle, current: Option<String>, new_password: Option<String>) -> Res<VaultStatus> {
    blocking(&app, move |st| {
        let mut v = st.vault.lock().unwrap();
        if !v.verify_password(current.as_deref().unwrap_or(""))? {
            return fail("Your current master password is wrong.");
        }
        v.change_password(new_password.as_deref())?;
        Ok(v.status())
    })
    .await
}

// ================================================================== snapshot

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    accounts: Vec<AccountMeta>,
    folders: Vec<Folder>,
    games: Vec<Game>,
    settings: Settings,
    history: Vec<HistoryEntry>,
    logs: Vec<LogLine>,
    sessions: SessionsPayload,
    presence: HashMap<String, Presence>,
    presets: Vec<Preset>,
    version: String,
}

#[tauri::command]
pub fn get_snapshot(app: AppHandle, st: St) -> Res<Snapshot> {
    let (accounts, folders, games, settings, history, presets) = st.read(|d: &VaultData| {
        let mut accounts: Vec<AccountMeta> = d.accounts.iter().map(|a| a.meta.clone()).collect();
        accounts.sort_by_key(|a| a.order);
        Ok((accounts, d.folders.clone(), d.games.clone(), d.settings.clone(), d.history.clone(), d.presets.clone()))
    })?;
    Ok(Snapshot {
        accounts,
        folders,
        games,
        settings,
        history,
        logs: st.logs.lock().unwrap().iter().cloned().collect(),
        sessions: sessions::payload(&st),
        presence: st.presence.lock().unwrap().clone(),
        presets,
        version: app.package_info().version.to_string(),
    })
}

// ================================================================== accounts

fn clean_cookie(raw: &str) -> String {
    let s = raw.trim().trim_matches(|c| c == '"' || c == '\'' || c == ';').trim();
    let s = s.strip_prefix(".ROBLOSECURITY=").unwrap_or(s);
    s.split(';').next().unwrap_or("").trim().to_string()
}

#[derive(Default)]
struct Extras {
    alias: String,
    notes: String,
    folder_name: Option<String>,
}

fn browser_label(id: &str) -> String {
    format!("browser-{}", id.replace('-', ""))
}

fn close_browsers(app: &AppHandle, which: impl Fn(&str) -> bool) {
    for (label, w) in app.webview_windows() {
        if label.starts_with("browser-") && which(&label) {
            let _ = w.close();
        }
    }
}

/// Delete a browser profile once its window has let go of the files.
fn remove_dir_soon(dir: std::path::PathBuf) {
    tauri::async_runtime::spawn(async move {
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                return;
            }
        }
    });
}

/// Folder of an account's browser profile, inside `browser`. Once the person has
/// signed in to Roblox in a Lowdy window, that window's own profile is used.
fn profile_name(meta: &AccountMeta) -> String {
    meta.browser_dir.clone().filter(|d| is_login_profile(d)).unwrap_or_else(|| meta.id.clone())
}

/// Backups can carry this name in from elsewhere, so only accept our own shape.
fn is_login_profile(name: &str) -> bool {
    name.strip_prefix("login-").is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Keep the profile of a finished sign-in as the account's browser. Roblox signs
/// some requests with a key that stays in the browser that logged in, so a
/// session copied into another profile doesn't work everywhere.
fn keep_profile(app: &AppHandle, user_id: u64, name: String) -> Res<()> {
    let old = app.state::<AppState>().write(|d| {
        let a = d.accounts.iter_mut().find(|a| a.meta.user_id == user_id);
        Ok(a.map(|a| {
            let old = profile_name(&a.meta);
            a.meta.browser_dir = Some(name);
            (browser_label(&a.meta.id), old)
        }))
    })?;
    if let Some((label, old)) = old {
        // A window still open on the old profile would show the old sign-in.
        close_browsers(app, |l| l.starts_with(&label));
        remove_dir_soon(app.path().app_data_dir()?.join("browser").join(old));
    }
    Ok(())
}

/// Delete sign-in profiles no account uses, such as from a sign-in that was
/// never finished.
fn sweep_login_profiles(app: &AppHandle) {
    if app.webview_windows().keys().any(|l| l.starts_with("login-")) {
        return;
    }
    let Ok(used) = app.state::<AppState>().read(|d| Ok(d.accounts.iter().filter_map(|a| a.meta.browser_dir.clone()).collect::<Vec<_>>())) else { return };
    let Ok(dir) = app.path().app_data_dir() else { return };
    for e in std::fs::read_dir(dir.join("browser")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if is_login_profile(&name) && !used.contains(&name) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Insert or update an account by Roblox user id. Returns (meta, was_new).
fn upsert(st: &AppState, cookie: &str, user: &AuthUser, extras: Extras) -> Res<(AccountMeta, bool)> {
    st.write(|d| {
        let folder_id = match extras.folder_name.filter(|f| !f.trim().is_empty() && f != "Default") {
            Some(name) => Some(match d.folders.iter().find(|f| f.name.eq_ignore_ascii_case(&name)) {
                Some(f) => f.id.clone(),
                None => {
                    let f = Folder {
                        id: uuid::Uuid::new_v4().to_string(),
                        name,
                        color: "#7c5cff".into(),
                        order: d.folders.len() as i64,
                    };
                    let id = f.id.clone();
                    d.folders.push(f);
                    id
                }
            }),
            None => None,
        };
        if let Some(a) = d.accounts.iter_mut().find(|a| a.meta.user_id == user.id) {
            a.cookie = cookie.to_string();
            a.meta.username = user.name.clone();
            a.meta.display_name = user.display_name.clone();
            a.meta.session_ok = Some(true);
            a.meta.needs_attention = false;
            a.meta.login_at = Some(now_ms());
            a.meta.last_checked = Some(now_ms());
            return Ok((a.meta.clone(), false));
        }
        let order = d.accounts.iter().map(|a| a.meta.order).max().unwrap_or(0) + 1;
        let meta = AccountMeta {
            id: uuid::Uuid::new_v4().to_string(),
            user_id: user.id,
            username: user.name.clone(),
            display_name: user.display_name.clone(),
            alias: extras.alias,
            notes: extras.notes,
            folder: folder_id,
            added_at: now_ms(),
            last_checked: Some(now_ms()),
            login_at: Some(now_ms()),
            session_ok: Some(true),
            order,
            ..Default::default()
        };
        d.accounts.push(Account { meta: meta.clone(), cookie: cookie.to_string(), login: None, totp_secret: None });
        Ok((meta, true))
    })
}

/// Best-effort: fill in Robux, Premium and avatar for one account.
async fn enrich(st: &AppState, id: &str) {
    let Ok((_, meta)) = st.secret(id) else { return };
    let avatar = st.rbx.headshots(&[meta.user_id]).await.ok().and_then(|m| m.get(&meta.user_id).cloned());
    enrich_app(None, st, id, avatar).await
}

/// Refresh Robux / Premium / avatar. When an `AppHandle` is given, a large
/// Robux change fires a notification.
async fn enrich_app(app: Option<&AppHandle>, st: &AppState, id: &str, avatar: Option<String>) {
    let Ok((cookie, meta)) = st.secret(id) else { return };
    let robux = st.rbx.robux(&cookie, meta.user_id).await.ok();
    let premium = st.rbx.premium(&cookie, meta.user_id).await.ok();
    let alert = st.write(|d| {
        let a = d.account_mut(id)?;
        let mut delta = None;
        if let Some(r) = robux {
            let prev = a.meta.robux;
            a.meta.robux = Some(r);
            let last = a.meta.robux_history.last().map(|p| p[1]);
            if last != Some(r) {
                a.meta.robux_history.push([now_ms() as i64, r]);
                if a.meta.robux_history.len() > 200 {
                    let drop = a.meta.robux_history.len() - 200;
                    a.meta.robux_history.drain(0..drop);
                }
            }
            if let Some(p) = prev {
                let d = r - p;
                if d.abs() >= 100 {
                    delta = Some((a.meta.label(), d, r));
                }
            }
        }
        if premium.is_some() {
            a.meta.premium = premium;
        }
        if avatar.is_some() {
            a.meta.avatar_url = avatar;
        }
        Ok(delta)
    })
    .unwrap_or(None);

    if let (Some(app), Some((label, d, total))) = (app, alert) {
        let sign = if d > 0 { "+" } else { "" };
        extras::event(app, "Robux changed", &format!("{label}: {sign}{d} R$ (now {total})"));
    }
}

async fn add_by_cookie(app: &AppHandle, cookie: &str, extras: Extras) -> Res<(AccountMeta, bool)> {
    let st = app.state::<AppState>();
    let cookie = clean_cookie(cookie);
    if cookie.len() < 100 {
        return fail("That doesn't look like a .ROBLOSECURITY cookie.");
    }
    let user = st.rbx.authenticated(&cookie).await?;
    let (meta, added) = upsert(&st, &st.rbx.current(&cookie), &user, extras)?;
    enrich(&st, &meta.id).await;
    let meta = st.read(|d| Ok(d.account(&meta.id)?.meta.clone()))?;
    st.log(app, "info", format!("{} {}.", if added { "Added" } else { "Updated login for" }, meta.username));
    Ok((meta, added))
}

#[tauri::command]
pub async fn add_account_cookie(app: AppHandle, cookie: String) -> Res<AccountMeta> {
    let (meta, _) = add_by_cookie(&app, &cookie, Extras::default()).await?;
    changed(&app);
    Ok(meta)
}

/// Save credentials on an account by Roblox user id (vault-only).
fn store_creds(st: &AppState, user_id: u64, creds: Option<crate::vault::LoginCreds>) -> Res<()> {
    st.write(|d| {
        if let Some(a) = d.accounts.iter_mut().find(|a| a.meta.user_id == user_id) {
            a.meta.has_login = creds.is_some();
            a.login = creds;
        }
        Ok(())
    })
}

/// Open a private Roblox login window and wait for a sign-in to complete,
/// then capture the resulting session. When `prefill` is given, the username
/// and password are typed into the form and submitted, after which the person
/// finishes anything Roblox asks for — a 2-step code or the human-check
/// captcha. Lowdy only reads the cookie once Roblox itself has signed in.
/// Poll the login window's cookie jar until the person has signed in.
async fn wait_for_cookie(app: &AppHandle, label: &str) -> Res<String> {
    let site: tauri::Url = "https://www.roblox.com".parse().unwrap();
    let deadline = now_ms() + 20 * 60_000;
    loop {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let Some(win) = app.get_webview_window(label) else {
            return fail("Login window was closed.");
        };
        if now_ms() > deadline {
            let _ = win.close();
            return fail("Login timed out.");
        }
        let w2 = win.clone();
        let site2 = site.clone();
        // Reading cookies may block, so do it off the async runtime.
        let found = tauri::async_runtime::spawn_blocking(move || {
            w2.cookies_for_url(site2)
                .ok()
                .and_then(|cs| cs.into_iter().find(|c| c.name() == ".ROBLOSECURITY").map(|c| c.value().to_string()))
        })
        .await
        .ok()
        .flatten();
        if let Some(cookie) = found.filter(|c| c.len() > 50) {
            return Ok(cookie);
        }
    }
}

/// Open a Roblox sign-in window that supports every login method the real site
/// offers — password, email/2-step codes, authenticator, and **security keys,
/// passkeys and the phone-QR (WebAuthn) sign-in**. The person completes it by
/// hand (tapping their key or approving on their phone); Lowdy only reads the
/// resulting session cookie once Roblox has signed them in.
///
/// Each sign-in gets its own browser profile, isolated from other accounts.
/// Returns the session and the profile's name, for `keep_profile`.
async fn capture_login(app: &AppHandle, prefill: Option<(String, String)>) -> Res<(String, String)> {
    let win = LoginWindow::open(app, "Sign in to Roblox · Lowdy", prefill, None)?;
    let result = wait_for_cookie(app, &win.label).await;
    if result.is_ok() {
        // Let the page finish signing in before its window goes.
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let profile = win.close(app, result.is_ok());
    Ok((result?, profile))
}

/// A Roblox sign-in window with its own browser profile.
struct LoginWindow {
    label: String,
    profile: String,
}

/// Roblox itself, plus the two services its login page can sign in with.
fn allowed_at_login(u: &tauri::Url) -> bool {
    let host = u.host_str().unwrap_or("");
    u.scheme() == "about" || (u.scheme() == "https" && (host == "roblox.com" || host.ends_with(".roblox.com") || host == "accounts.google.com" || host == "appleid.apple.com"))
}

impl LoginWindow {
    /// `script` runs on every page the window loads.
    fn open(app: &AppHandle, title: &str, prefill: Option<(String, String)>, script: Option<&str>) -> Res<Self> {
        if !app.state::<AppState>().unlocked() {
            return Err(AppError::Locked);
        }
        let label = format!("login-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let profile = format!("login-{}", uuid::Uuid::new_v4().simple());
        let dir = app.path().app_data_dir()?.join("browser").join(&profile);
        let _ = std::fs::create_dir_all(&dir);
        let url: tauri::Url = "https://www.roblox.com/login".parse().unwrap();
        let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
            .title(title)
            .inner_size(560.0, 880.0)
            .center()
            .data_directory(dir)
            // WebAuthn security-key / passkey / phone-QR flows are handled by the
            // OS and don't navigate away.
            .on_navigation(allowed_at_login)
            .initialization_script(passkey::ALGORITHMS_JS);
        if let Some(js) = script {
            builder = builder.initialization_script(js);
        }
        let win = builder.build()?;

        // Pre-fill the username/password form when we have them (an empty password
        // fills only the username and doesn't submit), then leave every
        // verification step (2FA, security key, passkey, QR, captcha) to the person.
        if let Some((user, pass)) = prefill {
            let u = serde_json::to_string(&user).unwrap_or_default();
            let p = serde_json::to_string(&pass).unwrap_or_default();
            let js = format!(
                r#"(function(){{var U={u},P={p},n=0;var t=setInterval(function(){{
              var u=document.querySelector('#login-username'),p=document.querySelector('#login-password'),b=document.querySelector('#login-button');
              if(u&&p){{var set=Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype,'value').set;
                set.call(u,U);u.dispatchEvent(new Event('input',{{bubbles:true}}));
                set.call(p,P);p.dispatchEvent(new Event('input',{{bubbles:true}}));
                clearInterval(t);if(P)setTimeout(function(){{if(b&&!b.disabled)b.click();}},150);}}
              if(++n>40)clearInterval(t);}},400);}})();"#
            );
            let _ = win.eval(&js);
        }

        Ok(Self { label, profile })
    }

    /// Close the window and return its profile's name. Without `keep`, the
    /// profile is deleted.
    fn close(self, app: &AppHandle, keep: bool) -> String {
        if let Some(w) = app.get_webview_window(&self.label) {
            let _ = w.close();
        }
        if !keep {
            if let Ok(dir) = app.path().app_data_dir() {
                remove_dir_soon(dir.join("browser").join(&self.profile));
            }
        }
        self.profile
    }
}

#[tauri::command]
pub async fn add_account_browser(app: AppHandle) -> Res<AccountMeta> {
    let (cookie, profile) = capture_login(&app, None).await?;
    let (meta, _) = add_by_cookie(&app, &cookie, Extras::default()).await?;
    keep_profile(&app, meta.user_id, profile)?;
    changed(&app);
    Ok(meta)
}

/// Add an account with a username and password. Credentials go only to
/// Roblox's own login endpoint. On a straight sign-in the session is saved
/// directly; if Roblox requires 2-step verification or a human-check captcha,
/// a Roblox login window opens pre-filled so the person completes that step.
/// With `remember`, the credentials are kept in the encrypted vault so Lowdy
/// can sign in again when the cookie later expires.
#[tauri::command]
pub async fn add_account_login(app: AppHandle, username: String, password: String, remember: bool) -> Res<AccountMeta> {
    let st = app.state::<AppState>();
    if !st.unlocked() {
        return Err(AppError::Locked);
    }
    let username = username.trim().to_string();
    if username.is_empty() || password.is_empty() {
        return fail("Enter both a username and a password.");
    }
    let (user, meta, added) = password_sign_in(&app, &username, &password).await?;
    store_creds(&st, user.id, remember.then_some(vault::LoginCreds { username, password }))?;
    enrich(&st, &meta.id).await;
    let meta = st.read(|d| Ok(d.account(&meta.id)?.meta.clone()))?;
    st.log(&app, "info", format!("{} {} via password.", if added { "Added" } else { "Signed in" }, meta.username));
    changed(&app);
    Ok(meta)
}

/// Sign in with a username and password and save the session. The last value
/// says whether the account is new to Lowdy.
async fn password_sign_in(app: &AppHandle, username: &str, password: &str) -> Res<(AuthUser, AccountMeta, bool)> {
    let st = app.state::<AppState>();
    // Fast path: Roblox signs us straight in with no challenge.
    let (cookie, profile) = match st.rbx.login(username, password).await? {
        Some(c) => (c, None),
        None => {
            // 2-step or captcha: let the person finish in a real Roblox window.
            st.log(app, "info", format!("Roblox needs a verification step for {username}. Finish it in the window that opened."));
            let (cookie, profile) = capture_login(app, Some((username.to_string(), password.to_string()))).await?;
            (cookie, Some(profile))
        }
    };
    let user = st.rbx.authenticated(&cookie).await?;
    let (meta, added) = upsert(&st, &st.rbx.current(&cookie), &user, Extras::default())?;
    if let Some(p) = profile {
        keep_profile(app, user.id, p)?;
    }
    Ok((user, meta, added))
}

/// Re-sign-in an account that has saved credentials (e.g. after its cookie
/// expired). Falls back to a pre-filled Roblox window if a challenge appears.
#[tauri::command]
pub async fn relogin_account(app: AppHandle, id: String) -> Res<()> {
    let st = app.state::<AppState>();
    let creds = st.read(|d| Ok(d.account(&id)?.login.clone()))?;
    let Some(creds) = creds else {
        return fail("This account has no saved password. Use \"Log in again\" to sign in through Roblox.");
    };
    let (cookie, profile) = match st.rbx.login(&creds.username, &creds.password).await? {
        Some(c) => (c, None),
        None => {
            let (cookie, profile) = capture_login(&app, Some((creds.username.clone(), creds.password.clone()))).await?;
            (cookie, Some(profile))
        }
    };
    let user = st.rbx.authenticated(&cookie).await?;
    let expected = st.read(|d| Ok(d.account(&id)?.meta.clone()))?;
    if user.id != expected.user_id {
        return fail(format!("You signed in as {}, not {}. Nothing was changed.", user.name, expected.username));
    }
    upsert(&st, &st.rbx.current(&cookie), &user, Extras::default())?;
    if let Some(p) = profile {
        keep_profile(&app, user.id, p)?;
    }
    enrich(&st, &id).await;
    st.log(&app, "info", format!("Signed {} back in.", user.name));
    changed(&app);
    Ok(())
}

// ================================================================== passkeys

/// Lowdy's own window, so the Windows Hello prompt opens on top of it.
fn main_hwnd(app: &AppHandle) -> isize {
    #[cfg(windows)]
    if let Some(h) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()) {
        return h.0 as isize;
    }
    let _ = app;
    0
}

/// Run a Windows passkey prompt off the async runtime; it blocks until the
/// person answers it.
async fn passkey_prompt<T: Send + 'static>(app: &AppHandle, f: impl FnOnce(isize) -> Res<T> + Send + 'static) -> Res<T> {
    let hwnd = main_hwnd(app);
    tauri::async_runtime::spawn_blocking(move || f(hwnd)).await.map_err(|e| AppError::Msg(e.to_string()))?
}

fn remember_passkey(st: &AppState, id: &str, passkey_id: String) -> Res<()> {
    st.write(|d| {
        d.account_mut(id)?.meta.passkey_id = Some(passkey_id);
        Ok(())
    })
}

/// Create a passkey for an account in the Windows passkey manager. When Roblox
/// wants the person to confirm it's them first, a Roblox window opens for them to
/// sign in, and the passkey is added with that sign-in.
#[tauri::command]
pub async fn save_passkey(app: AppHandle, id: String) -> Res<()> {
    let st = app.state::<AppState>();
    let (cookie, meta) = st.secret(&id)?;
    let passkey_id = match create_passkey(&app, &cookie, meta.passkey_id.as_deref()).await? {
        Some(k) => k,
        None => {
            st.log(&app, "info", format!("Roblox wants to check it's you before adding a passkey to {}. Add it in the window that opened.", meta.username));
            create_passkey_in_window(&app, &id).await?
        }
    };
    remember_passkey(&st, &id, passkey_id)?;
    st.log(&app, "info", format!("Saved a Windows passkey for {}.", meta.username));
    changed(&app);
    Ok(())
}

/// Returns the new passkey's id, or `None` when Roblox asks for a check that
/// only the person can complete.
async fn create_passkey(app: &AppHandle, cookie: &str, old: Option<&str>) -> Res<Option<String>> {
    let st = app.state::<AppState>();
    let Some(start) = st.rbx.passkey_create_start(cookie).await? else {
        return Ok(None);
    };
    let mut req = passkey::parse_create(&start.options)?;
    // Saving again is how a passkey that doesn't work gets replaced: Windows
    // swaps it for the new one, unless it's told to refuse.
    if let Some(old) = old.and_then(|k| passkey::unb64(k).ok()) {
        req.exclude.retain(|k| *k != old);
    }
    let client = passkey::client_data("webauthn.create", &req.challenge);
    let client2 = client.clone();
    let made = passkey_prompt(app, move |hwnd| passkey::create(hwnd, &req, &client2)).await?;
    let response = passkey::create_response(&made, &client);
    let result = st.rbx.passkey_create_finish(cookie, &start.session_id, "Windows Lowdy", &response).await;
    if matches!(result, Ok(true)) {
        return Ok(Some(passkey::b64(&made.id)));
    }
    // A dropped connection can hide a yes, so ask before undoing anything.
    if result.is_err() {
        let ids = st.rbx.passkey_ids(cookie).await.unwrap_or_default();
        if ids.iter().any(|k| passkey::unb64(k).is_ok_and(|k| k == made.id)) {
            return Ok(Some(passkey::b64(&made.id)));
        }
    }
    // Roblox didn't take it, so don't leave a passkey in Windows that can't sign in.
    if !passkey::delete(&made.id) {
        st.log(app, "warn", "Roblox didn't accept the new passkey, but Windows still lists it. You can delete it in Windows Settings > Accounts > Passkeys.");
    }
    result.map(|_| None)
}

/// Lets the person add the passkey on Roblox's settings page, in the account's
/// own browser. Only asks for a new sign-in if that browser can't be signed in.
async fn create_passkey_in_window(app: &AppHandle, id: &str) -> Res<String> {
    let st = app.state::<AppState>();
    let (cookie, meta) = st.secret(id)?;
    let before = st.rbx.passkey_ids(&cookie).await?;
    let label = format!("{}-passkey", browser_label(id));
    let script = passkey::windows_only_js(meta.passkey_id.as_deref());
    account_window(app, &label, PASSKEY_TITLE, &meta, Some(&script))?;
    if let Some((session, _)) = sign_window_in(app, &label, &meta, st.rbx.current(&cookie)).await {
        let result = add_passkey_on_page(app, &label, &meta, session, &before).await;
        close_browsers(app, |l| l == label);
        return result;
    }
    if app.get_webview_window(&label).is_none() {
        return fail("The window was closed before a passkey was added.");
    }
    close_browsers(app, |l| l == label);

    let creds = st.read(|d| Ok(d.account(id)?.login.clone()))?;
    let prefill = creds.map(|c| (c.username, c.password)).unwrap_or_else(|| (meta.username.clone(), String::new()));
    let title = format!("Sign in as {} to save a passkey · Lowdy", meta.username);
    let win = LoginWindow::open(app, &title, Some(prefill), Some(&script))?;
    let mut signed_in = false;
    let result = passkey_after_login(app, &win.label, &meta, &mut signed_in).await;
    // The sign-in is good even if no passkey came of it.
    let profile = win.close(app, signed_in);
    if signed_in {
        keep_profile(app, meta.user_id, profile)?;
    }
    result
}

const PASSKEY_TITLE: &str = "Choose Add Passkey under Login Methods · Lowdy";
const PASSKEY_TITLE_COPIED: &str = "Choose Add Passkey under Login Methods · Password copied, press Ctrl+V to paste it · Lowdy";

async fn passkey_after_login(app: &AppHandle, label: &str, meta: &AccountMeta, signed_in: &mut bool) -> Res<String> {
    let st = app.state::<AppState>();
    let cookie = wait_for_cookie(app, label).await?;
    let user = st.rbx.authenticated(&cookie).await?;
    if user.id != meta.user_id {
        return fail(format!("You signed in as {}, not {}. No passkey was saved.", user.name, meta.username));
    }
    *signed_in = true;
    let before = st.rbx.passkey_ids(&cookie).await?;
    // Having just signed in is often all the proof Roblox wants.
    if let Some(k) = create_passkey(app, &cookie, meta.passkey_id.as_deref()).await? {
        return Ok(k);
    }
    add_passkey_on_page(app, label, meta, cookie, &before).await
}

/// Show Roblox's settings page in a signed-in window and wait for a passkey
/// that isn't in `before`. Returns its id.
async fn add_passkey_on_page(app: &AppHandle, label: &str, meta: &AccountMeta, session: String, before: &[String]) -> Res<String> {
    let st = app.state::<AppState>();
    // Roblox asks for the password here, so have a saved one ready to paste. It
    // leaves the clipboard again when this returns.
    let password = st.read(|d| Ok(d.account(&meta.id)?.login.as_ref().map(|l| l.password.clone())))?.filter(|p| !p.is_empty());
    let copied = password.and_then(|p| crate::clipboard::copy_secret(main_hwnd(app), &p));
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.set_title(if copied.is_some() { PASSKEY_TITLE_COPIED } else { PASSKEY_TITLE });
        let _ = w.set_size(tauri::LogicalSize::new(1100.0, 820.0));
        let _ = w.center();
        w.navigate("https://www.roblox.com/my/account#!/info".parse().unwrap())?;
        let _ = w.set_focus();
    }
    let (app2, label2, name, uid, last) = (app.clone(), label.to_string(), meta.label(), meta.user_id, session.clone());
    tauri::async_runtime::spawn(async move { keep_browser_session(&app2, &label2, &name, uid, last).await });
    let deadline = now_ms() + 10 * 60_000;
    loop {
        tokio::time::sleep(Duration::from_secs(4)).await;
        // Look at the window before the list, so a passkey added just before
        // the window closed still counts.
        let open = app.get_webview_window(label).is_some();
        // The page may have been handed a newer session, which is saved by now.
        let now = match st.rbx.passkey_ids(&session).await {
            Err(AppError::SessionExpired) => st.rbx.passkey_ids(&st.secret(&meta.id)?.0).await,
            r => r,
        };
        if let Ok(now) = now {
            if let Some(new) = now.into_iter().find(|k| !before.contains(k)) {
                // Keep one spelling of the id, whichever base64 Roblox used.
                return Ok(passkey::b64(&passkey::unb64(&new)?));
            }
        }
        if !open {
            return fail("The window was closed before a passkey was added. If Roblox's page didn't load, open the account's browser, sign out and back in there, then try again.");
        }
        if now_ms() > deadline {
            return fail("No passkey was added in time. Try again when you're ready.");
        }
    }
}

/// Sign in with a passkey from the Windows passkey manager. With `id`, signs
/// that saved account back in; without it, adds whichever account is picked.
#[tauri::command]
pub async fn login_passkey(app: AppHandle, id: Option<String>) -> Res<AccountMeta> {
    let st = app.state::<AppState>();
    if !st.unlocked() {
        return Err(AppError::Locked);
    }
    let expected = match &id {
        Some(id) => Some(st.read(|d| Ok(d.account(id)?.meta.clone()))?),
        None => None,
    };
    let start = st.rbx.passkey_login_start().await?;
    let mut req = passkey::parse_sign(&start.options)?;
    // A known passkey goes straight to that account instead of the picker.
    if let Some(k) = expected.as_ref().and_then(|m| m.passkey_id.as_deref()) {
        req.allow = vec![passkey::unb64(k)?];
    }
    let client = passkey::client_data("webauthn.get", &req.challenge);
    let client2 = client.clone();
    let signed = passkey_prompt(&app, move |hwnd| passkey::sign(hwnd, &req, &client2)).await?;
    let response = passkey::sign_response(&signed, &client);
    let Some(cookie) = st.rbx.passkey_login_finish(&start.session_id, &response).await? else {
        return fail("Roblox wants an extra check for this sign-in. Use \"Log in with Roblox\" instead.");
    };

    let user = st.rbx.authenticated(&cookie).await?;
    if let Some(m) = expected.filter(|m| m.user_id != user.id) {
        return fail(format!("That passkey is for {}, not {}. Nothing was changed.", user.name, m.username));
    }
    let (meta, added) = upsert(&st, &st.rbx.current(&cookie), &user, Extras::default())?;
    remember_passkey(&st, &meta.id, passkey::b64(&signed.id))?;
    enrich(&st, &meta.id).await;
    let meta = st.read(|d| Ok(d.account(&meta.id)?.meta.clone()))?;
    st.log(&app, "info", format!("{} {} with a Windows passkey.", if added { "Added" } else { "Signed in" }, meta.username));
    changed(&app);
    Ok(meta)
}

/// Forget an account's saved password (keeps the account and its session).
#[tauri::command]
pub fn forget_login(app: AppHandle, id: String) -> Res<()> {
    let st = app.state::<AppState>();
    let uid = st.read(|d| Ok(d.account(&id)?.meta.user_id))?;
    store_creds(&st, uid, None)?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn open_account_browser(app: AppHandle, id: String) -> Res<()> {
    let st = app.state::<AppState>();
    let (cookie, meta) = st.secret(&id)?;
    // The account may have been handed a newer session since it was read.
    let cookie = st.rbx.current(&cookie);
    let label = browser_label(&id);
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.unminimize();
        let _ = w.set_focus();
        return Ok(());
    }
    account_window(&app, &label, &format!("{} · Roblox (Lowdy)", meta.label()), &meta, None)?;

    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app2.state::<AppState>();
        let name = meta.label();
        let Some((session, own)) = sign_window_in(&app2, &label, &meta, cookie).await else {
            if let Some(w) = app2.get_webview_window(&label) {
                let _ = w.navigate("https://www.roblox.com/login".parse().unwrap());
                st.log(&app2, "error", format!("Couldn't sign the browser in as {name}. You can sign in by hand in its window; Lowdy keeps that sign-in for next time."));
            }
            return;
        };
        if let Some(w) = app2.get_webview_window(&label) {
            let _ = w.navigate("https://www.roblox.com/home".parse().unwrap());
        }
        st.log(&app2, "info", format!("Opened browser for {name} ({}).", if own { "already signed in" } else { "saved session copied in" }));
        keep_browser_session(&app2, &label, &name, meta.user_id, session).await;
    });
    Ok(())
}

/// Open a window on an account's own browser profile, which keeps its sign-in
/// apart from other accounts'. Sign it in with `sign_window_in`.
fn account_window(app: &AppHandle, label: &str, title: &str, meta: &AccountMeta, script: Option<&str>) -> Res<()> {
    let dir = app.path().app_data_dir()?.join("browser").join(profile_name(meta));
    let _ = std::fs::create_dir_all(&dir);
    // Start on Roblox so WebView2 is ready for its cookies, but not on the login
    // page: that one offers passkeys as it loads, which an account that's about
    // to be signed in has no use for.
    let start: tauri::Url = "https://www.roblox.com/robots.txt".parse().unwrap();
    let mut b = WebviewWindowBuilder::new(app, label, WebviewUrl::External(start))
        .title(title)
        .inner_size(1200.0, 820.0)
        .center()
        .data_directory(dir)
        // Room for a whole page's requests, for `PAGE_ERRORS_JS`.
        .initialization_script("try{performance.setResourceTimingBufferSize(3000)}catch(e){}")
        .initialization_script(passkey::ALGORITHMS_JS);
    if let Some(js) = script {
        b = b.initialization_script(js);
    }
    b.build()?;
    Ok(())
}

/// Sign an account's window in. Returns the session it ended up with and whether
/// that was the window's own, or `None` if that failed or the window was closed.
async fn sign_window_in(app: &AppHandle, label: &str, meta: &AccountMeta, saved: String) -> Option<(String, bool)> {
    // A profile that's already signed in to this account keeps its session.
    if let Some(own) = own_session(app, label, meta, &saved).await {
        return Some((own, true));
    }
    inject_session(app, label, &saved).await.then_some((saved, false))
}

/// Every .ROBLOSECURITY cookie a window would send to www.roblox.com, or `None`
/// if they couldn't be read (the window may still be starting).
async fn window_sessions(app: &AppHandle, label: &str) -> Option<Vec<Cookie<'static>>> {
    let win = app.get_webview_window(label)?;
    // Reading cookies may block, so do it off the async runtime.
    tauri::async_runtime::spawn_blocking(move || win.cookies_for_url("https://www.roblox.com".parse().unwrap()).ok())
        .await
        .ok()
        .flatten()
        .map(|cs| cs.into_iter().filter(|c| c.name() == ".ROBLOSECURITY" && c.value().len() > 50).collect())
}

/// Lowdy used to add a second copy of the session for www.roblox.com alone.
/// Roblox only ever replaces the one for all of roblox.com, so the copy went
/// stale and was sent next to the real one.
fn is_extra_copy(c: &Cookie) -> bool {
    c.domain().is_some_and(|d| d.trim_start_matches('.') == "www.roblox.com")
}

fn session_cookie(domain: &'static str, value: String) -> Cookie<'static> {
    Cookie::build((".ROBLOSECURITY", value))
        .domain(domain)
        .path("/")
        .secure(true)
        .http_only(true)
        .same_site(tauri::webview::cookie::SameSite::None)
        .max_age(tauri::webview::cookie::time::Duration::days(365))
        .build()
}

/// The session already in the window's profile, if it's the newest one for this
/// account. `saved` is the session in the vault.
async fn own_session(app: &AppHandle, label: &str, meta: &AccountMeta, saved: &str) -> Option<String> {
    let mut found = None;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        found = window_sessions(app, label).await;
        if found.is_some() {
            break;
        }
    }
    let own = found?.into_iter().find(|c| !is_extra_copy(c))?.value().to_string();
    // Only a real sign-in is worth more than the vault's session.
    if own != saved && meta.browser_dir.is_none() {
        return None;
    }
    let st = app.state::<AppState>();
    let user = st.rbx.authenticated(&own).await.ok()?;
    // Anything newer than what the window has must be copied in.
    if user.id != meta.user_id || st.rbx.current(&own) != own {
        return None;
    }
    remove_extra_copy(app, label);
    Some(own)
}

fn remove_extra_copy(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        let _ = app.run_on_main_thread(move || {
            let _ = w.delete_cookie(session_cookie("www.roblox.com", String::new()));
        });
    }
}

/// Copy a session into a window, retrying until WebView2 is ready and the
/// cookie shows up in its jar.
async fn inject_session(app: &AppHandle, label: &str, session: &str) -> bool {
    remove_extra_copy(app, label);
    for _ in 0..24 {
        let Some(win) = app.get_webview_window(label) else { return false };
        let value = session.to_string();
        let _ = app.run_on_main_thread(move || {
            let _ = win.set_cookie(session_cookie(".roblox.com", value));
        });
        tokio::time::sleep(Duration::from_millis(400)).await;
        if window_sessions(app, label).await.is_some_and(|cs| cs.iter().any(|c| c.value() == session)) {
            return true;
        }
    }
    false
}

/// Lists roblox.com requests on the current page whose last answer was an error,
/// as "status host/path" with ids and query strings left out.
const PAGE_ERRORS_JS: &str = r#"(function(){try{var m={};
performance.getEntriesByType('resource').forEach(function(e){
  if(!e.responseStatus)return;var u=new URL(e.name);
  if(!/(^|\.)roblox\.com$/.test(u.hostname))return;
  m[u.hostname+u.pathname.replace(/\d{3,}/g,'#')]=e.responseStatus;});
return Object.keys(m).filter(function(k){return m[k]>=400}).map(function(k){return m[k]+' '+k.slice(0,120)}).slice(0,10);
}catch(e){return []}})()"#;

/// When I Agree was last pressed on this page's "Updated Agreements" pop-up
/// without Roblox accepting it, or 0. Its page hides that failure and shows the
/// pop-up again next time; it only clears the flag here once accepting worked.
const FAILED_AGREE_JS: &str = r#"(function(){try{
var s=JSON.parse(localStorage.getItem('Roblox.UserAgreements'));
if(!s||!s.doesUserNeedToAcceptAgreements)return 0;
var e=performance.getEntriesByType('resource').filter(function(e){return e.name==='https://apis.roblox.com/user-agreements/v1/acceptances'}).pop();
return e?Math.round(performance.timeOrigin+e.startTime):0;
}catch(e){return 0}})()"#;

/// Run a script in a window showing www.roblox.com and read its answer.
async fn ask_page<T: serde::de::DeserializeOwned>(app: &AppHandle, label: &str, js: &str) -> Option<T> {
    let win = app.get_webview_window(label)?;
    if !win.url().is_ok_and(|u| u.host_str() == Some("www.roblox.com")) {
        return None;
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    win.eval_with_callback(js, move |r| drop(tx.send(r))).ok()?;
    let reply = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.ok()??;
    serde_json::from_str(&reply).ok()
}

/// Requests Roblox refused on the page a window is showing.
async fn page_errors(app: &AppHandle, label: &str) -> Vec<String> {
    let list: Vec<String> = ask_page(app, label, PAGE_ERRORS_JS).await.unwrap_or_default();
    list.into_iter().take(10).map(|l| l.chars().take(130).collect()).collect()
}

/// If the person pressed I Agree in a window and it failed there, accept the
/// same agreements from Lowdy. `last` is the last press dealt with.
async fn finish_agreeing(app: &AppHandle, label: &str, name: &str, cookie: &str, last: &mut u64) {
    let pressed: u64 = ask_page(app, label, FAILED_AGREE_JS).await.unwrap_or(0);
    if pressed == 0 || pressed == *last {
        return;
    }
    *last = pressed;
    let st = app.state::<AppState>();
    match st.rbx.accept_agreements(cookie).await {
        Ok(0) => {}
        Ok(_) => st.log(app, "info", format!("Roblox didn't take I Agree in {name}'s window, so Lowdy sent it. The Updated Agreements pop-up shouldn't come back.")),
        Err(e) => st.log(app, "error", format!("Roblox didn't accept I Agree for {name}, in its window or from Lowdy: {e}")),
    }
}

/// Roblox can replace the session inside the browser window too. Watch for that
/// while the window is open, so the account in Lowdy doesn't keep the old one.
/// Also logs what Roblox refuses there, since its pages only say "unknown error".
async fn keep_browser_session(app: &AppHandle, label: &str, name: &str, user_id: u64, mut last: String) {
    let mut reported = std::collections::HashSet::new();
    let mut agreed = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if app.get_webview_window(label).is_none() {
            return;
        }
        finish_agreeing(app, label, name, &last, &mut agreed).await;
        let errors: Vec<String> = page_errors(app, label).await.into_iter().filter(|e| reported.len() < 30 && reported.insert(e.clone())).collect();
        if !errors.is_empty() {
            app.state::<AppState>().log(app, "info", format!("Roblox refused requests in {name}'s browser: {}", errors.join(", ")));
        }
        let found = window_sessions(app, label).await.unwrap_or_default();
        let found = found.into_iter().find(|c| !is_extra_copy(c)).map(|c| c.value().to_string());
        let Some(new) = found.filter(|c| *c != last) else { continue };
        let st = app.state::<AppState>();
        match st.rbx.authenticated(&new).await {
            // Still the same account, so this is its newest session.
            Ok(u) if u.id == user_id => {
                let cookie = st.rbx.current(&new);
                let saved = st.write(|d| {
                    if let Some(a) = d.accounts.iter_mut().find(|a| a.meta.user_id == user_id) {
                        a.cookie = cookie;
                        a.meta.session_ok = Some(true);
                    }
                    Ok(())
                });
                if saved.is_ok() {
                    last = new;
                }
            }
            // Someone else signed in there, or that session is no good.
            Ok(_) | Err(AppError::SessionExpired) => last = new,
            Err(_) => {}
        }
    }
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    added: usize,
    updated: usize,
    failed: Vec<String>,
}

async fn import_many(app: &AppHandle, items: Vec<(String, Extras)>) -> ImportReport {
    let results: Vec<Res<(AccountMeta, bool)>> = stream::iter(items)
        .map(|(cookie, extras)| {
            let app = app.clone();
            async move { add_by_cookie(&app, &cookie, extras).await }
        })
        .buffer_unordered(3)
        .collect()
        .await;
    let mut r = ImportReport::default();
    for res in results {
        match res {
            Ok((_, true)) => r.added += 1,
            Ok((_, false)) => r.updated += 1,
            Err(e) => r.failed.push(e.to_string()),
        }
    }
    changed(app);
    r
}

#[tauri::command]
pub async fn import_cookies(app: AppHandle, text: String) -> Res<ImportReport> {
    let re = Regex::new(r#"_\|WARNING:-DO-NOT-SHARE-THIS\.[^\s"';,]+"#).unwrap();
    let mut cookies: Vec<String> = re.find_iter(&text).map(|m| m.as_str().to_string()).collect();
    let mut seen = std::collections::HashSet::new();
    cookies.retain(|c| seen.insert(c.clone()));
    if cookies.is_empty() {
        return fail("No .ROBLOSECURITY cookies found in that text.");
    }
    Ok(import_many(&app, cookies.into_iter().map(|c| (c, Extras::default())).collect()).await)
}

/// The fixed DPAPI entropy the original Roblox Account Manager uses for AccountData.json.
const RAM_ENTROPY: &[u8] = b"ROBLOX ACCOUNT MANAGER | :) | BROUGHT TO YOU BUY ic3w0lf";

#[tauri::command]
pub async fn import_ram(app: AppHandle) -> Res<Option<ImportReport>> {
    let Some(path) = pick_file(&app, "Roblox Account Manager data", &["json"]).await? else {
        return Ok(None);
    };
    let bytes = std::fs::read(&path)?;
    let json: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => {
            let plain = platform::unprotect(&bytes, RAM_ENTROPY).map_err(|_| {
                AppError::Msg("Lowdy couldn't open that file. If it's locked with a password in Roblox Account Manager, remove the password there first, then import again.".into())
            })?;
            serde_json::from_slice(&plain)?
        }
    };
    let list = json.as_array().cloned().unwrap_or_default();
    let items: Vec<(String, Extras)> = list
        .iter()
        .filter_map(|a| {
            let cookie = a["SecurityToken"].as_str()?.to_string();
            Some((
                cookie,
                Extras {
                    alias: a["Alias"].as_str().unwrap_or("").to_string(),
                    notes: a["Description"].as_str().unwrap_or("").to_string(),
                    folder_name: a["Group"].as_str().map(String::from),
                },
            ))
        })
        .collect();
    if items.is_empty() {
        return fail("No accounts found in that file.");
    }
    Ok(Some(import_many(&app, items).await))
}

// ================================================================== Bitwarden

/// Shortest time between two imported sign-ins, so Roblox doesn't see a burst.
const IMPORT_GAP: Duration = Duration::from_secs(8);

#[tauri::command]
pub async fn bitwarden_status() -> Res<bitwarden::Status> {
    bitwarden::status().await
}

#[tauri::command]
pub async fn bitwarden_install() -> Res<()> {
    bitwarden::install().await
}

#[tauri::command]
pub async fn bitwarden_login(server: String) -> Res<bitwarden::Status> {
    bitwarden::login(&server).await
}

/// Read the Roblox logins from Bitwarden. The passwords stay here; the window
/// gets the names to choose from.
#[tauri::command]
pub async fn bitwarden_read(app: AppHandle, password: String) -> Res<Vec<bitwarden::LoginInfo>> {
    let password = zeroize::Zeroizing::new(password);
    let st = app.state::<AppState>();
    if !st.unlocked() {
        return Err(AppError::Locked);
    }
    let (found, synced) = bitwarden::read(&password).await?;
    if !synced {
        st.log(&app, "warn", "Couldn't sync Bitwarden, so recent changes in your vault may be missing.");
    }
    let list = st.read(|d| Ok(found.iter().map(|l| login_info(d, l)).collect()))?;
    *st.found_logins.lock().unwrap() = found;
    Ok(list)
}

fn login_info(d: &VaultData, l: &FoundLogin) -> bitwarden::LoginInfo {
    let same = |a: &&Account| {
        a.meta.username.eq_ignore_ascii_case(&l.username) || a.login.as_ref().is_some_and(|c| c.username.eq_ignore_ascii_case(&l.username))
    };
    bitwarden::LoginInfo {
        id: l.id.clone(),
        name: l.name.clone(),
        username: l.username.clone(),
        has_totp: l.totp.is_some(),
        account_id: d.accounts.iter().find(same).map(|a| a.meta.id.clone()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSignIn {
    /// "added", "updated", "failed", or "limited" when Roblox wants fewer
    /// sign-ins and the rest should wait.
    result: &'static str,
    username: String,
    message: String,
}

/// Sign in one login read from Bitwarden, the same way as "Username & password".
/// Waits its turn, and tries each password once.
#[tauri::command]
pub async fn bitwarden_sign_in(app: AppHandle, id: String, remember: bool) -> Res<ImportSignIn> {
    let st = app.state::<AppState>();
    let mut turn = st.import_turn.lock().await;
    if let Some(last) = *turn {
        tokio::time::sleep_until(last + IMPORT_GAP).await;
    }
    // Checked after the wait: the vault may have been locked meanwhile.
    if !st.unlocked() {
        return Err(AppError::Locked);
    }
    let login = {
        let mut found = st.found_logins.lock().unwrap();
        let i = found.iter().position(|l| l.id == id);
        i.map(|i| found.remove(i))
    };
    let Some(login) = login else {
        return fail("That login isn't available any more. Start the import again.");
    };
    *turn = Some(tokio::time::Instant::now());
    let signed_in = password_sign_in(&app, &login.username, &login.password).await;
    let (_, meta, added) = match signed_in {
        Ok(x) => x,
        Err(AppError::Locked) => return Err(AppError::Locked),
        Err(e) => {
            st.log(&app, "warn", format!("Couldn't sign in {} from Bitwarden: {e}", login.username));
            let result = if matches!(e, AppError::RateLimited) { "limited" } else { "failed" };
            return Ok(ImportSignIn { result, username: login.username, message: e.to_string() });
        }
    };
    if remember {
        st.write(|d| {
            let a = d.account_mut(&meta.id)?;
            keep_login(a, &login);
            Ok(())
        })?;
    }
    enrich(&st, &meta.id).await;
    st.log(&app, "info", format!("{} {} from Bitwarden.", if added { "Added" } else { "Signed in" }, meta.username));
    changed(&app);
    Ok(ImportSignIn { result: if added { "added" } else { "updated" }, username: meta.username, message: String::new() })
}

/// Save an imported password, and its 2-step key unless the account has one.
fn keep_login(a: &mut Account, l: &FoundLogin) {
    a.login = Some(vault::LoginCreds { username: l.username.clone(), password: l.password.to_string() });
    a.meta.has_login = true;
    if let Some(t) = l.totp.as_ref().filter(|t| a.totp_secret.is_none() && extras::validate_totp(t).is_ok()) {
        a.totp_secret = Some(extras::totp_secret(t));
        a.meta.has_totp = true;
    }
}

/// Forget what was read from Bitwarden.
#[tauri::command]
pub fn bitwarden_done(st: St) {
    st.found_logins.lock().unwrap().clear();
}

// ================================================================== managing accounts

#[tauri::command]
pub async fn refresh_accounts(app: AppHandle, ids: Option<Vec<String>>) -> Res<()> {
    let st = app.state::<AppState>();
    let targets: Vec<(String, String)> = st.read(|d| {
        Ok(d.accounts
            .iter()
            .filter(|a| ids.as_ref().map(|ids| ids.contains(&a.meta.id)).unwrap_or(true))
            .map(|a| (a.meta.id.clone(), a.cookie.clone()))
            .collect())
    })?;
    let results: Vec<(String, Res<AuthUser>)> = stream::iter(targets)
        .map(|(id, cookie)| {
            let app = app.clone();
            async move {
                let st = app.state::<AppState>();
                (id, st.rbx.authenticated(&cookie).await)
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;
    let mut ok_ids: Vec<(String, u64)> = Vec::new();
    let mut expired: Vec<String> = Vec::new();
    st.write(|d| {
        for (id, r) in &results {
            if let Ok(a) = d.account_mut(id) {
                a.meta.last_checked = Some(now_ms());
                match r {
                    Ok(u) => {
                        a.meta.session_ok = Some(true);
                        a.meta.username = u.name.clone();
                        a.meta.display_name = u.display_name.clone();
                        ok_ids.push((id.clone(), u.id));
                    }
                    Err(AppError::SessionExpired) => {
                        if a.meta.session_ok != Some(false) {
                            expired.push(a.meta.label());
                        }
                        a.meta.session_ok = Some(false);
                    }
                    Err(_) => {}
                }
            }
        }
        Ok(())
    })?;
    changed(&app);
    let users: Vec<u64> = ok_ids.iter().map(|x| x.1).collect();
    let avatars = st.rbx.headshots(&users).await.unwrap_or_default();
    stream::iter(ok_ids)
        .for_each_concurrent(4, |(id, uid)| {
            let app = app.clone();
            let avatar = avatars.get(&uid).cloned();
            async move { enrich_app(Some(&app), &app.state::<AppState>(), &id, avatar).await }
        })
        .await;
    if !expired.is_empty() {
        let msg = format!("Signed out by Roblox: {}. Log in to them again.", expired.join(", "));
        st.log(&app, "warn", msg.clone());
        extras::event(&app, "Session expired", &msg);
    }
    changed(&app);
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AccountPatch {
    alias: Option<String>,
    notes: Option<String>,
    /// "" clears the folder
    folder: Option<String>,
    tags: Option<Vec<String>>,
    add_tags: Option<Vec<String>>,
    remove_tags: Option<Vec<String>>,
    /// "" clears the color
    color: Option<String>,
    favorite: Option<bool>,
    auto_rejoin: Option<bool>,
}

#[tauri::command]
pub fn update_accounts(app: AppHandle, st: St, ids: Vec<String>, patch: AccountPatch) -> Res<()> {
    st.write(|d| {
        for id in &ids {
            let a = &mut d.account_mut(id)?.meta;
            if let Some(v) = &patch.alias {
                a.alias = v.trim().to_string();
            }
            if let Some(v) = &patch.notes {
                a.notes = v.clone();
            }
            if let Some(v) = &patch.folder {
                a.folder = if v.is_empty() { None } else { Some(v.clone()) };
            }
            if let Some(v) = &patch.tags {
                a.tags = v.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
            }
            if let Some(v) = &patch.add_tags {
                for t in v {
                    let t = t.trim().to_string();
                    if !t.is_empty() && !a.tags.contains(&t) {
                        a.tags.push(t);
                    }
                }
            }
            if let Some(v) = &patch.remove_tags {
                a.tags.retain(|t| !v.contains(t));
            }
            if let Some(v) = &patch.color {
                a.color = if v.is_empty() { None } else { Some(v.clone()) };
            }
            if let Some(v) = patch.favorite {
                a.favorite = v;
            }
            if let Some(v) = patch.auto_rejoin {
                a.auto_rejoin = v;
            }
        }
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn reorder_accounts(app: AppHandle, st: St, ids: Vec<String>) -> Res<()> {
    st.write(|d| {
        for (i, id) in ids.iter().enumerate() {
            if let Ok(a) = d.account_mut(id) {
                a.meta.order = i as i64;
            }
        }
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn remove_accounts(app: AppHandle, st: St, ids: Vec<String>) -> Res<()> {
    let own_profiles: Vec<String> =
        st.read(|d| Ok(d.accounts.iter().filter(|a| ids.contains(&a.meta.id)).filter_map(|a| a.meta.browser_dir.clone()).collect()))?;
    st.write(|d| {
        d.accounts.retain(|a| !ids.contains(&a.meta.id));
        for p in d.presets.iter_mut() {
            p.account_ids.retain(|id| !ids.contains(id));
        }
        d.presets.retain(|p| !p.account_ids.is_empty());
        Ok(())
    })?;
    // Their browser profiles are signed in too, so forget those as well.
    if let Ok(dir) = app.path().app_data_dir() {
        for id in &ids {
            let label = browser_label(id);
            close_browsers(&app, |l| l.starts_with(&label));
            let profile = dir.join("browser").join(id);
            if uuid::Uuid::try_parse(id).is_ok() && profile.exists() {
                remove_dir_soon(profile);
            }
        }
        for name in own_profiles.iter().filter(|n| is_login_profile(n)) {
            remove_dir_soon(dir.join("browser").join(name));
        }
    }
    {
        let mut s = st.sessions.lock().unwrap();
        for id in &ids {
            if s.get(id).map(|x| x.status != SessionStatus::Running).unwrap_or(false) {
                s.remove(id);
            }
        }
    }
    st.log(&app, "info", format!("Removed {} account(s).", ids.len()));
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn rotate_session(app: AppHandle, id: String) -> Res<()> {
    let st = app.state::<AppState>();
    let (cookie, meta) = st.secret(&id)?;
    let fresh = st.rbx.rotate_cookie(&cookie).await?;
    // Save first: the old session is already gone, so this one can't be lost.
    st.write(|d| {
        let a = d.account_mut(&id)?;
        a.cookie = fresh.clone();
        a.meta.session_ok = Some(true);
        a.meta.login_at = Some(now_ms());
        Ok(())
    })?;
    st.rbx.authenticated(&fresh).await?;
    st.log(&app, "info", format!("Signed {} out of all other sessions and saved a fresh login.", meta.label()));
    changed(&app);
    Ok(())
}

// ================================================================== folders

#[tauri::command]
pub fn create_folder(app: AppHandle, st: St, name: String, color: String) -> Res<Folder> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return fail("Give the folder a name.");
    }
    let f = st.write(|d| {
        let f = Folder { id: uuid::Uuid::new_v4().to_string(), name, color, order: d.folders.len() as i64 };
        d.folders.push(f.clone());
        Ok(f)
    })?;
    changed(&app);
    Ok(f)
}

#[tauri::command]
pub fn update_folder(app: AppHandle, st: St, id: String, name: String, color: String) -> Res<()> {
    st.write(|d| {
        let f = d.folders.iter_mut().find(|f| f.id == id).ok_or_else(|| AppError::Msg("Folder not found.".into()))?;
        if !name.trim().is_empty() {
            f.name = name.trim().to_string();
        }
        f.color = color;
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn delete_folder(app: AppHandle, st: St, id: String) -> Res<()> {
    st.write(|d| {
        d.folders.retain(|f| f.id != id);
        for a in d.accounts.iter_mut() {
            if a.meta.folder.as_deref() == Some(&id) {
                a.meta.folder = None;
            }
        }
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

// ================================================================== games & servers

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    target: Target,
    label: String,
    game: Option<Game>,
}

fn game_from(d: &GameDetails, place_id: u64) -> Game {
    Game {
        place_id,
        universe_id: Some(d.universe_id),
        name: d.name.clone(),
        creator: d.creator.clone(),
        icon_url: d.icon_url.clone(),
        favorite: false,
        last_played: None,
        playing: Some(d.playing),
        play_secs: 0,
    }
}

/// Remember a game in the library (keeps favorite flag).
fn remember_game(st: &AppState, g: &Game) {
    let _ = st.write(|d| {
        match d.games.iter_mut().find(|x| x.place_id == g.place_id) {
            Some(x) => {
                x.name = g.name.clone();
                x.icon_url = g.icon_url.clone();
                x.creator = g.creator.clone();
                x.universe_id = g.universe_id;
                x.playing = g.playing;
            }
            None => d.games.push(g.clone()),
        }
        Ok(())
    });
}

#[tauri::command]
pub async fn resolve_target(app: AppHandle, input: String, job_id: Option<String>) -> Res<Resolved> {
    let st = app.state::<AppState>();
    let job_id = job_id.map(|j| j.trim().to_string()).filter(|j| !j.is_empty());
    if job_id.as_deref().is_some_and(|j| !launcher::is_job_id(j)) {
        return fail("That server ID isn't valid. It looks like 0f1e2d3c-1111-2222-3333-444455556666.");
    }
    let mut target = launcher::resolve(&st.rbx, &input, st.any_cookie().as_deref()).await?;
    if let (Target::Place { job_id: j, .. }, Some(job)) = (&mut target, job_id) {
        *j = Some(job);
    }
    let mut game = None;
    if let Some(pid) = target.place_id() {
        if let Ok(d) = st.rbx.game_for_place(pid).await {
            let g = game_from(&d, pid);
            remember_game(&st, &g);
            game = Some(g);
        }
    }
    let label = match (&target, &game) {
        (Target::Place { job_id: Some(j), .. }, Some(g)) => format!("{} · server {}", g.name, launcher::short_job(j)),
        (Target::Place { .. }, Some(g)) => g.name.clone(),
        (Target::Private { .. }, Some(g)) => format!("{} · private server", g.name),
        _ => target.describe(),
    };
    let _ = st.write(|d| {
        d.settings.last_target = input.trim().to_string();
        Ok(())
    });
    changed(&app);
    Ok(Resolved { target, label, game })
}

/// Resolve a username into a "follow this user" target, without touching the
/// currently selected game. Used by the dedicated Join-user action.
#[tauri::command]
pub async fn resolve_user(st: St<'_>, username: String) -> Res<Resolved> {
    let name = username.trim().trim_start_matches('@').trim();
    if name.is_empty() {
        return fail("Enter a username.");
    }
    let (id, real) = st.rbx.user_id_by_name(name).await?;
    Ok(Resolved {
        target: Target::Follow { user_id: id, username: Some(real.clone()) },
        label: format!("Following {real}"),
        game: None,
    })
}

#[tauri::command]
pub async fn add_game(app: AppHandle, place_id: u64, favorite: bool) -> Res<Game> {
    let st = app.state::<AppState>();
    let d = st.rbx.game_for_place(place_id).await?;
    let mut g = game_from(&d, place_id);
    remember_game(&st, &g);
    st.write(|data| {
        if let Some(x) = data.games.iter_mut().find(|x| x.place_id == place_id) {
            if favorite {
                x.favorite = true;
            }
            g = x.clone();
        }
        Ok(())
    })?;
    changed(&app);
    Ok(g)
}

#[tauri::command]
pub fn set_game_favorite(app: AppHandle, st: St, place_id: u64, favorite: bool) -> Res<()> {
    st.write(|d| {
        if let Some(g) = d.games.iter_mut().find(|g| g.place_id == place_id) {
            g.favorite = favorite;
        }
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn remove_game(app: AppHandle, st: St, place_id: u64) -> Res<()> {
    st.write(|d| {
        d.games.retain(|g| g.place_id != place_id);
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

/// Update names, icons and player counts for every game in the library.
#[tauri::command]
pub async fn refresh_games(app: AppHandle) -> Res<()> {
    let st = app.state::<AppState>();
    let ids: Vec<u64> = st.read(|d| Ok(d.games.iter().filter_map(|g| g.universe_id).collect()))?;
    let mut fresh: HashMap<u64, GameDetails> = HashMap::new();
    for chunk in ids.chunks(50) {
        fresh.extend(st.rbx.games(chunk).await?.into_iter().map(|g| (g.universe_id, g)));
    }
    st.write(|d| {
        for g in d.games.iter_mut() {
            if let Some(f) = g.universe_id.and_then(|u| fresh.get(&u)) {
                g.name = f.name.clone();
                g.playing = Some(f.playing);
                if f.icon_url.is_some() {
                    g.icon_url = f.icon_url.clone();
                }
            }
        }
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn search_games(st: St<'_>, query: String) -> Res<Vec<GameDetails>> {
    if query.trim().len() < 2 {
        return Ok(vec![]);
    }
    st.rbx.search_games(query.trim()).await
}

#[tauri::command]
pub async fn list_servers(st: St<'_>, place_id: u64, cursor: Option<String>, descending: bool) -> Res<ServerPage> {
    st.rbx.servers(place_id, cursor.as_deref(), descending).await
}

// ================================================================== launching & sessions

#[tauri::command]
pub fn launch(app: AppHandle, ids: Vec<String>, target: Target, target_label: String) -> Res<usize> {
    if ids.is_empty() {
        return fail("Select at least one account to launch.");
    }
    sessions::launch_many(app, ids, target, target_label, false)
}

#[tauri::command]
pub fn cancel_launches(app: AppHandle, st: St) {
    sessions::cancel_queued(&mut st.sessions.lock().unwrap());
    st.log(&app, "info", "Cancelled queued launches.");
    sessions::emit_sessions(&app);
}

#[tauri::command]
pub fn kill_session(app: AppHandle, st: St, account_id: String) {
    let pid = {
        let mut s = st.sessions.lock().unwrap();
        match s.get_mut(&account_id) {
            Some(x) => {
                x.close();
                let pid = x.pid;
                if x.status == SessionStatus::Exited {
                    x.pid = None;
                }
                pid
            }
            None => None,
        }
    };
    if let Some(pid) = pid {
        sessions::kill_pid(pid);
    }
    sessions::emit_sessions(&app);
}

#[tauri::command]
pub fn close_all_roblox(app: AppHandle, st: St) -> usize {
    let n = sessions::close_everything(&st);
    st.log(&app, "info", format!("Closed {n} Roblox client(s)."));
    sessions::emit_sessions(&app);
    n
}

#[tauri::command]
pub fn clear_sessions(app: AppHandle, st: St) {
    st.sessions
        .lock()
        .unwrap()
        .retain(|_, s| matches!(s.status, SessionStatus::Running | SessionStatus::Launching | SessionStatus::Queued | SessionStatus::Rejoining));
    sessions::emit_sessions(&app);
}

#[tauri::command]
pub fn tile_windows(st: St) -> Res<usize> {
    platform::tile_windows(&sessions::window_pids(&st))
}

#[tauri::command]
pub fn minimize_windows(st: St) -> usize {
    sessions::window_pids(&st).into_iter().filter(|p| platform::minimize_window(*p)).count()
}

/// Bring one account's client to the front.
#[tauri::command]
pub fn focus_session(st: St, account_id: String) -> Res<()> {
    let pid = st.sessions.lock().unwrap().get(&account_id).and_then(|s| s.pid);
    if pid.is_some_and(platform::focus_window) {
        return Ok(());
    }
    fail("That client doesn't have a window yet.")
}

#[tauri::command]
pub async fn refresh_presence(app: AppHandle) -> Res<()> {
    sessions::presence_sweep(app).await;
    Ok(())
}

#[tauri::command]
pub fn open_external(url: String) -> Res<()> {
    let ok = url.starts_with("https://www.roblox.com/") || url.starts_with("https://github.com/");
    if !ok {
        return fail("Only Roblox links can be opened.");
    }
    open::that_detached(url).map_err(|e| AppError::Msg(e.to_string()))
}

// ================================================================== settings & backup

#[tauri::command]
pub fn update_settings(st: St, settings: Settings) -> Res<Settings> {
    let s = st.write(|d| {
        // These two are Lowdy's own notes, so an older copy from the window
        // mustn't overwrite them.
        let (original, last) = (d.settings.fps_original, std::mem::take(&mut d.settings.last_target));
        d.settings = settings;
        d.settings.fps_original = original;
        d.settings.last_target = last;
        let s = &mut d.settings;
        if s.fps_limit > 0 {
            s.fps_limit = s.fps_limit.clamp(10, 240);
        }
        s.launch_delay_secs = s.launch_delay_secs.clamp(2, 120);
        s.rejoin_after_minutes = s.rejoin_after_minutes.clamp(1, 60);
        s.presence_interval_secs = s.presence_interval_secs.clamp(20, 600);
        Ok(s.clone())
    })?;
    apply_runtime_settings(&st, &s);
    // Open clients would write their old cap back when they close, so with any
    // running this waits for the next launch.
    if st.alive.lock().unwrap().is_empty() && (s.fps_limit > 0 || s.fps_original.is_some()) {
        st.apply_frame_cap()?;
    }
    Ok(st.settings())
}

async fn pick_file(app: &AppHandle, name: &'static str, exts: &'static [&'static str]) -> Res<Option<std::path::PathBuf>> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter(name, exts)
            .blocking_pick_file()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(|e| AppError::Msg(e.to_string()))
}

#[tauri::command]
pub async fn export_backup(app: AppHandle, password: String) -> Res<Option<String>> {
    if password.chars().count() < 6 {
        return fail("Use a backup password of at least 6 characters.");
    }
    let app2 = app.clone();
    let path = tauri::async_runtime::spawn_blocking(move || {
        app2.dialog()
            .file()
            .add_filter("Lowdy backup", &["rdbackup"])
            .set_file_name("Lowdy backup.rdbackup")
            .blocking_save_file()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(|e| AppError::Msg(e.to_string()))?;
    let Some(path) = path else { return Ok(None) };
    let out = blocking(&app, move |st| {
        let plain = zeroize::Zeroizing::new(st.read(|d| Ok(serde_json::to_vec(d)?))?);
        let bytes = vault::encrypt_with_password(&password, &plain)?;
        std::fs::write(&path, bytes)?;
        Ok(path.display().to_string())
    })
    .await?;
    Ok(Some(out))
}

/// Add what a backup has to the open vault. An account that still works keeps
/// its current login; Roblox has usually replaced the one in the backup.
fn merge_backup(d: &mut VaultData, incoming: &VaultData, r: &mut ImportReport) {
    if d.accounts.is_empty() {
        let original = d.settings.fps_original;
        d.settings = incoming.settings.clone();
        // Belongs to the PC the backup came from.
        d.settings.fps_original = original;
        d.settings.start_with_windows = false;
    }
    for f in &incoming.folders {
        if !d.folders.iter().any(|x| x.id == f.id) {
            d.folders.push(f.clone());
        }
    }
    for g in &incoming.games {
        if !d.games.iter().any(|x| x.place_id == g.place_id) {
            d.games.push(g.clone());
        }
    }
    // Backup id -> id here, for the presets.
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut order = d.accounts.iter().map(|a| a.meta.order).max().unwrap_or(0);
    let mut accounts: Vec<&Account> = incoming.accounts.iter().collect();
    accounts.sort_by_key(|a| a.meta.order);
    for a in accounts {
        match d.accounts.iter_mut().find(|x| x.meta.user_id == a.meta.user_id) {
            Some(x) => {
                if x.meta.session_ok == Some(false) && x.cookie != a.cookie {
                    x.cookie = a.cookie.clone();
                    x.meta.session_ok = None;
                    x.meta.last_checked = None;
                }
                if x.login.is_none() && a.login.is_some() {
                    x.login = a.login.clone();
                    x.meta.has_login = true;
                }
                if x.totp_secret.is_none() && a.totp_secret.is_some() {
                    x.totp_secret = a.totp_secret.clone();
                    x.meta.has_totp = true;
                }
                ids.insert(a.meta.id.clone(), x.meta.id.clone());
                r.updated += 1;
            }
            None => {
                order += 1;
                let mut a = a.clone();
                a.meta.order = order;
                a.meta.last_checked = None;
                ids.insert(a.meta.id.clone(), a.meta.id.clone());
                d.accounts.push(a);
                r.added += 1;
            }
        }
    }
    for p in &incoming.presets {
        if !d.presets.iter().any(|x| x.id == p.id) {
            let mut p = p.clone();
            p.account_ids = p.account_ids.iter().filter_map(|id| ids.get(id).cloned()).collect();
            if !p.account_ids.is_empty() {
                d.presets.push(p);
            }
        }
    }
}

#[tauri::command]
pub async fn import_backup(app: AppHandle, password: String) -> Res<Option<ImportReport>> {
    let Some(path) = pick_file(&app, "Lowdy backup", &["rdbackup"]).await? else {
        return Ok(None);
    };
    let report = blocking(&app, move |st| {
        let bytes = std::fs::read(&path)?;
        let plain = vault::decrypt_with_password(&password, &bytes)?;
        let incoming: VaultData = serde_json::from_slice(&plain)?;
        let mut r = ImportReport::default();
        st.write(|d| {
            merge_backup(d, &incoming, &mut r);
            Ok(())
        })?;
        apply_runtime_settings(st, &st.settings());
        Ok(r)
    })
    .await?;
    changed(&app);
    // Find out which of the restored logins still work.
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move { refresh_accounts(app2, None).await });
    Ok(Some(report))
}

// ================================================================== presets

#[tauri::command]
pub fn save_preset(app: AppHandle, st: St, id: Option<String>, name: String, account_ids: Vec<String>, target: Option<Target>, target_label: String, tile: bool) -> Res<Preset> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return fail("Give the preset a name.");
    }
    if account_ids.is_empty() {
        return fail("Select at least one account for the preset.");
    }
    let p = st.write(|d| {
        let existing = d.presets.iter().position(|p| Some(&p.id) == id.as_ref());
        let p = Preset { id: id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()), name, account_ids, target, target_label, tile };
        match existing {
            Some(i) => d.presets[i] = p.clone(),
            None => d.presets.push(p.clone()),
        }
        Ok(p)
    })?;
    changed(&app);
    Ok(p)
}

#[tauri::command]
pub fn delete_preset(app: AppHandle, st: St, id: String) -> Res<()> {
    st.write(|d| {
        d.presets.retain(|p| p.id != id);
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn run_preset(app: AppHandle, id: String) -> Res<usize> {
    let st = app.state::<AppState>();
    let preset = st.read(|d| d.presets.iter().find(|p| p.id == id).cloned().ok_or_else(|| AppError::Msg("Preset not found.".into())))?;
    let Some(target) = preset.target.clone() else {
        return fail("This preset has no game saved. Edit it and pick a destination.");
    };
    sessions::launch_many(app.clone(), preset.account_ids, target, preset.target_label, preset.tile)
}

// ================================================================== 2FA (TOTP)

#[tauri::command]
pub fn set_totp(app: AppHandle, st: St, id: String, secret: String) -> Res<()> {
    extras::validate_totp(&secret)?;
    st.write(|d| {
        let a = d.account_mut(&id)?;
        a.totp_secret = Some(extras::totp_secret(&secret));
        a.meta.has_totp = true;
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn clear_totp(app: AppHandle, st: St, id: String) -> Res<()> {
    st.write(|d| {
        let a = d.account_mut(&id)?;
        a.totp_secret = None;
        a.meta.has_totp = false;
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TotpCode {
    code: String,
    seconds: u64,
}

#[tauri::command]
pub fn totp_code(st: St, id: String) -> Res<TotpCode> {
    let secret = st.read(|d| Ok(d.account(&id)?.totp_secret.clone()))?;
    let secret = secret.ok_or_else(|| AppError::Msg("No authenticator key saved for this account.".into()))?;
    let (code, seconds) = extras::totp_now(&secret)?;
    Ok(TotpCode { code, seconds })
}

// ================================================================== panic + misc

/// Close every Roblox client and lock the vault, in one move.
#[tauri::command]
pub fn panic_button(app: AppHandle, st: St) -> usize {
    // Also stops auto-rejoin from bringing them back after unlocking.
    let n = sessions::close_everything(&st);
    st.lock();
    let _ = app.emit("vault-locked", ());
    n
}

#[tauri::command]
pub fn mark_attention(app: AppHandle, st: St, id: String, needs: bool) -> Res<()> {
    st.write(|d| {
        d.account_mut(&id)?.meta.needs_attention = needs;
        Ok(())
    })?;
    changed(&app);
    Ok(())
}

/// Open the official Roblox group-payout page for the user to move their own
/// Robux the sanctioned way. RoDeck does not perform the transfer.
#[tauri::command]
pub fn open_payouts(group_id: Option<u64>) -> Res<()> {
    let url = match group_id {
        Some(g) => format!("https://www.roblox.com/groups/{g}/group#!/revenue/payouts"),
        None => "https://www.roblox.com/communities".to_string(),
    };
    open::that_detached(url).map_err(|e| AppError::Msg(e.to_string()))
}

#[tauri::command]
pub async fn test_notification(app: AppHandle) -> Res<()> {
    let s = app.state::<AppState>().settings();
    if !s.notifications && !s.discord_enabled {
        return fail("Turn on desktop notifications or the Discord webhook first.");
    }
    extras::notify(&app, "Lowdy", "Notifications are working.");
    extras::discord(&s, "**Lowdy**: Notifications are working.").await
}

/// Wipe the saved browser profile for an account (cookies, passkeys-on-device
/// state, "trust this device"). The next "Open in browser" starts fresh.
#[tauri::command]
pub fn clear_browser_session(app: AppHandle, id: String) -> Res<()> {
    let own = app.state::<AppState>().write(|d| Ok(d.account_mut(&id)?.meta.browser_dir.take()))?;
    let label = browser_label(&id);
    close_browsers(&app, |l| l.starts_with(&label));
    let dir = app.path().app_data_dir()?.join("browser");
    if let Some(name) = own.filter(|n| is_login_profile(n)) {
        remove_dir_soon(dir.join(name));
    }
    remove_dir_soon(dir.join(&id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, user_id: u64, cookie: &str) -> Account {
        Account { meta: AccountMeta { id: id.into(), user_id, ..Default::default() }, cookie: cookie.into(), ..Default::default() }
    }

    #[test]
    fn only_uses_its_own_profile_folders() {
        let mut m = AccountMeta { id: "abc".into(), ..Default::default() };
        assert_eq!(profile_name(&m), "abc");
        let own = format!("login-{}", uuid::Uuid::new_v4().simple());
        m.browser_dir = Some(own.clone());
        assert_eq!(profile_name(&m), own);
        for bad in ["login-../../x", "..", "login-", &format!("login-{}", "/".repeat(32))] {
            m.browser_dir = Some(bad.to_string());
            assert_eq!(profile_name(&m), "abc");
        }
    }

    #[test]
    fn login_window_stays_on_sign_in_sites() {
        let ok = |u: &str| allowed_at_login(&u.parse().unwrap());
        assert!(ok("https://www.roblox.com/login") && ok("https://accounts.google.com/o/oauth2") && ok("https://appleid.apple.com/auth"));
        assert!(!ok("https://evilroblox.com") && !ok("https://roblox.com.evil.com") && !ok("http://www.roblox.com") && !ok("https://google.com"));
    }

    #[test]
    fn restoring_a_backup_keeps_logins_that_work() {
        let mut d = VaultData { accounts: vec![account("here1", 1, "new1"), account("here2", 2, "dead2")], ..Default::default() };
        d.accounts[0].meta.session_ok = Some(true);
        d.accounts[1].meta.session_ok = Some(false);
        let incoming = VaultData {
            accounts: vec![account("old1", 1, "old1"), account("old2", 2, "old2"), account("old3", 3, "old3")],
            presets: vec![Preset { id: "p".into(), account_ids: vec!["old1".into(), "old3".into(), "gone".into()], ..Default::default() }],
            ..Default::default()
        };
        let mut r = ImportReport::default();
        merge_backup(&mut d, &incoming, &mut r);
        let cookies: Vec<&str> = d.accounts.iter().map(|a| a.cookie.as_str()).collect();
        assert_eq!(cookies, ["new1", "old2", "old3"]);
        assert_eq!((r.added, r.updated), (1, 2));
        assert_eq!(d.presets[0].account_ids, ["here1", "old3"]);
    }

    #[test]
    fn keeps_imported_passwords_and_2fa_keys() {
        let login = |totp: &str| FoundLogin {
            id: "x".into(),
            name: "Roblox".into(),
            username: "Me".into(),
            password: "pw".to_string().into(),
            totp: Some(totp.to_string().into()),
        };
        let mut a = account("a", 1, "c");
        a.meta.username = "me".into();
        keep_login(&mut a, &login("steam://nope"));
        assert!(a.meta.has_login && !a.meta.has_totp);
        keep_login(&mut a, &login("otpauth://totp/Roblox:me?secret=JBSWY3DPEHPK3PXP"));
        keep_login(&mut a, &login("MFRGG"));
        assert_eq!(a.totp_secret.as_deref(), Some("JBSWY3DPEHPK3PXP"));
        let d = VaultData { accounts: vec![a], ..Default::default() };
        assert_eq!(login_info(&d, &login("x")).account_id.as_deref(), Some("a"));
    }

    #[test]
    fn cleans_pasted_cookies() {
        assert_eq!(clean_cookie(" \".ROBLOSECURITY=abc; path=/\" "), "abc");
    }
}
