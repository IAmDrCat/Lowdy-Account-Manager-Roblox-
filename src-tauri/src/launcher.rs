//! Turning user input into a launch target, and a target into a Roblox launch URI.

use crate::error::{fail, now_ms, Res};
use crate::roblox::Rbx;
use rand::Rng;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Target {
    /// A game, optionally a specific server (job id).
    Place { place_id: u64, job_id: Option<String> },
    /// A private/VIP server via its link code or access code.
    Private { place_id: u64, link_code: Option<String>, access_code: Option<String> },
    /// Join whatever server this user is in.
    Follow { user_id: u64, username: Option<String> },
    /// Just open the Roblox app signed in as the account.
    App,
}

impl Target {
    pub fn place_id(&self) -> Option<u64> {
        match self {
            Target::Place { place_id, .. } | Target::Private { place_id, .. } => Some(*place_id),
            _ => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Target::Place { place_id, job_id: Some(j) } => format!("Place {place_id} · server {}", short_job(j)),
            Target::Place { place_id, .. } => format!("Place {place_id}"),
            Target::Private { place_id, .. } => format!("Private server · place {place_id}"),
            Target::Follow { user_id, username } => format!("Following {}", username.clone().unwrap_or_else(|| user_id.to_string())),
            Target::App => "Roblox app".into(),
        }
    }

    /// Same target without the specific server (used when a server is gone).
    pub fn without_job(&self) -> Target {
        match self {
            Target::Place { place_id, .. } => Target::Place { place_id: *place_id, job_id: None },
            t => t.clone(),
        }
    }
}

/// First part of a server id, for labels.
pub fn short_job(job: &str) -> String {
    job.chars().take(8).collect()
}

pub fn is_job_id(s: &str) -> bool {
    uuid::Uuid::try_parse(s).is_ok() && s.len() == 36
}

fn cap(re: &str, s: &str) -> Option<String> {
    Regex::new(re).ok()?.captures(s).and_then(|c| c.get(1)).map(|m| m.as_str().to_string())
}

/// What the parser could tell from the text alone.
enum Parsed {
    Done(Target),
    Share { code: String, kind: String },
    Username(String),
}

fn parse(input: &str) -> Option<Parsed> {
    // Links copied from chats and ro.blox.com wrap the real one in %-encoding.
    let decoded = if input.to_ascii_lowercase().contains("%3d") { urlencoding::decode(input).map(|d| d.into_owned()).unwrap_or_else(|_| input.into()) } else { input.into() };
    let s = decoded.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("app") || s.eq_ignore_ascii_case("home") {
        return Some(Parsed::Done(Target::App));
    }
    if let Ok(id) = s.parse::<u64>() {
        return Some(Parsed::Done(Target::Place { place_id: id, job_id: None }));
    }
    // "123456 0f1e2d3c-…" — place id followed by a job id
    if let (Some(p), Some(j)) = (cap(r"^(\d+)[\s,/]+", s), cap(r"([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})", s)) {
        if let Ok(place_id) = p.parse() {
            return Some(Parsed::Done(Target::Place { place_id, job_id: Some(j) }));
        }
    }
    if let Some(name) = s.strip_prefix('@').or_else(|| s.strip_prefix("user:")) {
        return Some(Parsed::Username(name.trim().to_string()));
    }
    if s.contains("/share") {
        if let Some(code) = cap(r"[?&]code=([A-Za-z0-9_-]+)", s) {
            let kind = cap(r"[?&]type=([A-Za-z]+)", s).unwrap_or_else(|| "Server".into());
            return Some(Parsed::Share { code, kind });
        }
    }
    let place = cap(r"(?i)/games/(\d+)", s).or_else(|| cap(r"(?i)placeId=(\d+)", s));
    if let Some(p) = place.and_then(|p| p.parse::<u64>().ok()) {
        if let Some(code) = cap(r"(?i)privateServerLinkCode=([\w-]+)", s) {
            return Some(Parsed::Done(Target::Private { place_id: p, link_code: Some(code), access_code: None }));
        }
        if let Some(code) = cap(r"(?i)[?&]linkCode=([\w-]+)", s) {
            return Some(Parsed::Done(Target::Private { place_id: p, link_code: Some(code), access_code: None }));
        }
        if let Some(code) = cap(r"(?i)[?&]accessCode=([\w-]+)", s) {
            return Some(Parsed::Done(Target::Private { place_id: p, link_code: None, access_code: Some(code) }));
        }
        let job = cap(r"(?i)(?:gameInstanceId|jobId|gameId)=([0-9a-fA-F-]{36})", s);
        return Some(Parsed::Done(Target::Place { place_id: p, job_id: job }));
    }
    if let Some(uid) = cap(r"(?i)/users/(\d+)", s).and_then(|u| u.parse().ok()) {
        return Some(Parsed::Done(Target::Follow { user_id: uid, username: None }));
    }
    if Regex::new(r"^[A-Za-z0-9_]{3,20}$").unwrap().is_match(s) {
        return Some(Parsed::Username(s.to_string()));
    }
    None
}

