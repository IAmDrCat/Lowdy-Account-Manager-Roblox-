//! Finds the person's own Roblox logins in their Bitwarden vault.
//!
//! Everything goes through Bitwarden's official command-line tool (`bw`), so
//! Lowdy never implements Bitwarden's encryption or talks to its servers. The
//! first sign-in happens in a terminal window that `bw` itself controls. After
//! that Lowdy only passes on the master password to unlock the vault, asks for
//! items that mention Roblox, and locks the vault again.

use crate::error::{fail, AppError, Res};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

/// Variable that hands `bw` the master password. An environment variable, not
/// an argument, because other programs can list a process's arguments.
const PASSWORD_VAR: &str = "LOWDY_BW_PASSWORD";

/// A Roblox login from the vault. It stays on the Rust side; the window only
/// gets a `LoginInfo`.
#[derive(Clone)]
pub struct FoundLogin {
    pub id: String,
    pub name: String,
    pub username: String,
    pub password: Zeroizing<String>,
    pub totp: Option<Zeroizing<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginInfo {
    pub id: String,
    pub name: String,
    pub username: String,
    pub has_totp: bool,
    /// The Lowdy account with this username, if there is one.
    pub account_id: Option<String>,
}

#[derive(Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// "missing" (no `bw` on this PC), "unauthenticated", "locked" or "unlocked".
    pub status: String,
    pub email: Option<String>,
    pub server: Option<String>,
}

// ------------------------------------------------------------- finding bw

/// `bw` on PATH, or where the usual installers put it. Those are checked too
/// because a program keeps the PATH it started with, so a fresh install
/// wouldn't be found until Lowdy restarts.
pub fn find() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for (var, sub) in [
        ("LOCALAPPDATA", r"Microsoft\WinGet\Links"),
        ("ProgramFiles", r"WinGet\Links"),
        ("APPDATA", "npm"),
        ("ProgramData", r"chocolatey\bin"),
    ] {
        if let Some(base) = std::env::var_os(var) {
            dirs.push(Path::new(&base).join(sub));
        }
    }
    // Without the right to make symlinks, winget leaves `bw` in its package folder.
    for (var, sub) in [("LOCALAPPDATA", r"Microsoft\WinGet\Packages"), ("ProgramFiles", r"WinGet\Packages")] {
        if let Some(base) = std::env::var_os(var) {
            dirs.extend(winget_packages(&Path::new(&base).join(sub)));
        }
    }
    let names: &[&str] = if cfg!(windows) { &["bw.exe", "bw.cmd"] } else { &["bw"] };
    // Relative PATH entries would run whatever sits in the current folder.
    dirs.iter().filter(|d| d.is_absolute()).flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

/// Bitwarden's folders among winget's packages, like
/// `Bitwarden.CLI_Microsoft.Winget.Source_8wekyb3d8bbwe`.
fn winget_packages(packages: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(packages) else { return vec![] };
    let ours = |e: &std::fs::DirEntry| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        name == "bitwarden.cli" || name.starts_with("bitwarden.cli_")
    };
    entries.flatten().filter(ours).map(|e| e.path()).collect()
}

fn found() -> Res<PathBuf> {
    find().ok_or_else(|| AppError::Msg("Bitwarden's command-line tool isn't installed.".into()))
}

// ------------------------------------------------------------- running bw

#[derive(Deserialize)]
struct Reply {
    success: bool,
    message: Option<String>,
    #[serde(default)]
    data: serde_json::Value,
}

/// The answer in `bw --response` output: one line of JSON.
fn parse_reply(out: &str) -> Res<serde_json::Value> {
    let reply = out.lines().rev().find_map(|l| serde_json::from_str::<Reply>(l.trim()).ok());
    match reply {
        Some(r) if r.success => Ok(r.data),
        Some(r) => fail(format!("Bitwarden: {}", r.message.filter(|m| !m.is_empty()).unwrap_or_else(|| "something went wrong.".into()))),
        None => fail("Bitwarden's command-line tool didn't give an answer Lowdy understands. Try updating it."),
    }
}

