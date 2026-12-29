//! Small self-contained helpers: TOTP codes, desktop + Discord notifications.

use crate::error::{fail, Res};
use crate::state::AppState;
use crate::vault::Settings;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

type HmacSha1 = Hmac<Sha1>;

/// The bare key from what people paste: the key itself or a whole otpauth:// link.
pub fn totp_secret(input: &str) -> String {
    let s = input.trim();
    if s.to_ascii_lowercase().starts_with("otpauth:") {
        if let Some(q) = s.split_once('?').map(|x| x.1) {
            if let Some(v) = q.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("secret")).map(|x| x.1)) {
                return v.to_string();
            }
        }
    }
    s.to_string()
}

/// Current 6-digit TOTP code for a base32 secret (RFC 6238, 30s step).
/// Used only to show the person a code to type — never auto-submitted.
pub fn totp_now(secret_b32: &str) -> Res<(String, u64)> {
    let cleaned: String = totp_secret(secret_b32).chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '=')).collect();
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
        let _ = discord(&settings, &format!("**{t}**: {b}")).await;
    });
}

/// Post a message to the user's Discord webhook, if configured.
pub async fn discord(settings: &Settings, content: &str) -> Res<()> {
    if !settings.discord_enabled {
        return Ok(());
    }
    let url = settings.discord_webhook.trim();
    let ok = ["", "ptb.", "canary."].iter().any(|h| url.starts_with(&format!("https://{h}discord.com/api/webhooks/")))
        || url.starts_with("https://discordapp.com/api/webhooks/");
    if !ok {
        return fail("That isn't a Discord webhook URL. It should start with https://discord.com/api/webhooks/");
    }
    let resp = reqwest::Client::new()
        .post(url)
        .timeout(std::time::Duration::from_secs(15))
        // Names can contain @everyone; never let an alert ping people.
        .json(&serde_json::json!({ "content": content, "username": "Lowdy", "allowed_mentions": { "parse": [] } }))
        .send()
        .await
        .map_err(|e| crate::error::AppError::Http(e.without_url()))?;
    if !resp.status().is_success() {
        return fail(format!("Discord refused the message (HTTP {}). Check the webhook URL.", resp.status().as_u16()));
    }
    Ok(())
}

use tauri::Manager;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pasted_totp_keys() {
        assert_eq!(totp_secret("otpauth://totp/Roblox:me?secret=JBSWY3DPEHPK3PXP&issuer=Roblox"), "JBSWY3DPEHPK3PXP");
        for s in ["JBSWY3DPEHPK3PXP", "jbsw y3dp ehpk 3pxp", "MFRGG===", "otpauth://totp/x?issuer=a&secret=MFRGG%3D%3D%3D".trim_end_matches("%3D%3D%3D")] {
            assert!(totp_now(s).is_ok(), "{s}");
        }
        assert!(totp_now("not a key!").is_err());
    }
}
