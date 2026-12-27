//! Thin async client for the Roblox web APIs Lowdy needs.

use crate::error::{fail, AppError, Res};
use reqwest::header::{HeaderMap, HeaderValue, COOKIE, ORIGIN, REFERER, USER_AGENT};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub struct Rbx {
    http: reqwest::Client,
    csrf: Mutex<HashMap<u64, String>>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AuthUser {
    pub id: u64,
    pub name: String,
    pub display_name: String,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Presence {
    pub user_presence_type: u8,
    pub last_location: Option<String>,
    pub place_id: Option<u64>,
    pub root_place_id: Option<u64>,
    pub game_id: Option<String>,
    pub universe_id: Option<u64>,
    pub user_id: u64,
    pub last_online: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Server {
    pub id: String,
    pub max_players: u32,
    pub playing: u32,
    pub fps: Option<f64>,
    pub ping: Option<f64>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerPage {
    pub data: Vec<Server>,
    pub next_page_cursor: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct GameDetails {
    pub universe_id: u64,
    pub root_place_id: u64,
    pub name: String,
    pub creator: String,
    pub playing: u64,
    pub visits: u64,
    pub max_players: u32,
    pub icon_url: Option<String>,
}

/// Roblox's half of a passkey request. `options` is WebAuthn JSON in a string.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyStart {
    #[serde(alias = "creationOptions", alias = "authenticationOptions")]
    pub options: String,
    pub session_id: String,
}

fn key(cookie: &str) -> u64 {
    let mut h = DefaultHasher::new();
    cookie.hash(&mut h);
    h.finish()
}

/// Pull a readable message out of a Roblox error body.
fn roblox_error(status: StatusCode, body: &str) -> AppError {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v["errors"][0]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .map(String::from)
        })
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("Roblox returned HTTP {}", status.as_u16()));
    AppError::Msg(msg)
}

impl Rbx {
    pub fn new() -> Self {
        let mut h = HeaderMap::new();
        h.insert(USER_AGENT, HeaderValue::from_static(UA));
        h.insert("Accept", HeaderValue::from_static("application/json"));
        let http = reqwest::Client::builder()
            .default_headers(h)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("http client");
        Self { http, csrf: Mutex::new(HashMap::new()) }
    }

    /// Send a request, transparently handling Roblox's CSRF token handshake.
    async fn send(&self, cookie: Option<&str>, method: Method, url: &str, body: Option<&Value>, referer: Option<&str>) -> Res<reqwest::Response> {
        for attempt in 0..2 {
            let mut rb = self
                .http
                .request(method.clone(), url)
                .header(REFERER, referer.unwrap_or("https://www.roblox.com/"))
                .header(ORIGIN, "https://www.roblox.com");
            if let Some(c) = cookie {
                rb = rb.header(COOKIE, format!(".ROBLOSECURITY={c}"));
                if method != Method::GET {
                    if let Some(t) = self.csrf.lock().unwrap().get(&key(c)) {
                        rb = rb.header("x-csrf-token", t.clone());
                    }
                }
            }
            rb = match body {
                Some(b) => rb.json(b),
                None if method != Method::GET => rb.header("Content-Type", "application/json").body(""),
                None => rb,
            };
            let resp = rb.send().await?;
            let status = resp.status();
            if status == StatusCode::FORBIDDEN {
                if let (Some(c), Some(t)) = (cookie, resp.headers().get("x-csrf-token")) {
                    if let Ok(t) = t.to_str() {
                        self.csrf.lock().unwrap().insert(key(c), t.to_string());
                        if attempt == 0 {
                            continue;
                        }
                    }
                }
            }
            if status == StatusCode::UNAUTHORIZED && cookie.is_some() {
                return Err(AppError::SessionExpired);
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                return Err(AppError::RateLimited);
            }
            return Ok(resp);
        }
        fail("Roblox rejected the request (CSRF).")
    }

    async fn json<T: DeserializeOwned>(&self, cookie: Option<&str>, method: Method, url: &str, body: Option<&Value>) -> Res<T> {
        let resp = self.send(cookie, method, url, body, None).await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(roblox_error(status, &text));
        }
        Ok(resp.json::<T>().await?)
    }

    // ------------------------------------------------------------ accounts

    pub async fn authenticated(&self, cookie: &str) -> Res<AuthUser> {
        self.json(Some(cookie), Method::GET, "https://users.roblox.com/v1/users/authenticated", None).await
    }

    pub async fn robux(&self, cookie: &str, user_id: u64) -> Res<i64> {
        let v: Value = self
            .json(Some(cookie), Method::GET, &format!("https://economy.roblox.com/v1/users/{user_id}/currency"), None)
            .await?;
        Ok(v["robux"].as_i64().unwrap_or(0))
    }

    pub async fn premium(&self, cookie: &str, user_id: u64) -> Res<bool> {
        let v: Value = self
            .json(Some(cookie), Method::GET, &format!("https://premiumfeatures.roblox.com/v1/users/{user_id}/validate-membership"), None)
            .await?;
        Ok(v.as_bool().unwrap_or(false))
    }

    pub async fn headshots(&self, user_ids: &[u64]) -> Res<HashMap<u64, String>> {
        let mut out = HashMap::new();
        for chunk in user_ids.chunks(100) {
            let ids = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
            let url = format!("https://thumbnails.roblox.com/v1/users/avatar-headshot?userIds={ids}&size=150x150&format=Png&isCircular=false");
            let v: Value = self.json(None, Method::GET, &url, None).await?;
            for item in v["data"].as_array().cloned().unwrap_or_default() {
                if let (Some(id), Some(img)) = (item["targetId"].as_u64(), item["imageUrl"].as_str()) {
                    out.insert(id, img.to_string());
                }
            }
        }
        Ok(out)
    }

    pub async fn presence(&self, cookie: &str, user_ids: &[u64]) -> Res<Vec<Presence>> {
        let v: Value = self
            .json(Some(cookie), Method::POST, "https://presence.roblox.com/v1/presence/users", Some(&json!({ "userIds": user_ids })))
            .await?;
        Ok(serde_json::from_value(v["userPresences"].clone()).unwrap_or_default())
    }

    pub async fn user_id_by_name(&self, username: &str) -> Res<(u64, String)> {
        let v: Value = self
            .json(None, Method::POST, "https://users.roblox.com/v1/usernames/users", Some(&json!({ "usernames": [username], "excludeBannedUsers": true })))
            .await?;
        let u = &v["data"][0];
        match u["id"].as_u64() {
            Some(id) => Ok((id, u["name"].as_str().unwrap_or(username).to_string())),
            None => fail(format!("No Roblox user named \"{username}\".")),
        }
    }

    /// One-time ticket that lets the Roblox client log in as this account.
    pub async fn auth_ticket(&self, cookie: &str, place_id: Option<u64>) -> Res<String> {
        let referer = match place_id {
            Some(p) => format!("https://www.roblox.com/games/{p}/"),
            None => "https://www.roblox.com/home".to_string(),
        };
        let resp = self
            .send(Some(cookie), Method::POST, "https://auth.roblox.com/v1/authentication-ticket/", None, Some(&referer))
            .await?;
        if let Some(t) = resp.headers().get("rbx-authentication-ticket").and_then(|h| h.to_str().ok()) {
            return Ok(t.to_string());
        }
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        Err(roblox_error(status, &text))
    }

    /// Attempt a username/password login against Roblox's official endpoint.
    ///
    /// Returns `Some(cookie)` only when Roblox signs the account straight in.
    /// Returns `None` when Roblox responds with a challenge — a 2-step
    /// verification prompt or the "confirm you're human" captcha — which must be
    /// completed by the person in a real Roblox window. Lowdy never answers
    /// those challenges itself.
    pub async fn login(&self, username: &str, password: &str) -> Res<Option<String>> {
        self.login_with(&json!({ "ctype": "Username", "cvalue": username, "password": password })).await
    }

    async fn login_with(&self, body: &Value) -> Res<Option<String>> {
        let url = "https://auth.roblox.com/v2/login";
        let mut token = String::new();
        for attempt in 0..2 {
            let mut rb = self
                .http
                .post(url)
                .header(REFERER, "https://www.roblox.com/login")
                .header(ORIGIN, "https://www.roblox.com")
                .json(body);
            if !token.is_empty() {
                rb = rb.header("x-csrf-token", token.as_str());
            }
            let resp = rb.send().await?;
            let status = resp.status();

            // CSRF handshake: first call is refused with the token to use.
            if status == StatusCode::FORBIDDEN {
                if attempt == 0 {
                    if let Some(t) = resp.headers().get("x-csrf-token").and_then(|h| h.to_str().ok()) {
                        token = t.to_string();
                        continue;
                    }
                }
                // A challenge (captcha / human check) rides on a 403 with a
                // rblx-challenge header. Hand it to the browser rather than
                // treating it as a wrong password.
                if resp.headers().get("rblx-challenge-id").is_some() {
                    return Ok(None);
                }
                let text = resp.text().await.unwrap_or_default();
                return Err(roblox_error(status, &text));
            }

            if status.is_success() {
                // Straight sign-in: the fresh session arrives as a Set-Cookie.
                for v in resp.headers().get_all("set-cookie") {
                    if let Ok(s) = v.to_str() {
                        if let Some(rest) = s.strip_prefix(".ROBLOSECURITY=") {
                            let val = rest.split(';').next().unwrap_or("").trim().to_string();
                            if val.len() > 50 {
                                return Ok(Some(val));
                            }
                        }
                    }
                }
                // Success-shaped but no cookie means a 2-step prompt is waiting.
                return Ok(None);
            }

            let text = resp.text().await.unwrap_or_default();
            return Err(roblox_error(status, &text));
        }
        Ok(None)
    }

    // ------------------------------------------------------------ passkeys

    /// Ask Roblox for a passkey sign-in challenge. No account is needed yet.
    pub async fn passkey_login_start(&self) -> Res<PasskeyStart> {
        let mut token = String::new();
        loop {
            let mut rb = self
                .http
                .post("https://auth.roblox.com/v1/passkey/StartAuthentication")
                .header(REFERER, "https://www.roblox.com/login")
                .header(ORIGIN, "https://www.roblox.com")
                .json(&json!({}));
            if !token.is_empty() {
                rb = rb.header("x-csrf-token", token.as_str());
            }
            let resp = rb.send().await?;
            let status = resp.status();
            if status == StatusCode::FORBIDDEN && token.is_empty() {
                if let Some(t) = resp.headers().get("x-csrf-token").and_then(|h| h.to_str().ok()).filter(|t| !t.is_empty()) {
                    token = t.to_string();
                    continue;
                }
            }
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(roblox_error(status, &text));
            }
            return Ok(resp.json().await?);
        }
    }

    /// Finish a passkey sign-in. Like `login`, returns `None` when Roblox wants
    /// the person to complete another step.
    pub async fn passkey_login_finish(&self, session_id: &str, response: &str) -> Res<Option<String>> {
        // Same order as Roblox's login page: the signed answer, then the session.
        self.login_with(&json!({ "ctype": "Passkey", "cvalue": response, "password": session_id })).await
    }

    /// Start adding a passkey to an account. Returns `None` when Roblox first
    /// wants the person to confirm it's them (password, email code or 2-step).
    pub async fn passkey_create_start(&self, cookie: &str) -> Res<Option<PasskeyStart>> {
        let body = json!({ "isSilentUpgrade": false });
        match self.passkey_post(cookie, "StartRegistration", &body).await? {
            Some(resp) => Ok(Some(resp.json().await?)),
            None => Ok(None),
        }
    }

    /// Returns false when Roblox wants the person to confirm it's them first.
    pub async fn passkey_create_finish(&self, cookie: &str, session_id: &str, nickname: &str, response: &str) -> Res<bool> {
        let body = json!({ "sessionId": session_id, "credentialNickname": nickname, "attestationResponse": response });
        Ok(self.passkey_post(cookie, "FinishRegistration", &body).await?.is_some())
    }

    /// Ids of every passkey on the account.
    pub async fn passkey_ids(&self, cookie: &str) -> Res<Vec<String>> {
        let v: Value = self
            .json(Some(cookie), Method::POST, "https://auth.roblox.com/v1/passkey/ListCredentials", Some(&json!({ "all": true })))
            .await?;
        Ok(v["credentials"].as_array().into_iter().flatten().filter_map(|c| c["credentialID"].as_str()).map(String::from).collect())
    }

    async fn passkey_post(&self, cookie: &str, action: &str, body: &Value) -> Res<Option<reqwest::Response>> {
        let url = format!("https://auth.roblox.com/v1/passkey/{action}");
        let resp = self.send(Some(cookie), Method::POST, &url, Some(body), Some("https://www.roblox.com/my/account")).await?;
        if resp.headers().get("rblx-challenge-id").is_some() {
            return Ok(None);
        }
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(roblox_error(status, &text));
        }
        Ok(Some(resp))
    }

    /// Signs the account out everywhere else and returns a fresh cookie.
    pub async fn rotate_cookie(&self, cookie: &str) -> Res<String> {
        let resp = self
            .send(Some(cookie), Method::POST, "https://www.roblox.com/authentication/signoutfromallsessionsandreauthenticate", None, None)
            .await?;
        for v in resp.headers().get_all("set-cookie") {
            if let Ok(s) = v.to_str() {
                if let Some(rest) = s.strip_prefix(".ROBLOSECURITY=") {
                    let val = rest.split(';').next().unwrap_or("").to_string();
                    if !val.is_empty() {
                        return Ok(val);
                    }
                }
            }
        }
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        Err(roblox_error(status, &text))
    }

    // ------------------------------------------------------------ games

    pub async fn universe_of(&self, place_id: u64) -> Res<u64> {
        let v: Value = self
            .json(None, Method::GET, &format!("https://apis.roblox.com/universes/v1/places/{place_id}/universe"), None)
            .await?;
        v["universeId"].as_u64().ok_or_else(|| AppError::Msg(format!("Place {place_id} wasn't found.")))
    }

    pub async fn games(&self, universe_ids: &[u64]) -> Res<Vec<GameDetails>> {
        if universe_ids.is_empty() {
            return Ok(vec![]);
        }
        let ids = universe_ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        let v: Value = self.json(None, Method::GET, &format!("https://games.roblox.com/v1/games?universeIds={ids}"), None).await?;
        let icons: Value = self
            .json(
                None,
                Method::GET,
                &format!("https://thumbnails.roblox.com/v1/games/icons?universeIds={ids}&returnPolicy=PlaceHolder&size=150x150&format=Png&isCircular=false"),
                None,
            )
            .await
            .unwrap_or(Value::Null);
        let icon_map: HashMap<u64, String> = icons["data"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|i| Some((i["targetId"].as_u64()?, i["imageUrl"].as_str()?.to_string())))
            .collect();
        Ok(v["data"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|g| {
                let uid = g["id"].as_u64().unwrap_or(0);
                GameDetails {
                    universe_id: uid,
                    root_place_id: g["rootPlaceId"].as_u64().unwrap_or(0),
                    name: g["name"].as_str().unwrap_or("Unknown game").to_string(),
                    creator: g["creator"]["name"].as_str().unwrap_or("").to_string(),
                    playing: g["playing"].as_u64().unwrap_or(0),
                    visits: g["visits"].as_u64().unwrap_or(0),
                    max_players: g["maxPlayers"].as_u64().unwrap_or(0) as u32,
                    icon_url: icon_map.get(&uid).cloned(),
                }
            })
            .collect())
    }

    pub async fn game_for_place(&self, place_id: u64) -> Res<GameDetails> {
        let uid = self.universe_of(place_id).await?;
        let mut g = self.games(&[uid]).await?;
        let mut d = g.pop().ok_or_else(|| AppError::Msg("Game not found.".into()))?;
        if d.root_place_id == 0 {
            d.root_place_id = place_id;
        }
        Ok(d)
    }

    pub async fn search_games(&self, query: &str) -> Res<Vec<GameDetails>> {
        let session = uuid::Uuid::new_v4();
        let url = format!(
            "https://apis.roblox.com/search-api/omni-search?searchQuery={}&sessionId={session}&pageType=all",
            urlencoding::encode(query)
        );
        let v: Value = self.json(None, Method::GET, &url, None).await?;
        let mut ids = Vec::new();
        for group in v["searchResults"].as_array().cloned().unwrap_or_default() {
            if group["contentGroupType"].as_str() != Some("Game") {
                continue;
            }
            for c in group["contents"].as_array().cloned().unwrap_or_default() {
                if let Some(u) = c["universeId"].as_u64() {
                    ids.push(u);
                }
            }
        }
        ids.truncate(30);
        self.games(&ids).await
    }

    pub async fn servers(&self, place_id: u64, cursor: Option<&str>, descending: bool) -> Res<ServerPage> {
        let mut url = format!(
            "https://games.roblox.com/v1/games/{place_id}/servers/Public?sortOrder={}&limit=100&excludeFullGames=false",
            if descending { "Desc" } else { "Asc" }
        );
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            url.push_str(&format!("&cursor={}", urlencoding::encode(c)));
        }
        self.json(None, Method::GET, &url, None).await
    }

    /// Resolve a roblox.com/share?code=… link. Needs any logged-in account.
    pub async fn resolve_share_link(&self, cookie: &str, code: &str, link_type: &str) -> Res<Value> {
        self.json(
            Some(cookie),
            Method::POST,
            "https://apis.roblox.com/sharelinks/v1/resolve-link",
            Some(&json!({ "linkId": code, "linkType": link_type })),
        )
        .await
    }
}
