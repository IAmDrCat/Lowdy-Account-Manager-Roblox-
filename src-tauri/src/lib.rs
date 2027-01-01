mod bitwarden;
mod clipboard;
mod commands;
mod error;
mod extras;
mod launcher;
mod passkey;
mod platform;
mod roblox;
mod sessions;
mod state;
mod updater;
mod vault;

use state::AppState;
use std::sync::atomic::Ordering;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use vault::Vault;

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            // Clear any throwaway sign-in profiles left over from a previous run.
            let _ = std::fs::remove_dir_all(dir.join("tmp-login"));
            app.manage(AppState::new(Vault::new(&dir)));
            // Roblox replaces sessions from time to time; keep the new ones.
            let handle = app.handle().clone();
            app.state::<AppState>().rbx.on_rotate(move |old, new| handle.state::<AppState>().cookie_replaced(old, new));
            // Started by Windows: stay in the tray, unless a password is needed.
            if std::env::args().any(|a| a == "--hidden") && !app.state::<AppState>().vault.lock().unwrap().needs_password() {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            app.manage(updater::UpdateState::default());

            let show = MenuItem::with_id(app, "show", "Open Lowdy", true, None::<&str>)?;
            let tile = MenuItem::with_id(app, "tile", "Arrange Roblox windows", true, None::<&str>)?;
            let close_all = MenuItem::with_id(app, "close_all", "Close all Roblox clients", true, None::<&str>)?;
            let lock = MenuItem::with_id(app, "lock", "Lock vault", true, None::<&str>)?;
            let panic = MenuItem::with_id(app, "panic", "Panic: close all & lock", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Lowdy", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &tile, &close_all, &lock, &panic, &sep, &quit])?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("Lowdy")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, ev| match ev.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    other => {
                        let _ = app.emit("tray-action", other.to_string());
                    }
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            sessions::start_watchdog(app.handle().clone());
            updater::start(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let st = window.state::<AppState>();
                if st.minimize_to_tray.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    window.app_handle().exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::vault_status,
            commands::vault_create,
            commands::vault_unlock,
            commands::vault_lock,
            commands::reset_vault,
            commands::vault_change_password,
            commands::get_snapshot,
            commands::add_account_cookie,
            commands::add_account_browser,
            commands::add_account_login,
            commands::relogin_account,
            commands::save_passkey,
            commands::login_passkey,
            commands::forget_login,
            commands::open_account_browser,
            commands::import_cookies,
            commands::import_ram,
            commands::bitwarden_status,
            commands::bitwarden_install,
            commands::bitwarden_login,
            commands::bitwarden_read,
            commands::bitwarden_sign_in,
            commands::bitwarden_done,
            commands::refresh_accounts,
            commands::update_accounts,
            commands::reorder_accounts,
            commands::remove_accounts,
            commands::rotate_session,
            commands::create_folder,
            commands::update_folder,
            commands::delete_folder,
            commands::resolve_target,
            commands::resolve_user,
            commands::add_game,
            commands::set_game_favorite,
            commands::remove_game,
            commands::search_games,
            commands::refresh_games,
            commands::list_servers,
            commands::launch,
            commands::cancel_launches,
            commands::kill_session,
            commands::close_all_roblox,
            commands::clear_sessions,
            commands::tile_windows,
            commands::minimize_windows,
            commands::focus_session,
            commands::refresh_presence,
            commands::open_external,
            commands::update_settings,
            commands::export_backup,
            commands::import_backup,
            commands::save_preset,
            commands::delete_preset,
            commands::run_preset,
            commands::set_totp,
            commands::clear_totp,
            commands::totp_code,
            commands::panic_button,
            commands::mark_attention,
            commands::open_payouts,
            commands::test_notification,
            commands::clear_browser_session,
            updater::check_update,
            updater::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Lowdy");
}
