//! Encrypted on-disk storage for accounts, folders, games and settings.
//!
//! The whole data set is serialized to JSON and sealed with XChaCha20-Poly1305.
//! The 256-bit key comes from one of:
//!   * `password` – Argon2id over the master password (nothing secret on disk)
//!   * `os`       – a random key wrapped with Windows DPAPI (tied to the Windows user)
//!   * `plain`    – a random key stored next to the data (dev builds on non-Windows only)

use crate::error::{fail, now_ms, AppError, Res};
use crate::launcher::Target;
use crate::platform;
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

const AAD: &[u8] = b"rodeck-vault-v1";
const DPAPI_ENTROPY: &[u8] = b"Lowdy vault key v1";

// ---------------------------------------------------------------- data model

#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct AccountMeta {
    pub id: String,
    pub user_id: u64,
    pub username: String,
    pub display_name: String,
    pub alias: String,
    pub notes: String,
    pub folder: Option<String>,
    pub tags: Vec<String>,
    pub color: Option<String>,
    pub favorite: bool,
    pub auto_rejoin: bool,
    pub added_at: u64,
    pub last_launched: Option<u64>,
    pub last_checked: Option<u64>,
    pub session_ok: Option<bool>,
    pub has_login: bool,
    pub robux: Option<i64>,
    pub premium: Option<bool>,
    pub avatar_url: Option<String>,
    pub order: i64,
    pub has_totp: bool,
    /// Compact Robux history: [timestamp_ms, robux] points, newest last.
    pub robux_history: Vec<[i64; 2]>,
    /// Account was last seen hitting the "confirm you're human" lock.
    pub needs_attention: bool,
    /// The Windows passkey saved for this account, if Lowdy made one. This is
    /// only its public id; the key itself stays in Windows.
    pub passkey_id: Option<String>,
    /// Browser profile this account signed in to Roblox with, if it was in one
    /// of Lowdy's windows.
    pub browser_dir: Option<String>,
    /// When this account last signed in through Lowdy.
    pub login_at: Option<u64>,
    /// Total time its clients have been open.
    pub play_secs: u64,
}