async fn run(bw: &Path, args: &[&str], env: &[(&str, &str)]) -> Res<serde_json::Value> {
    let mut cmd = tokio::process::Command::new(bw);
    cmd.args(args)
        .args(["--response", "--nointeraction"])
        .env_remove("BW_SESSION")
        .envs(env.iter().copied())
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let out = tokio::time::timeout(Duration::from_secs(90), cmd.output())
        .await
        .map_err(|_| AppError::Msg("Bitwarden took too long to answer. Try again.".into()))??;
    let text = Zeroizing::new(String::from_utf8_lossy(&out.stdout).into_owned());
    Zeroizing::new(out.stdout).zeroize();
    parse_reply(&text)
}

fn parse_status(data: &serde_json::Value) -> Status {
    let t = &data["template"];
    let text = |k: &str| t[k].as_str().map(String::from);
    Status { status: text("status").unwrap_or_else(|| "unauthenticated".into()), email: text("userEmail"), server: text("serverUrl") }
}

pub async fn status() -> Res<Status> {
    match find() {
        Some(bw) => Ok(parse_status(&run(&bw, &["status"], &[]).await?)),
        None => Ok(Status { status: "missing".into(), ..Default::default() }),
    }
}

// ------------------------------------------------------- install & sign in

/// Run a command in its own terminal window and wait for the window to close.
/// It stays open after an error so the person can read it.
async fn in_terminal(title: &str, command: String) -> Res<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
        let mut cmd = tokio::process::Command::new("cmd.exe");
        // With /s, cmd drops the outer quotes and runs the rest as it stands.
        cmd.raw_arg(format!(r#"/d /s /c "title {title}& {command} || pause""#))
            .env_remove("BW_SESSION")
            .creation_flags(CREATE_NEW_CONSOLE);
        cmd.status().await?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (title, command);
        fail("This only works on Windows.")
    }
}

pub async fn install() -> Res<()> {
    in_terminal("Install Bitwarden CLI", "winget install --id Bitwarden.CLI --exact --source winget".into()).await
}

/// The server address to give `bw`, or `None` when it isn't a safe one.
fn server_url(input: &str) -> Option<String> {
    let url: tauri::Url = input.trim().parse().ok()?;
    let ok = url.scheme() == "https" && url.host_str().is_some() && url.username().is_empty() && url.password().is_none();
    ok.then(|| url.as_str().trim_end_matches('/').to_string())
}

