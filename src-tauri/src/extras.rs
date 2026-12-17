//! Small self-contained helpers: TOTP codes, desktop + Discord notifications.

use crate::error::{fail, Res};
use crate::state::AppState;
use crate::vault::Settings;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

type HmacSha1 = Hmac<Sha1>;

/// Current 6-digit TOTP code for a base32 secret (RFC 6238, 30s step).
/// Used only to show the person a code to type — never auto-submitted.
pub fn totp_now(secret_b32: &str) -> Res<(String, u64)> {
    let cleaned: String = secret_b32.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    let key = base32::decode(base32::Alphabet::Rfc4648 { padding: false }, &cleaned.to_uppercase())
        .filter(|k| !k.is_empty())
        .ok_or_else(|| crate::error::AppError::Msg("That doesn't look like a valid authenticator key.".into()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let counter = now / 30;
    let remaining = 30 - (now % 30);
    let mut mac = HmacSha1::new_from_slice(&key).map_err(|_| crate::error::AppError::Msg("Bad authenticator key.".into()))?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0xf) as usize;
    let bin = ((u32::from(digest[offset]) & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    Ok((format!("{:06}", bin % 1_000_000), remaining))
}

/// Validate a secret by trying to produce a code.
pub fn validate_totp(secret_b32: &str) -> Res<()> {
    if secret_b32.trim().is_empty() {
        return fail("Enter your authenticator key.");
    }
    totp_now(secret_b32).map(|_| ())
}

/// Send a desktop notification if the user has them enabled.
pub fn notify(app: &AppHandle, title: &str, body: &str) {
    let on = app.state::<AppState>().settings().notifications;
    if !on {
        return;
    }
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show();
}

/// Fire a notable event to all enabled channels (desktop + Discord).
pub fn event(app: &AppHandle, title: &str, body: &str) {
    notify(app, title, body);
    let settings = app.state::<AppState>().settings();
    let (t, b) = (title.to_string(), body.to_string());
    tauri::async_runtime::spawn(async move {
        discord(&settings, &format!("**{t}** — {b}")).await;
    });
}

/// Post a message to the user's Discord webhook, if configured.
pub async fn discord(settings: &Settings, content: &str) {
    if !settings.discord_enabled {
        return;
    }
    let url = settings.discord_webhook.trim();
    if !url.starts_with("https://discord.com/api/webhooks/") && !url.starts_with("https://discordapp.com/api/webhooks/") {
        return;
    }
    let client = reqwest::Client::new();
    let _ = client
        .post(url)
        .json(&serde_json::json!({ "content": content, "username": "Lowdy" }))
        .send()
        .await;
}

use tauri::Manager;
