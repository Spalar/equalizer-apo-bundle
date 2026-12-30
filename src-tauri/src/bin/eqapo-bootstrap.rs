#![windows_subsystem = "windows"]
//! Installer-only webview. The installed host never registers these routes.
use eqapo_modern::{ input, log };
use eqapo_win::installer::*;
use eqapo_core::json;
use serde_json::{ Value, json };
use std::sync::{ Arc, Mutex };
use tauri::{ Manager, WebviewWindowBuilder, WebviewUrl };

struct Install {
    plan: Mutex<BundleInstallPlan>,
    status: Mutex<Status>,
    cancel: Cancellation,
}

impl Install {
    fn publish(&self, s: &Status) {
        log("installer", json::s(s.stage));
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = s.clone();
    }

    fn handle(&self, method: &str, path: &str, body: &str) -> Result<Value, String> {
        let v = eqapo_win::body(body)?;
        if !v.as_obj().unwrap().is_empty() {
            return Err("Installer does not take arguments".into());
        }
        match (method, path) {
            ("GET", "/api/installer/status" | "/api/installer") => {}
            ("POST", "/api/installer/start") => {
                let mut plan = self.plan.try_lock().map_err(|_| "Installation in progress")?;
                let mut worker = Bootstrap::new(&self.cancel);
                if let Err(e) = plan.start(&mut worker, |s| self.publish(s)) {
                    if plan.status.error.is_none() {
                        return Err(e);
                    }
                }
            }
            ("POST", "/api/installer/reset") => {
                self.cancel.abort();
                let mut plan = self.plan.lock().map_err(|_| "Installer unavailable")?;
                plan.reset();
                self.cancel.reset();
                self.publish(&plan.status);
            }
            ("POST", "/api/installer/launch") => {
                let mut plan = self.plan.try_lock().map_err(|_| "Installation in progress")?;
                plan.launch(&mut Bootstrap::new(&self.cancel))?;
                self.publish(&plan.status);
            }
            _ => {
                return Err("Unknown installer operation".into());
            }
        }
        let s = self.status.lock().map_err(|_| "Installer unavailable")?;
        Ok(
            json!({"sequence":s.sequence,"present":s.present,"progress":s.progress,"stage":s.stage,"exit_code":s.exit_code,"error":s.error,"launched":s.launched,"notice":NOTICE})
        )
    }
}
#[tauri::command]
async fn ui_ipc(
    app: tauri::AppHandle,
    method: String,
    path: String,
    request: tauri::ipc::Request<'_>
) -> Result<Value, ()> {
    let raw = input(&method, &path, &request);
    let install = app.state::<Arc<Install>>().inner().clone();
    Ok(match
        tauri::async_runtime::spawn_blocking(move ||
            install.handle(&method, &path, &raw)
        ).await
    {
        Ok(Ok(v)) => json!({"status":200,"body":v}),
        Ok(Err(e)) => json!({"status":400,"body":{"error":e}}),
        Err(_) => json!({"status":500,"body":{"error":"Setup unavailable"}}),
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    require_unelevated()?;
    let mut plan = BundleInstallPlan::new(pins()?);
    plan.status.present = eqapo_win::registry_win::apo_present()?;
    let install = Arc::new(Install {
        status: Mutex::new(plan.status.clone()),
        plan: Mutex::new(plan),
        cancel: Cancellation::new()?,
    });
    tauri::Builder::default()
        .manage(install.clone())
        .invoke_handler(tauri::generate_handler![ui_ipc])
        .setup(move |app| {
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("installer".into()))
                .title("Install Equalizer APO Modern")
                .inner_size(900.0, 620.0)
                .build()?;
            window.on_window_event(move |event| (
                if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                    install.cancel.abort()
                }
            ));
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}
