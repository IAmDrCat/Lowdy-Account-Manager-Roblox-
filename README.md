# Lowdy

A fast, secure multi-account manager for Roblox, written in Rust (Tauri 2).
It's a from-scratch alternative to ic3w0lf's Roblox Account Manager with a modern UI and more features.

![Accounts](images/accounts.webp)

## Features

**Accounts**
- Add accounts by logging in through a private Roblox window (Lowdy never sees your password), by pasting a `.ROBLOSECURITY` cookie, by bulk-pasting cookies, or by importing `AccountData.json` from the original Roblox Account Manager (aliases, descriptions and groups come along).
- Import from Bitwarden: *Add account > Import from Bitwarden* finds the Roblox logins in your vault and signs in to the ones you pick, one at a time. It uses Bitwarden's official command-line tool (Lowdy can install it for you), reads only logins for roblox.com, and locks the vault again afterwards. 2-step codes and human checks are left to you, in a Roblox window.
- Windows passkeys: *Save Windows passkey* on an account adds a passkey to the Windows passkey manager (Windows Hello), and *Add account > Windows passkey* signs in with one. Needs Windows 10 1903 or later with a Windows Hello PIN. Roblox usually wants to check it's you before it adds a passkey; the account's browser opens on its settings page for that. If Lowdy has the account's password saved, it's on the clipboard until that window closes, and never in clipboard history.
- Live dashboard: avatar, online / in-game / Studio status, the game each account is in, Robux, Premium, and session health.
- Logins stay fresh: Roblox replaces each session every few hours to days, and Lowdy saves the new one as soon as it arrives.
- Play time per account and per game.
- Folders (drag accounts onto them), tags, colors, favorites, aliases, notes, custom drag-to-reorder.
- Instant search across names, tags, notes and IDs, plus filters (In game, Online, Running, Auto-rejoin, Expired) and sorting.
- Multi-select (click, Ctrl-click, Shift-click, Ctrl+A) with bulk launch, move, tag, auto-rejoin, check and remove.
- "Open in browser" opens roblox.com already signed in as that account, in an isolated window. If you signed in to Roblox in a Lowdy window, that sign-in is kept and used.
- "Sign out other sessions" kills every other login for an account (e.g. if a cookie leaked) and keeps Lowdy signed in.

