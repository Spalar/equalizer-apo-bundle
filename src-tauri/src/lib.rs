//! Unelevated installed host. The bootstrap has a separate IPC allowlist.
mod tray;
use eqapo_core::{ json::{ self, Json }, logging::JsonLogger, ApoMode, SimEngine };
use eqapo_win::{ installer, object, registry_win::{ self as native, Registry }, Request };
use serde_json::{ json as value, Value };
use std::sync::{ Mutex, OnceLock };
use tauri::{ Manager, WebviewWindowBuilder, WebviewUrl };
pub fn log(event: &str, detail: Json) {
    static LOG: OnceLock<JsonLogger> = OnceLock::new();
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        LOG.get_or_init(||
            JsonLogger::new(std::path::PathBuf::from(base).join("EqApoModern/logs"))
        ).log(event, detail)
    }
}

pub fn input(method: &str, path: &str, request: &tauri::ipc::Request<'_>) -> String {
    let tauri::ipc::InvokeBody::Json(args) = request.body() else { return "null".into() };
    eqapo_win::ipc_input(method, path, args.get("body").map(Value::to_string))
}

struct Host {
    sim: Option<SimEngine>,
    wizard: Json,
}

impl Host {
    fn handle(&mut self, r: Request, raw: &str) -> Result<Json, String> {
        if let Some(sim) = &self.sim {
            return eqapo_win::simulate(sim, r);
        }
        match r {
            Request::Health =>
                Ok(
                    object([
                        ("ok", json::b(true)),
                        ("service", json::s("eqapo-modern")),
                    ])
                ),
            Request::Read => native::eq(),
            Request::Write(_) => {
                native::invoke("write", raw)?;
                log("config_write", Json::Null);
                native::eq()
            }
            Request::Devices => Registry.devices(),
            Request::Apply(id, _, _, _) => {
                native::invoke("apply", raw)?;
                log("fx_apply", json::s(&id));
                log("scm_restart", json::s(&id));
                Registry.devices()
            }
            Request::WizardStatus => {
                if let Some(session) = native::current_session()? {
                    self.wizard = object([
                        ("device_id", Json::Str(session.device_id)),
                        ("mode", json::s(ApoMode::wizard_order()[session.mode_index].as_str())),
                        ("phase", json::s(session.phase.as_str())),
                        ("error", Json::Null),
                    ]);
                } else if self.wizard.get("phase").and_then(Json::as_str) == Some("eq") {
                    self.wizard = Json::Null;
                }
                Ok(self.wizard.clone())
            }
            Request::Wizard(action, id) => {
                let id = id.or(native::current_session()?.map(|s| s.device_id));
                let code = native::invoke("wizard", raw)?;
                let phase = match action.as_str() {
                    "cancel" => "restored",
                    "confirm_heard" => "saved",
                    _ if code == 13 => "failed",
                    _ => "eq",
                };
                let device = id
                    .map(Json::Str)
                    .or_else(|| self.wizard.get("device_id").cloned())
                    .unwrap_or(Json::Null);
                let mode = ApoMode::wizard_order()[(code - 10).clamp(0, 2) as usize];
                self.wizard = object([
                    ("device_id", device),
                    ("mode", json::s(mode.as_str())),
                    ("phase", json::s(phase)),
                    (
                        "error",
                        if code == 13 {
                            json::s("No mode worked. Previous settings restored.")
                        } else {
                            Json::Null
                        },
                    ),
                ]);
                log("wizard", self.wizard.clone());
                Ok(self.wizard.clone())
            }
            Request::TrayStatus => tray::status(None, None),
            Request::Tray(bypass, launch) => tray::status(bypass, launch),
            Request::Exit => Ok(object([("session_alive", json::b(false))])),
        }
    }
}
#[tauri::command]
async fn ui_ipc(app: tauri::AppHandle, method: String, path: String,
    request: tauri::ipc::Request<'_>) -> Result<Value, ()> {
    let raw = input(&method, &path, &request);
    Ok(tauri::async_runtime::spawn_blocking(move || {
            let (status, result) = eqapo_win::dispatch(&method, &path, &raw, |r| {
                let exit = matches!(r, Request::Exit);
                let result = app
                    .state::<Mutex<Host>>()
                    .lock()
                    .map_err(|_| "Host unavailable")?
                    .handle(r, &raw)?;
                if exit {
                    app.exit(0);
                }
                Ok(result)
            });
            value!({"status":status,"body":serde_json::from_str::<Value>(&result.stringify()).unwrap_or(Value::Null)})
        }).await
        .unwrap_or_else(|_| value!({"status":500,"body":{"error":"Host unavailable"}})))
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    installer::require_unelevated()?;
    if std::env::args().any(|s| s == "--uninstall") {
        native::startup(Some(false))?;
        return Ok(());
    }
    let sim = std::env::args()
        .any(|s| s == "--backend=sim")
        .then(SimEngine::new);
    tauri::Builder::default()
        .manage(Mutex::new(Host { sim, wizard: Json::Null }))
        .invoke_handler(tauri::generate_handler![ui_ipc])
        .setup(|app| {
            let page = if std::env::args().any(|s| s == "--wizard") {
                "index.html?wizard=1"
            } else {
                "index.html"
            };
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App(page.into()))
                .title("Equalizer APO Modern")
                .inner_size(960.0, 680.0)
                .build()?;
            let hide = window.clone();
            window.on_window_event(move |event| (
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = hide.hide();
                }
            ));
            tray::install(app)?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}
