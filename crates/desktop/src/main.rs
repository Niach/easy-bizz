// A window, no console behind it (release builds on Windows).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use easy_bizz_desktop::backend::NotConnected;

fn main() {
    easy_bizz_desktop::run(Arc::new(NotConnected));
}
