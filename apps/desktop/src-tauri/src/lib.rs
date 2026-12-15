// BaoCut Linux/Tauri shell — M2: the host-native half of the renderer bridge.
//
// `apps/desktop/src/renderer/tauri-bridge.ts` is the other half: it implements
// `HostBridge` with the Tauri plugins and invokes the three commands here
// (`write_recording`, `write_image_ref`, `set_locale`). Everything else the UI needs
// goes through `@tauri-apps/plugin-{dialog,fs,opener,notification}` straight from the
// webview, so the shell has no IPC surface of its own.
//
// TODO(M2) the Runtime connection, the web tabs, app updates and screen recording are
// still on the Electron main process; the JS side stubs them so the UI mounts.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// `baocut:<sub>:<nanos>-<counter><ext>`, the file name the renderer never supplies.
static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_name(kind: &str, ext: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{kind}-{nanos}-{n}{ext}")
}

/// My voice › clone a new voice: the rendered sample is WAV bytes, and the Runtime's
/// `library.put` takes a path, so they land in the system temp dir under
/// `baocut-recordings/` (mirror of the Electron `recording-file.ts`).
const RECORDING_MAX_BYTES: usize = 16 * 1024 * 1024;

fn recording_dir() -> PathBuf {
    std::env::temp_dir().join("baocut-recordings")
}

fn is_wav(data: &[u8]) -> bool {
    data.len() > 44 && data.starts_with(b"RIFF") && data[8..12] == *b"WAVE"
}

#[tauri::command]
fn write_recording(data: Vec<u8>) -> Result<String, String> {
    if data.len() > RECORDING_MAX_BYTES {
        return Err("the recording is too large".to_string());
    }
    if !is_wav(&data) {
        return Err("the recording is not a WAV file".to_string());
    }
    let dir = recording_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(unique_name("recording", ".wav"));
    fs::write(&file, &data).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

/// A pasted or dropped reference image for image generation: only bytes, no local path, so
/// it is written to the temp dir under `baocut-image-refs/` (mirror of `image-ref-file.ts`).
const IMAGE_REF_MAX_BYTES: usize = 64 * 1024 * 1024;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn image_ref_ext(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(PNG_MAGIC) {
        return Some(".png");
    }
    if data.len() >= 3 && data[0] == 0xff && data[1] == 0xd8 && data[2] == 0xff {
        return Some(".jpg");
    }
    if data.len() >= 12 && data.starts_with(b"RIFF") && data[8..12] == *b"WEBP" {
        return Some(".webp");
    }
    None
}

#[tauri::command]
fn write_image_ref(data: Vec<u8>) -> Result<String, String> {
    if data.len() > IMAGE_REF_MAX_BYTES {
        return Err("the image is too large".to_string());
    }
    let ext = image_ref_ext(&data)
        .ok_or_else(|| "the image is not a PNG, JPEG or WebP file".to_string())?;
    let dir = std::env::temp_dir().join("baocut-image-refs");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(unique_name("image-ref", ext));
    fs::write(&file, &data).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

/// The renderer's language: native menus and dialogs pick it up when they exist.
/// TODO(M2) the shell has no menus or native dialogs yet, so this only records it.
#[tauri::command]
fn set_locale(locale: String) {
    println!("baocut: locale set to {locale}");
}

#[tauri::command]
fn ping() -> &'static str {
    "pong"
}

// ---- M3: Runtime 连接（架构设计 §2.2）----
//
// 发现信息在 `<home>/runtime.json`（`packages/runtime-storage` 写的，含连接令牌，0600）。
// `HomeBridge.getConnection` 调到这里的 command：读到 endpoint/token 且 pid 存活才返回，
// 否则报 `NOT_RUNNING`，界面据此显示连接失败与引导。
//
// 自动拉起 Runtime 是 M3.5：当前约定 Runtime 已由外部跑起来（例如开发态 `npm run runtime`，
// 或另一个实例），Tauri 壳只负责「发现并验证」。发现文件里有令牌，读取时别打印。

#[derive(serde::Serialize)]
struct ConnectionTarget {
    endpoint: String,
    token: String,
}

/// 读 `<home_dir>/runtime.json` 并验证 pid 存活（Linux 用 `/proc/<pid>`）。
fn read_connection(home_dir: &std::path::Path) -> Result<ConnectionTarget, String> {
    let raw = fs::read_to_string(home_dir.join("runtime.json")).map_err(|_| "NOT_RUNNING".to_string())?;
    let discovery: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("runtime.json 解析失败: {e}"))?;
    let endpoint = discovery["endpoint"]
        .as_str()
        .ok_or_else(|| "发现信息里没有 endpoint".to_string())?;
    let token = discovery["token"].as_str().ok_or_else(|| "发现信息里没有 token".to_string())?;
    let pid = discovery["pid"].as_u64().ok_or_else(|| "发现信息里没有 pid".to_string())?;
    if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
        return Err("NOT_RUNNING".to_string());
    }
    Ok(ConnectionTarget {
        endpoint: endpoint.to_string(),
        token: token.to_string(),
    })
}

/// Runtime Home：`BAOCUT_HOME` 覆盖，默认 `~/.baocut`（与 `runtime-storage` 的 `resolveRuntimeHome` 一致）。
fn runtime_home() -> PathBuf {
    if let Ok(explicit) = std::env::var("BAOCUT_HOME") {
        return PathBuf::from(explicit);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".baocut")
}

#[tauri::command]
fn get_connection() -> Result<ConnectionTarget, String> {
    read_connection(&runtime_home())
}

#[cfg(test)]
mod connection_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("baocut-conn-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_live_discovery() {
        let dir = scratch("live");
        fs::write(
            dir.join("runtime.json"),
            format!(
                r#"{{"endpoint":"ws://127.0.0.1:9100/ws","token":"tok","pid":{}}}"#,
                std::process::id()
            ),
        )
        .unwrap();
        let target = read_connection(&dir).expect("应当读到存活实例");
        assert_eq!(target.endpoint, "ws://127.0.0.1:9100/ws");
        assert_eq!(target.token, "tok");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_dead_pid() {
        let dir = scratch("dead");
        fs::write(
            dir.join("runtime.json"),
            r#"{"endpoint":"ws://127.0.0.1:9100/ws","token":"tok","pid":99999999}"#,
        )
        .unwrap();
        assert_eq!(read_connection(&dir).unwrap_err(), "NOT_RUNNING");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_discovery_is_not_running() {
        let dir = scratch("missing");
        assert_eq!(read_connection(&dir).unwrap_err(), "NOT_RUNNING");
        let _ = fs::remove_dir_all(&dir);
    }
}
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            ping,
            write_recording,
            write_image_ref,
            set_locale
            get_connection
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