/// Sign in to Bitwarden in a terminal window. The person types their email,
/// master password and any codes straight into Bitwarden's own tool.
pub async fn login(server: &str) -> Res<Status> {
    let bw = found()?;
    let Some(server) = server_url(server) else {
        return fail("Enter your Bitwarden server's address, starting with https://");
    };
    run(&bw, &["config", "server", &server], &[]).await?;
    in_terminal("Sign in to Bitwarden", format!(r#"call "{}" login"#, bw.display())).await?;
    let s = status().await?;
    if s.status == "unauthenticated" {
        return fail("You're not signed in to Bitwarden yet.");
    }
    Ok(s)
}

// ----------------------------------------------------------- reading logins

/// Unlock the vault, read the Roblox logins and lock it again. The second value
/// is false when Bitwarden couldn't be reached and the logins may be out of date.
pub async fn read(password: &str) -> Res<(Vec<FoundLogin>, bool)> {
    read_with(&found()?, password).await
}

async fn read_with(bw: &Path, password: &str) -> Res<(Vec<FoundLogin>, bool)> {
    let unlocked = run(bw, &["unlock", "--passwordenv", PASSWORD_VAR], &[(PASSWORD_VAR, password)]).await?;
    let session = Zeroizing::new(unlocked["raw"].as_str().unwrap_or_default().to_string());
    if session.is_empty() {
        return fail("Bitwarden didn't unlock. Try again.");
    }
    let env = [("BW_SESSION", session.as_str())];
    let synced = run(bw, &["sync"], &env).await.is_ok();
    // Only items that mention Roblox leave Bitwarden.
    let items = run(bw, &["list", "items", "--search", "roblox"], &env).await;
    let _ = run(bw, &["lock"], &env).await;
    Ok((roblox_logins(items?), synced))
}

/// Whether a saved website address is roblox.com or one of its subdomains.
fn is_roblox(uri: &str) -> bool {
    let uri = uri.trim();
    let url = if uri.contains("://") { uri.parse::<tauri::Url>() } else { format!("https://{uri}").parse() };
    let Ok(url) = url else { return false };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    url.host_str().is_some_and(|h| h == "roblox.com" || h.ends_with(".roblox.com"))
}

/// The logins for roblox.com. The search also matches things like a Roblox
/// forum or a note, and those passwords must never be sent to Roblox: an item
/// counts if one of its websites is roblox.com, or if it has no website at all.
fn roblox_logins(mut data: serde_json::Value) -> Vec<FoundLogin> {
    #[derive(Deserialize)]
    struct Item {
        id: String,
        #[serde(default)]
        name: Option<String>,
        login: Option<Login>,
    }
    #[derive(Deserialize)]
    struct Login {
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<Zeroizing<String>>,
        #[serde(default)]
        totp: Option<Zeroizing<String>>,
        #[serde(default)]
        uris: Option<Vec<Uri>>,
    }
    #[derive(Deserialize)]
    struct Uri {
        #[serde(default)]
        uri: Option<String>,
    }

    let list = match data["data"].take() {
        serde_json::Value::Array(a) => a,
        _ => vec![],
    };
    let mut out: Vec<FoundLogin> = Vec::new();
    for item in list.into_iter().filter_map(|v| serde_json::from_value::<Item>(v).ok()) {
        let Some(login) = item.login else { continue };
        let uris: Vec<String> = login.uris.unwrap_or_default().into_iter().filter_map(|u| u.uri).filter(|u| !u.trim().is_empty()).collect();
        if !uris.is_empty() && !uris.iter().any(|u| is_roblox(u)) {
            continue;
        }
        let username = login.username.unwrap_or_default().trim().to_string();
        let Some(password) = login.password.filter(|p| !p.is_empty()) else { continue };
        // The same login saved twice only needs one try.
        if username.is_empty() || out.iter().any(|o| o.username.eq_ignore_ascii_case(&username) && o.password == password) {
            continue;
        }
        out.push(FoundLogin {
            id: item.id,
            name: item.name.unwrap_or_default(),
            username,
            password,
            totp: login.totp.filter(|t| !t.trim().is_empty()),
        });
    }
    out.sort_by_key(|l| l.username.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, user: &str, pass: &str, uris: &[&str]) -> serde_json::Value {
        let uris: Vec<_> = uris.iter().map(|u| json!({ "match": null, "uri": u })).collect();
        json!({ "object": "item", "id": id, "name": format!("Roblox {id}"), "type": 1, "login": { "uris": uris, "username": user, "password": pass, "totp": null } })
    }

    #[test]
    fn knows_roblox_addresses() {
        for u in ["https://www.roblox.com/login", "roblox.com", "http://roblox.com", "https://create.roblox.com/x", "WWW.ROBLOX.COM"] {
            assert!(is_roblox(u), "{u}");
        }
        for u in ["https://roblox.com.evil.example", "https://notroblox.com", "https://example.com/roblox.com", "https://roblox.com@evil.example", "androidapp://com.roblox.client", ""] {
            assert!(!is_roblox(u), "{u}");
        }
    }

    #[test]
    fn keeps_only_roblox_logins() {
        let data = json!({ "object": "list", "data": [
            item("a", "Zed", "p1", &["https://www.roblox.com/login"]),
            item("b", "forum", "p2", &["https://robloxforum.example"]),
            item("c", "Amy", "p3", &[]),
            item("d", "zed", "p1", &["https://roblox.com"]),
            item("e", "nopass", "", &["https://roblox.com"]),
            item("f", "both", "p4", &["https://example.com", "roblox.com"]),
            json!({ "id": "g", "name": "Roblox note", "type": 2, "notes": "x" }),
            json!({ "id": "h", "name": "Roblox", "type": 1, "login": { "username": null, "password": null, "uris": null } }),
        ]});
        let users: Vec<String> = roblox_logins(data).into_iter().map(|l| l.username).collect();
        assert_eq!(users, ["Amy", "both", "Zed"]);
    }

    #[test]
    fn reads_answers_from_bw() {
        // Copied from bw 2025.12.0.
        let out = "{\"success\":true,\"data\":{\"object\":\"template\",\"template\":{\"serverUrl\":null,\"lastSync\":null,\"status\":\"unauthenticated\"}}}";
        assert_eq!(parse_status(&parse_reply(out).unwrap()), Status { status: "unauthenticated".into(), email: None, server: None });
        let e = parse_reply("{\"success\":false,\"message\":\"You are not logged in.\"}").unwrap_err();
        assert_eq!(e.to_string(), "Bitwarden: You are not logged in.");
        assert!(parse_reply("").is_err());
    }

    #[test]
    fn finds_wingets_package_folder() {
        let dir = std::env::temp_dir().join(format!("lowdy-winget-{}", uuid::Uuid::new_v4()));
        let ours = dir.join("Bitwarden.CLI_Microsoft.Winget.Source_8wekyb3d8bbwe");
        for d in [&ours, &dir.join("Bitwarden.CLIENT_x"), &dir.join("Other.Tool_x")] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert_eq!(winget_packages(&dir), [ours]);
        assert!(winget_packages(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_server_addresses() {
        assert_eq!(server_url(" https://vault.bitwarden.eu/ ").as_deref(), Some("https://vault.bitwarden.eu"));
        for u in ["http://vault.example.com", "vault.example.com", "https://a:b@example.com", "& calc"] {
            assert!(server_url(u).is_none(), "{u}");
        }
    }

    /// The whole exchange, against a stand-in for `bw`.
    #[cfg(unix)]
    #[tokio::test]
    async fn unlocks_reads_and_locks_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lowdy-bw-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let bw = dir.join("bw");
        let log = dir.join("log");
        std::fs::write(&bw, format!(r#"#!/bin/sh
echo "$1 ${{BW_SESSION:-none}}" >> "{log}"
case "$1" in
  unlock) if [ "$LOWDY_BW_PASSWORD" = right ]; then echo '{{"success":true,"data":{{"object":"message","raw":"KEY"}}}}'; else echo '{{"success":false,"message":"Invalid master password."}}'; exit 1; fi;;
  list) echo '{{"success":true,"data":{{"object":"list","data":[{{"id":"1","name":"Roblox","login":{{"username":"me","password":"pw","totp":"ABC","uris":[{{"uri":"roblox.com"}}]}}}}]}}}}';;
  sync) echo '{{"success":false,"message":"offline"}}'; exit 1;;
  *) echo '{{"success":true}}';;
esac
"#, log = log.display())).unwrap();
        std::fs::set_permissions(&bw, std::fs::Permissions::from_mode(0o755)).unwrap();

        let wrong = read_with(&bw, "wrong").await.err().unwrap().to_string();
        assert_eq!(wrong, "Bitwarden: Invalid master password.");
        std::fs::remove_file(&log).unwrap();
        let (found, synced) = read_with(&bw, "right").await.unwrap();
        assert!(!synced);
        assert_eq!((found[0].username.as_str(), found[0].password.as_str()), ("me", "pw"));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "unlock none\nsync KEY\nlist KEY\nlock KEY\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
