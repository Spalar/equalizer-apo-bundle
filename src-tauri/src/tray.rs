//! Tray and opt-in per-user startup. No executable path comes from IPC.
use super::*;
use tauri::{ menu::{ Menu, MenuItem }, tray::TrayIconBuilder };
pub fn status(bypass: Option<bool>, launch: Option<bool>) -> Result<Json, String> {
    let mut eq = native::eq()?;
    if let Some(bypass) = bypass.filter(|b| eq.get("enabled").and_then(Json::as_bool) == Some(*b)) {
        if bypass {
            let v = eq.as_obj_mut().ok_or("Invalid EQ")?;
            v.remove("curve");
            v.remove("write_ms");
            v.insert("enabled".into(), json::b(false));
            native::invoke("write", &eq.stringify())?;
        } else {
            native::invoke("restore", "{}")?;
        }
        eq = native::eq()?;
        log("config_write", json::s("tray"));
    }
    let enabled = native::startup(launch)?;
    let run = if enabled {
        format!("\"{}\"", installer::installed()?.join(installer::FILES[1]).display())
    } else {
        String::new()
    };
    Ok(
        object([
            ("bypass", json::b(eq.get("enabled").and_then(Json::as_bool) == Some(false))),
            ("launch_at_startup", json::b(enabled)),
            ("run_value", Json::Str(run)),
            ("session_alive", json::b(true)),
        ])
    )
}

pub fn install(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open equalizer", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "exit", "Exit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().expect("Embedded icon").clone())
        .menu(&menu)
        .on_menu_event(|app, event| {
            match event.id.as_ref() {
                "open" => if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
                "exit" => app.exit(0),
                _ => {}
            }
        })
        .build(app)?;
    Ok(())
}