impl AccountMeta {
    pub fn label(&self) -> String {
        if !self.alias.trim().is_empty() {
            self.alias.clone()
        } else {
            self.username.clone()
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct LoginCreds {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Account {
    #[serde(flatten)]
    pub meta: AccountMeta,
    pub cookie: String,
    /// Optional saved credentials for re-login when the cookie expires.
    /// Lives only inside the encrypted vault and is never sent anywhere but roblox.com.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginCreds>,
    /// Optional base32 TOTP secret for an authenticator the user owns. Used only
    /// to display the current code for the person to type; never auto-submitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp_secret: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub color: String,
    pub order: i64,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Game {
    pub place_id: u64,
    pub universe_id: Option<u64>,
    pub name: String,
    pub creator: String,
    pub icon_url: Option<String>,
    pub favorite: bool,
    pub last_played: Option<u64>,
    pub playing: Option<u64>,
    /// Total client time spent in this game across all accounts.
    pub play_secs: u64,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub multi_roblox: bool,
    pub launch_delay_secs: u32,
    pub rename_windows: bool,
    pub low_priority: bool,
    pub auto_rejoin: bool,
    pub rejoin_on_disconnect: bool,
    pub rejoin_after_minutes: u32,
    pub auto_lock_minutes: u32,
    pub minimize_to_tray: bool,
    pub presence_interval_secs: u32,
    pub accent: String,
    pub theme: String,
    pub density: String,
    pub view: String,
    pub last_target: String,
    pub notifications: bool,
    pub discord_webhook: String,
    pub discord_enabled: bool,
    pub auto_update: bool,
    /// Frame rate cap written to Roblox's own settings before a launch. 0 = leave alone.
    pub fps_limit: u32,
    /// The cap Roblox had before Lowdy changed it, to put back when the limit is turned off.
    pub fps_original: Option<i64>,
    /// Keep Roblox's shared cookie file locked so clients don't swap accounts on teleport.
    pub teleport_fix: bool,
    pub minimize_clients: bool,
    pub start_with_windows: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            multi_roblox: true,
            launch_delay_secs: 8,
            rename_windows: true,
            low_priority: false,
            auto_rejoin: true,
            rejoin_on_disconnect: true,
            rejoin_after_minutes: 3,
            auto_lock_minutes: 0,
            minimize_to_tray: false,
            presence_interval_secs: 45,
            accent: "#e5396b".into(),
            theme: "raspberry".into(),
            density: "comfortable".into(),
            view: "grid".into(),
            last_target: String::new(),
            notifications: true,
            discord_webhook: String::new(),
            discord_enabled: false,
            auto_update: true,
            fps_limit: 0,
            fps_original: None,
            teleport_fix: false,
            minimize_clients: false,
            start_with_windows: false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub account_ids: Vec<String>,
    pub target: Option<Target>,
    pub target_label: String,
    pub tile: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct HistoryEntry {
    pub at: u64,
    pub account_id: String,
    pub account: String,
    pub target: Option<Target>,
    pub target_label: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct VaultData {
    pub accounts: Vec<Account>,
    pub folders: Vec<Folder>,
    pub games: Vec<Game>,
    pub settings: Settings,
    pub history: Vec<HistoryEntry>,
    pub presets: Vec<Preset>,
}

impl VaultData {
    pub fn account(&self, id: &str) -> Res<&Account> {
        self.accounts.iter().find(|a| a.meta.id == id).ok_or_else(|| AppError::Msg("Account not found.".into()))
    }
    pub fn account_mut(&mut self, id: &str) -> Res<&mut Account> {
        self.accounts.iter_mut().find(|a| a.meta.id == id).ok_or_else(|| AppError::Msg("Account not found.".into()))
    }
    pub fn push_history(&mut self, e: HistoryEntry) {
        self.history.insert(0, e);
        self.history.truncate(300);
    }
    pub fn touch_game(&mut self, place_id: u64) {
        if let Some(g) = self.games.iter_mut().find(|g| g.place_id == place_id) {
            g.last_played = Some(now_ms());
        }
    }
}

// ---------------------------------------------------------------- file format

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Password,
    Os,
    Plain,
}

#[derive(Serialize, Deserialize)]
struct KdfParams {
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt: String,
}

#[derive(Serialize, Deserialize)]
struct VaultFile {
    format: String,
    version: u32,
    mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    kdf: Option<KdfParams>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    nonce: String,
    data: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub exists: bool,
    pub unlocked: bool,
    pub mode: Option<Mode>,
    pub os_protection_available: bool,
}

type Key = Zeroizing<[u8; 32]>;

fn derive_key(password: &str, salt: &[u8], m: u32, t: u32, p: u32) -> Res<Key> {
    let params = Params::new(m, t, p, Some(32)).map_err(|e| AppError::Msg(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|e| AppError::Msg(e.to_string()))?;
    Ok(key)
}

fn random_key() -> Key {
    let mut k = Zeroizing::new([0u8; 32]);
    rand::thread_rng().fill_bytes(k.as_mut());
    k
}

fn seal(key: &Key, plaintext: &[u8]) -> Res<(String, String)> {
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad: AAD })
        .map_err(|_| AppError::Msg("Encryption failed.".into()))?;
    Ok((B64.encode(nonce), B64.encode(ct)))
}

fn open_sealed(key: &Key, nonce_b64: &str, data_b64: &str) -> Option<Zeroizing<Vec<u8>>> {
    let nonce = B64.decode(nonce_b64).ok()?;
    let ct = B64.decode(data_b64).ok()?;
    if nonce.len() != 24 {
        return None;
    }
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    cipher
        .decrypt(XNonce::from_slice(&nonce), Payload { msg: &ct, aad: AAD })
        .ok()
        .map(Zeroizing::new)
}

/// Encrypt arbitrary bytes with a password (used for portable backups).
pub fn encrypt_with_password(password: &str, plaintext: &[u8]) -> Res<Vec<u8>> {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let (m, t, p) = (65536, 3, 1);
    let key = derive_key(password, &salt, m, t, p)?;
    let (nonce, data) = seal(&key, plaintext)?;
    let file = VaultFile {
        format: "rodeck-backup".into(),
        version: 1,
        mode: Mode::Password,
        kdf: Some(KdfParams { m_cost: m, t_cost: t, p_cost: p, salt: B64.encode(salt) }),
        key: None,
        nonce,
        data,
    };
    Ok(serde_json::to_vec_pretty(&file)?)
}

pub fn decrypt_with_password(password: &str, bytes: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    let file: VaultFile = serde_json::from_slice(bytes).map_err(|_| AppError::Msg("That isn't a Lowdy backup file.".into()))?;
    let kdf = file.kdf.ok_or_else(|| AppError::Msg("Backup is missing key data.".into()))?;
    let salt = B64.decode(&kdf.salt).map_err(|_| AppError::Msg("Corrupt backup.".into()))?;
    let key = derive_key(password, &salt, kdf.m_cost, kdf.t_cost, kdf.p_cost)?;
    open_sealed(&key, &file.nonce, &file.data).ok_or_else(|| AppError::Msg("Wrong backup password.".into()))
}

// ---------------------------------------------------------------- vault

pub struct Vault {
    path: PathBuf,
    key: Option<Key>,
    mode: Option<Mode>,
    kdf: Option<KdfParams>,
    pub data: Option<VaultData>,
}

impl Vault {
    pub fn new(dir: &Path) -> Self {
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join("vault.rodeck");
        let mut v = Self { path, key: None, mode: None, kdf: None, data: None };
        v.mode = v.read_file().ok().map(|f| f.mode);
        v
    }

    fn bak(&self) -> PathBuf {
        self.path.with_extension("rodeck.bak")
    }

    /// Read the vault file, or the copy from the save before it when the main
    /// file is missing or unreadable (a crash or power cut during a save).
    fn read_file(&self) -> Res<VaultFile> {
        let load = |p: &Path| -> Res<VaultFile> { Ok(serde_json::from_slice(&std::fs::read(p)?)?) };
        load(&self.path).or_else(|e| load(&self.bak()).map_err(|_| e))
    }

    pub fn status(&self) -> VaultStatus {
        VaultStatus {
            exists: self.path.exists() || self.bak().exists(),
            unlocked: self.data.is_some(),
            mode: self.mode,
            os_protection_available: platform::OS_PROTECTION,
        }
    }

    pub fn needs_password(&self) -> bool {
        self.mode == Some(Mode::Password)
    }

    pub fn data(&self) -> Res<&VaultData> {
        self.data.as_ref().ok_or(AppError::Locked)
    }
    pub fn data_mut(&mut self) -> Res<&mut VaultData> {
        self.data.as_mut().ok_or(AppError::Locked)
    }

    fn set_key_for(&mut self, password: Option<&str>) -> Res<()> {
        match password.filter(|p| !p.is_empty()) {
            Some(pw) => {
                if pw.chars().count() < 6 {
                    return fail("Use a master password of at least 6 characters.");
                }
                let mut salt = [0u8; 16];
                rand::thread_rng().fill_bytes(&mut salt);
                let (m, t, p) = (65536, 3, 1);
                self.key = Some(derive_key(pw, &salt, m, t, p)?);
                self.kdf = Some(KdfParams { m_cost: m, t_cost: t, p_cost: p, salt: B64.encode(salt) });
                self.mode = Some(Mode::Password);
            }
            None => {
                self.key = Some(random_key());
                self.kdf = None;
                self.mode = Some(if platform::OS_PROTECTION { Mode::Os } else { Mode::Plain });
            }
        }
        Ok(())
    }

    /// Create a brand-new vault. `None` password = protect with the Windows account.
    pub fn create(&mut self, password: Option<&str>) -> Res<()> {
        if self.path.exists() || self.bak().exists() {
            return fail("A vault already exists.");
        }
        self.set_key_for(password)?;
        self.data = Some(VaultData::default());
        self.save()
    }

    pub fn unlock(&mut self, password: Option<&str>) -> Res<()> {
        if self.data.is_some() {
            return Ok(());
        }
        let file = self.read_file()?;
        let key: Key = match file.mode {
            Mode::Password => {
                let pw = password.filter(|p| !p.is_empty()).ok_or_else(|| AppError::Msg("Enter your master password.".into()))?;
                let kdf = file.kdf.as_ref().ok_or_else(|| AppError::Msg("Vault is missing key data.".into()))?;
                let salt = B64.decode(&kdf.salt).map_err(|_| AppError::Msg("Corrupt vault.".into()))?;
                derive_key(pw, &salt, kdf.m_cost, kdf.t_cost, kdf.p_cost)?
            }
            Mode::Os => {
                let wrapped = B64.decode(file.key.as_deref().unwrap_or_default()).map_err(|_| AppError::Msg("Corrupt vault.".into()))?;
                let raw = Zeroizing::new(platform::unprotect(&wrapped, DPAPI_ENTROPY)?);
                let mut k = Zeroizing::new([0u8; 32]);
                if raw.len() != 32 {
                    return fail("Corrupt vault key.");
                }
                k.copy_from_slice(&raw);
                k
            }
            Mode::Plain => {
                let raw = Zeroizing::new(B64.decode(file.key.as_deref().unwrap_or_default()).map_err(|_| AppError::Msg("Corrupt vault.".into()))?);
                let mut k = Zeroizing::new([0u8; 32]);
                if raw.len() != 32 {
                    return fail("Corrupt vault key.");
                }
                k.copy_from_slice(&raw);
                k
            }
        };
        let plain = open_sealed(&key, &file.nonce, &file.data).ok_or_else(|| {
            AppError::Msg(if file.mode == Mode::Password { "Wrong master password." } else { "The vault couldn't be decrypted." }.into())
        })?;
        let data: VaultData = serde_json::from_slice(&plain)?;
        self.key = Some(key);
        self.mode = Some(file.mode);
        self.kdf = file.kdf;
        self.data = Some(data);
        Ok(())
    }

    /// Delete the vault file and return to the first-run state. Irreversible.
    pub fn reset(&mut self) -> Res<()> {
        self.lock();
        for ext in ["rodeck", "rodeck.bak", "tmp"] {
            let p = self.path.with_extension(ext);
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
        if self.path.exists() {
            std::fs::remove_file(&self.path)?;
        }
        self.mode = None;
        self.kdf = None;
        Ok(())
    }

    pub fn lock(&mut self) {
        if let Some(d) = self.data.as_mut() {
            for a in d.accounts.iter_mut() {
                a.cookie.zeroize();
                if let Some(l) = a.login.as_mut() {
                    l.password.zeroize();
                }
                if let Some(t) = a.totp_secret.as_mut() {
                    t.zeroize();
                }
            }
        }
        self.data = None;
        self.key = None; // Zeroizing wipes the key
    }

    pub fn change_password(&mut self, new_password: Option<&str>) -> Res<()> {
        if self.data.is_none() {
            return Err(AppError::Locked);
        }
        self.set_key_for(new_password)?;
        self.save()?;
        // The previous copy still opens with the old password.
        let _ = std::fs::remove_file(self.bak());
        Ok(())
    }

    /// Check a password against the open vault without changing anything.
    pub fn verify_password(&self, password: &str) -> Res<bool> {
        match (self.mode, &self.kdf, &self.key) {
            (Some(Mode::Password), Some(kdf), Some(key)) => {
                let salt = B64.decode(&kdf.salt).map_err(|_| AppError::Msg("Corrupt vault.".into()))?;
                let k = derive_key(password, &salt, kdf.m_cost, kdf.t_cost, kdf.p_cost)?;
                Ok(k.as_ref() == key.as_ref())
            }
            _ => Ok(true),
        }
    }

    pub fn save(&self) -> Res<()> {
        let data = self.data.as_ref().ok_or(AppError::Locked)?;
        let key = self.key.as_ref().ok_or(AppError::Locked)?;
        let plain = Zeroizing::new(serde_json::to_vec(data)?);
        let (nonce, sealed) = seal(key, &plain)?;
        let stored_key = match self.mode {
            Some(Mode::Os) => Some(B64.encode(platform::protect(key.as_ref(), DPAPI_ENTROPY)?)),
            Some(Mode::Plain) => Some(B64.encode(key.as_ref())),
            _ => None,
        };
        let file = VaultFile {
            format: "rodeck-vault".into(),
            version: 1,
            mode: self.mode.unwrap_or(Mode::Plain),
            kdf: self.kdf.as_ref().map(|k| KdfParams { m_cost: k.m_cost, t_cost: k.t_cost, p_cost: k.p_cost, salt: k.salt.clone() }),
            key: stored_key,
            nonce,
            data: sealed,
        };
        let bytes = serde_json::to_vec_pretty(&file)?;
        let tmp = self.path.with_extension("tmp");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            // Reach the disk before replacing the old file.
            f.sync_all()?;
        }
        // Don't replace a good copy with a damaged vault.
        if std::fs::read(&self.path).is_ok_and(|b| serde_json::from_slice::<VaultFile>(&b).is_ok()) {
            let _ = std::fs::copy(&self.path, self.bak());
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rodeck-test-{}", uuid::Uuid::new_v4()));
        let mut v = Vault::new(&dir);
        v.create(Some("hunter22")).unwrap();
        v.data_mut().unwrap().accounts.push(Account { meta: AccountMeta { username: "alt1".into(), ..Default::default() }, cookie: "SECRET".into(), login: None, totp_secret: None });
        v.save().unwrap();
        let raw = std::fs::read_to_string(dir.join("vault.rodeck")).unwrap();
        assert!(!raw.contains("SECRET") && !raw.contains("alt1"));
        v.lock();
        assert!(v.unlock(Some("wrong-pass")).is_err());
        v.unlock(Some("hunter22")).unwrap();
        assert_eq!(v.data().unwrap().accounts[0].cookie, "SECRET");
        assert!(v.verify_password("hunter22").unwrap());
        v.change_password(None).unwrap();
        v.lock();
        let mut v2 = Vault::new(&dir);
        v2.unlock(None).unwrap();
        assert_eq!(v2.data().unwrap().accounts[0].meta.username, "alt1");

        // A damaged vault opens from the copy of the save before it.
        v2.save().unwrap();
        v2.lock();
        std::fs::write(dir.join("vault.rodeck"), [0u8; 64]).unwrap();
        let mut v3 = Vault::new(&dir);
        assert!(v3.status().exists && v3.mode.is_some());
        v3.unlock(None).unwrap();
        assert_eq!(v3.data().unwrap().accounts[0].cookie, "SECRET");
        v3.save().unwrap();
        v3.change_password(Some("newpass1")).unwrap();
        assert!(!v3.bak().exists());

        let b = encrypt_with_password("backup1", b"hello").unwrap();
        assert_eq!(&decrypt_with_password("backup1", &b).unwrap()[..], b"hello");
        assert!(decrypt_with_password("nope!!", &b).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
