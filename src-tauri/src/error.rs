use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Msg(String),
    #[error("The vault is locked. Unlock Lowdy first.")]
    Locked,
    #[error("This account's session has expired. Log in to it again.")]
    SessionExpired,
    #[error("Roblox wants to check it's you on this account. Open it in the browser from Lowdy, finish the check, then try again.")]
    NeedsCheck,
    #[error("Roblox is rate-limiting requests. Wait a few seconds and try again.")]
    RateLimited,
    #[error("Network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("File error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Data error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("App error: {0}")]
    Tauri(#[from] tauri::Error),
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type Res<T> = Result<T, AppError>;

pub fn fail<T>(msg: impl Into<String>) -> Res<T> {
    Err(AppError::Msg(msg.into()))
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
