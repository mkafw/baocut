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

#[derive(serde::Serialize, Debug)]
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

// ---- M3.5: 自动拉起 Runtime ----
//
// 复刻 Electron 的 `runtime-supervisor.ts` `#spawn`：用 node 跑构建出来的 Runtime 入口
// （`out/main/runtime.js`），告诉它 Home 与凭据后端，然后轮询发现文件直到取到 `{endpoint, token}`。
// 子进程的 stdio 全接 null（不回读 stdout），它不会因 SIGPIPE 死掉；`ensure_runtime` 返回后它
// 留在后台继续服务——Runtime 本来就是长驻的（发现文件为此设计）。
//
// 与 Electron 版的两点简化：不回读 stdout 的 `{type:'ready'}` 消息（改轮询发现文件，效果等价、
// 更省）；不复刻 IPC 停它/替换它的那套（留给 M4）。启动超时对齐 READY_TIMEOUT_MS（30 秒）。

/// Runtime Home 下的项目目录（照 `resolveRuntimeHome`：默认 Home 时是 `~/BaoCut`）。
fn projects_dir(home: &std::path::Path, user_home: &std::path::Path) -> PathBuf {
    if let Ok(explicit) = std::env::var("BAOCUT_PROJECTS_DIR") {
        return PathBuf::from(explicit);
    }
    if home == user_home.join(".baocut") {
        return user_home.join("BaoCut");
    }
    home.join("projects")
}

fn credential_store() -> String {
    std::env::var("BAOCUT_CREDENTIAL_STORE").unwrap_or_else(|_| "file".to_string())
}

fn node_exe() -> String {
    std::env::var("BAOCUT_NODE").unwrap_or_else(|_| "node".to_string())
}

/// 候选的 Runtime 入口（开发态构建产物），相对 CWD 与源码目录各试一遍。
fn runtime_entry_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let relative = [
        "apps/desktop/out/main/runtime.js",
        "apps/desktop/dist/main/runtime.js",
        "out/main/runtime.js",
        "../out/main/runtime.js",
        "../../out/main/runtime.js",
        "apps/desktop/out/runtime/runtime.js",
    ];
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for r in relative {
        out.push(cwd.join(r));
    }
    if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        let src_tauri = PathBuf::from(manifest);
        for r in ["../out/main/runtime.js", "../../out/main/runtime.js"] {
            out.push(src_tauri.join(r));
        }
    }
    out
}

/// 解析入口（纯函数，便于测试）：`explicit` 优先，否则在候选里找第一个存在的。
fn entry_from(explicit: Option<&std::path::Path>, candidates: &[PathBuf]) -> Result<PathBuf, String> {
    if let Some(explicit) = explicit {
        if explicit.exists() {
            return Ok(explicit.to_path_buf());
        }
        return Err(format!("BAOCUT_RUNTIME_ENTRY 指定的入口不存在: {}", explicit.display()));
    }
    for c in candidates {
        if c.exists() {
            return Ok(c.clone());
        }
    }
    Err(format!(
        "找不到 Runtime 入口（试了 {} 个候选；可用 BAOCUT_RUNTIME_ENTRY 指定，或先 `npm run build` 生成 out/main/runtime.js）",
        candidates.len()
    ))
}

/// 解析 Runtime 入口：`BAOCUT_RUNTIME_ENTRY` 优先，否则在候选里找第一个存在的。
fn resolve_runtime_entry() -> Result<PathBuf, String> {
    let explicit = std::env::var_os("BAOCUT_RUNTIME_ENTRY").map(PathBuf::from);
    entry_from(explicit.as_deref(), &runtime_entry_candidates())
}

const READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 拉起 Runtime 并等它写出发现信息；成功后 Runtime 留在后台服务。
fn ensure_runtime_with(home: &std::path::Path, entry: &std::path::Path) -> Result<ConnectionTarget, String> {
    if let Ok(target) = read_connection(home) {
        return Ok(target);
    }
    let user_home = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    let node = node_exe();
    let mut cmd = std::process::Command::new(&node);
    cmd.arg(entry)
        .arg("--quiet")
        .arg("--credential-store")
        .arg(credential_store());
    cmd.env("BAOCUT_HOME", home);
    cmd.env("BAOCUT_PROJECTS_DIR", projects_dir(home, &user_home));
    if let Ok(origins) = std::env::var("BAOCUT_ALLOWED_ORIGINS") {
        cmd.env("BAOCUT_ALLOWED_ORIGINS", origins);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("拉起 Runtime 失败（{node} {}）: {}", entry.display(), e))?;

    let deadline = std::time::Instant::now() + READY_TIMEOUT;
    loop {
        if let Ok(target) = read_connection(home) {
            return Ok(target);
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            return Err("Runtime 启动超时（30 秒内未写出发现信息）".to_string());
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.code() == Some(3) => {
                // 3：同一个 Home 已有 Runtime 在跑，读它的发现信息即可。
                return read_connection(home);
            }
            Some(status) => return Err(format!("Runtime 进程退出（code {:?}）", status.code())),
            None => std::thread::sleep(std::time::Duration::from_millis(500)),
        }
    }
}

/// `HostBridge` 用的：能连就返回现有连接，连不上就拉起一个 Runtime 再连。
#[tauri::command]
fn ensure_runtime() -> Result<ConnectionTarget, String> {
    let home = runtime_home();
    if let Ok(target) = read_connection(&home) {
        return Ok(target);
    }
    let entry = resolve_runtime_entry()?;
    ensure_runtime_with(&home, &entry)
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
        .plugin(tauri_plugin_updater::Builder::default().build())
        .plugin(tauri_plugin_process::init())
        .invoke_handler(tauri::generate_handler![
            ping,
            write_recording,
            set_locale,
            get_connection,
            ensure_runtime
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod ensure_runtime_tests {
    use super::*;

    fn has_node() -> bool {
        std::process::Command::new(node_exe())
            .arg("--version")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[test]
    fn resolves_explicit_entry() {
        let dir = std::env::temp_dir().join(format!("baocut-entry-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("runtime.js");
        fs::write(&entry, "").unwrap();
        let resolved = entry_from(Some(&entry), &[]).expect("显式入口应命中");
        assert_eq!(resolved, entry);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_missing_explicit_entry() {
        let err = entry_from(Some(std::path::Path::new("/nonexistent/no-such-runtime.js")), &[])
            .unwrap_err();
        assert!(err.contains("不存在"), "应报入口不存在，实际: {err}");
    }

    #[test]
    fn falls_back_to_candidate() {
        let dir = std::env::temp_dir().join(format!("baocut-cand-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let hit = dir.join("runtime.js");
        fs::write(&hit, "").unwrap();
        let resolved = entry_from(None, &[hit.clone()]).expect("候选应命中");
        assert_eq!(resolved, hit);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawns_runtime_and_reads_discovery() {
        if !has_node() {
            eprintln!("skip: 没有 node，跳过拉起 Runtime 的测试");
            return;
        }
        let dir = std::env::temp_dir().join(format!("baocut-ensure-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let entry = dir.join("runtime.js");
        // 假的 Runtime：写出发现信息，然后一直挂着（和真的一样是长驻服务）。
        fs::write(
            &entry,
            r#"
const fs = require('fs');
const path = require('path');
const home = process.env.BAOCUT_HOME;
fs.mkdirSync(home, { recursive: true });
fs.writeFileSync(path.join(home, 'runtime.json'), JSON.stringify({
  endpoint: 'ws://127.0.0.1:9999/ws', token: 'tauritok', pid: process.pid,
}));
fs.writeFileSync(path.join(home, 'child.pid'), String(process.pid));
setInterval(() => {}, 1000);
"#,
        )
        .unwrap();

        let target = ensure_runtime_with(&home, &entry).expect("应当拉起 Runtime 并读到发现信息");
        assert_eq!(target.endpoint, "ws://127.0.0.1:9999/ws");
        assert_eq!(target.token, "tauritok");

        // 收尾：杀掉测试拉起的 node。
        if let Ok(pid) = fs::read_to_string(home.join("child.pid")) {
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
