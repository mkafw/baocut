// BaoCut Linux/Tauri shell — M1 scaffold.
// 宿主 React 界面（`@baocut/ui`），bridge 逐步从 Electron 迁移到 Tauri commands。
#[tauri::command]
fn ping() -> &'static str { "pong" }

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![ping])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
