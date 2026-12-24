//! Fixture-only native measurement host. Output is selected by its launcher,
//! never by renderer input. No workspace, shell or provider access is exposed.
use std::{fs::OpenOptions, io::Write, path::PathBuf, time::Instant};
use tauri::Manager;
struct Benchmark {
    started: Instant,
    output: Option<PathBuf>,
}
#[tauri::command]
fn bench_ready(state: tauri::State<'_, Benchmark>) -> serde_json::Value {
    serde_json::json!({"startup_ms":state.started.elapsed().as_secs_f64()*1000.0,
        "build":if cfg!(debug_assertions) {"development"}else{"release"}})
}
#[tauri::command]
fn bench_complete(
    report: serde_json::Value,
    state: tauri::State<'_, Benchmark>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let path = state
        .output
        .as_ref()
        .ok_or("benchmark output is not enabled")?;
    if report["format"] != "kiln-ui-measurement/2" {
        return Err("invalid report format".into());
    }
    let bytes = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("report exceeds 1 MiB".into());
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    app.exit(if report.get("error").is_some() { 2 } else { 0 });
    Ok(())
}
fn main() {
    let state = Benchmark {
        started: Instant::now(),
        output: std::env::var_os("KILN_UI_BENCH_OUT").map(PathBuf::from),
    };
    let mut context = tauri::generate_context!();
    if state.output.is_some() {
        context.config_mut().app.windows[0].url =
            tauri::WebviewUrl::App("index.html#benchmark".into());
    }
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![bench_ready, bench_complete])
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
            Ok(())
        })
        .run(context)
        .expect("interface lab host");
}