**Launching**
- One destination bar understands place IDs, game links, `games/start?placeId=…&gameInstanceId=…`, private server links, new `roblox.com/share?code=…` links, profile links and `@username` (follow a user).
- Mass launch with a configurable delay; each Roblox process is matched to its account.
- Multi-Roblox (several clients at once), window titles renamed to the account name, optional low CPU priority.
- Arrange all Roblox windows into a grid, minimize them all, or bring one account's window to the front.
- *Bring selected here* sends the selected accounts to the server another of your accounts is playing in.
- Presets: a saved group of accounts plus a destination, launched from the sidebar or the command palette.
- Optional frame rate limit (Roblox's own maximum frame rate setting), so many clients use less of your PC, and an experimental fix for clients that show error 773 on teleport.

**Auto-rejoin**
- Relaunches clients that close or crash, with backoff, and keeps trying through internet drops and Roblox updates.
- Detects disconnects (kicked, error 277, frozen) using Roblox presence and restarts the client after N minutes out of a game.
- Falls back to a fresh server if the original one keeps failing.

**Servers & games**
- Server browser with player bars, ping and FPS, sorting, "hide full", and paging.
- Join a specific server, join the emptiest server that fits everyone, or **spread** selected accounts across different servers.
- Game library with favorites, recents and Roblox game search.

**Security**
- Everything is in one encrypted vault (`%APPDATA%\app.rodeck.manager\vault.rodeck`), sealed with XChaCha20-Poly1305.
- Protect it with a master password (Argon2id, 64 MiB) or with your Windows account (DPAPI).
- Auto-lock after inactivity, password-encrypted backups you can restore on another PC.
- Login and browser windows load roblox.com with no access to Lowdy's internals. Cookies are only ever sent to roblox.com.

**Updates**
- Lowdy checks GitHub Releases for a new version a few seconds after it starts and every 6 hours after that.
- With *Install updates automatically* on (Settings), it installs the update by itself while no Roblox clients launched by Lowdy are running. Otherwise a banner offers *Restart & update*.
- Updates are signed, and Lowdy refuses any update that isn't signed with the project's key.

**Quality of life**
- Command palette (`Ctrl+K`), live session timers and memory use, activity log and launch history, system tray (keep running in the background), start with Windows, accent colors and compact mode.

## Build and run (Windows 10/11)

1. Install **Rust** from https://rustup.rs (accept the defaults; it installs the Visual Studio C++ build tools if they're missing).
2. Double-click **`build.bat`**. The first build takes a few minutes.
3. The installer appears in `src-tauri\target\release\bundle\nsis\`, and a portable `rodeck.exe` in `src-tauri\target\release\`.

To run in development mode with live reload of the UI: `build.bat dev`.

Manual commands, if you prefer:
```
cargo install tauri-cli --version "^2" --locked
cd src-tauri
cargo tauri dev      # run
cargo tauri build    # installer
cargo test --lib     # unit tests
```

**No Rust on your PC?** Push this folder to a GitHub repo and run the included *Build Lowdy for Windows* workflow (Actions tab). It uploads the installer as an artifact.

**UI preview without building:** serve the `ui` folder (`python -m http.server` inside it) and open it in a browser. It runs on demo data.

## Releasing an update

One-time setup: add the signing key as a repository secret named `TAURI_SIGNING_PRIVATE_KEY` (Settings > Secrets and variables > Actions). The matching public key is in `src-tauri/tauri.conf.json`. If the key is lost, installed copies can't update any more, so keep a copy somewhere safe.

For each release:
1. Raise `version` in `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`.
2. Commit and push to `main`.
3. On the Actions tab, open *Build Lowdy for Windows* and choose *Run workflow*. It builds the installer, signs it and publishes a GitHub release tagged `v<version>` with `latest.json`. Pushing a tag such as `v1.1.1` does the same. Installed copies pick it up on their next check, and the download button on [lowdy-roblox.lowdy.app](https://lowdy-roblox.lowdy.app/) points at it straight away.

## Website

The website is [lowdy-roblox.lowdy.app](https://lowdy-roblox.lowdy.app/). Its files are in https://github.com/IAmDrCat/lowdy, under `sites/lowdy-roblox`.

## Project layout

```
ui/                 Front end (plain HTML/CSS/JS, no build step)
  app.js            Views, state, actions
  api.js            Bridge to Rust (+ demo backend for browser preview)
  styles.css
src-tauri/src/
  vault.rs          Encrypted storage, data model
  roblox.rs         Roblox web API client (CSRF handling, presence, servers, tickets…)
  bitwarden.rs      Reads Roblox logins from Bitwarden through its command-line tool
  clipboard.rs      Puts a saved password on the clipboard for a moment
  passkey.rs        Windows passkeys: WebAuthn requests and the Windows API
  launcher.rs       Link parsing and roblox-player: URI building
  sessions.rs       Launch queue, process tracking, auto-rejoin watchdog
  platform.rs       Windows: multi-instance mutex, DPAPI, window titles/tiling, priority
  commands.rs       Everything the UI can call
  updater.rs        Auto-update from GitHub Releases
images/             Screenshot for this page
```

## Notes

- Close every Roblox window before enabling Multi-Roblox. Roblox client updates can break multi-instance behavior.
- Using several accounts and automation may go against Roblox's Terms of Use. Use it at your own risk.
- A `.ROBLOSECURITY` cookie is a full login. Never share one, and never paste yours into tools you don't trust.
- Lowdy is not affiliated with or endorsed by Roblox Corporation.