/// Resolve free-form input (ID, link, share link, @username) into a target.
pub async fn resolve(rbx: &Rbx, input: &str, any_cookie: Option<&str>) -> Res<Target> {
    match parse(input) {
        Some(Parsed::Done(t)) => Ok(t),
        Some(Parsed::Username(name)) => {
            let (id, real) = rbx.user_id_by_name(&name).await?;
            Ok(Target::Follow { user_id: id, username: Some(real) })
        }
        Some(Parsed::Share { code, kind }) => {
            let cookie = match any_cookie {
                Some(c) => c,
                None => return fail("Add an account first. Share links can only be opened while signed in."),
            };
            let v = rbx.resolve_share_link(cookie, &code, &kind).await?;
            let ps = &v["privateServerInviteData"];
            if let Some(place_id) = ps["placeId"].as_u64() {
                return Ok(Target::Private {
                    place_id,
                    link_code: ps["linkCode"].as_str().map(String::from),
                    access_code: None,
                });
            }
            for key in ["experienceDetailsInviteData", "experienceInviteData"] {
                if let Some(place_id) = v[key]["placeId"].as_u64() {
                    let job = v[key]["instanceId"].as_str().map(String::from);
                    return Ok(Target::Place { place_id, job_id: job });
                }
            }
            if let Some(place_id) = find_u64(&v, "placeId") {
                return Ok(Target::Place { place_id, job_id: None });
            }
            fail("That share link is invalid or has expired.")
        }
        None => fail("Lowdy couldn't read that. Paste a game link, a place ID, a private server link, or @username."),
    }
}

