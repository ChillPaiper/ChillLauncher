// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "../../setup-common/webview2.rs"]
mod webview2;

fn main() {
    craft_launcher_lib::handle_askpass();
    // No window can open without WebView2, so check and repair it first.
    #[cfg(windows)]
    {
        if let Some(code) = webview2::handle_repair_flag() {
            std::process::exit(code);
        }
        if !webview2::ensure_runtime() {
            return;
        }
    }
    craft_launcher_lib::run()
}