fn find_u64(v: &Value, key: &str) -> Option<u64> {
    match v {
        Value::Object(m) => m.get(key).and_then(|x| x.as_u64()).or_else(|| m.values().find_map(|x| find_u64(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_u64(x, key)),
        _ => None,
    }
}

pub fn new_tracker() -> String {
    let mut rng = rand::thread_rng();
    format!("{}{}", rng.gen_range(100000..130000u32), rng.gen_range(100000..900000u32))
}

/// Build the roblox-player: URI the Roblox launcher understands.
/// `tracker` is a random id that ends up on the client's command line, which is
/// how Lowdy tells which client belongs to which account.
pub fn launch_uri(ticket: &str, target: &Target, tracker: &str) -> String {
    let launch_time = now_ms();
    let base = "https://assetgame.roblox.com/game/PlaceLauncher.ashx";
    let launcher_url = match target {
        Target::Place { place_id, job_id: None } => Some(format!(
            "{base}?request=RequestGame&browserTrackerId={tracker}&placeId={place_id}&isPlayTogetherGame=false"
        )),
        Target::Place { place_id, job_id: Some(job) } => Some(format!(
            "{base}?request=RequestGameJob&browserTrackerId={tracker}&placeId={place_id}&gameId={job}&isPlayTogetherGame=false"
        )),
        Target::Private { place_id, link_code, access_code } => Some(format!(
            "{base}?request=RequestPrivateGame&placeId={place_id}&accessCode={}&linkCode={}",
            access_code.clone().unwrap_or_default(),
            link_code.clone().unwrap_or_default()
        )),
        Target::Follow { user_id, .. } => Some(format!("{base}?request=RequestFollowUser&userId={user_id}")),
        Target::App => None,
    };
    match launcher_url {
        Some(url) => format!(
            "roblox-player:1+launchmode:play+gameinfo:{ticket}+launchtime:{launch_time}+placelauncherurl:{}+browsertrackerid:{tracker}+robloxLocale:en_us+gameLocale:en_us+channel:+LaunchExp:InApp",
            urlencoding::encode(&url)
        ),
        None => format!(
            "roblox-player:1+launchmode:app+gameinfo:{ticket}+launchtime:{launch_time}+browsertrackerid:{tracker}+robloxLocale:en_us+gameLocale:en_us"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(s: &str) -> Target {
        match parse(s) {
            Some(Parsed::Done(t)) => t,
            _ => panic!("not parsed: {s}"),
        }
    }

    #[test]
    fn parses_inputs() {
        assert_eq!(done("920587237"), Target::Place { place_id: 920587237, job_id: None });
        assert_eq!(
            done("https://www.roblox.com/games/2753915549/Blox-Fruits"),
            Target::Place { place_id: 2753915549, job_id: None }
        );
        assert_eq!(
            done("https://www.roblox.com/games/start?placeId=123&gameInstanceId=0f1e2d3c-1111-2222-3333-444455556666"),
            Target::Place { place_id: 123, job_id: Some("0f1e2d3c-1111-2222-3333-444455556666".into()) }
        );
        assert_eq!(
            done("123 0f1e2d3c-1111-2222-3333-444455556666"),
            Target::Place { place_id: 123, job_id: Some("0f1e2d3c-1111-2222-3333-444455556666".into()) }
        );
        assert_eq!(
            done("https://www.roblox.com/games/606849621/Jailbreak?privateServerLinkCode=ABC123"),
            Target::Private { place_id: 606849621, link_code: Some("ABC123".into()), access_code: None }
        );
        assert_eq!(done("https://www.roblox.com/users/1/profile"), Target::Follow { user_id: 1, username: None });
        assert!(matches!(parse("@builderman"), Some(Parsed::Username(n)) if n == "builderman"));
        assert!(matches!(parse("https://www.roblox.com/share?code=abc123&type=Server"), Some(Parsed::Share { .. })));
        assert!(parse("hello world!!").is_none());
        assert_eq!(
            done("https://ro.blox.com/Ebh5?af_dp=roblox%3A%2F%2FplaceId%3D123%26gameInstanceId%3D0f1e2d3c-1111-2222-3333-444455556666"),
            Target::Place { place_id: 123, job_id: Some("0f1e2d3c-1111-2222-3333-444455556666".into()) }
        );
        assert_eq!(done("roblox://placeId=5&linkCode=AB_1"), Target::Private { place_id: 5, link_code: Some("AB_1".into()), access_code: None });
        assert!(is_job_id("0f1e2d3c-1111-2222-3333-444455556666"));
        assert!(!is_job_id("nope") && !is_job_id("0f1e2d3c1111222233334444555566660000"));
        // Must not panic on text that isn't one byte per letter.
        assert_eq!(short_job("ééééééééé"), "éééééééé");
    }

    #[test]
    fn builds_uri() {
        let u = launch_uri("TICKET", &Target::Place { place_id: 5, job_id: None }, "123456789012");
        assert!(u.contains("browsertrackerid:123456789012"));
        assert!(u.starts_with("roblox-player:1+launchmode:play+gameinfo:TICKET+"));
        assert!(u.contains("RequestGame%26") || u.contains("RequestGame&"));
        assert!(u.contains("placeId%3D5"));
    }
}
