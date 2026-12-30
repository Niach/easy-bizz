// A window, no console behind it (release builds on Windows).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;
use std::sync::Arc;

use cap::Cap;
use easy_bizz_app::{OsKeyStore, reader};
use easy_bizz_desktop::app::{App, Places, WORKER};
use easy_bizz_desktop::lang::{self, Language};

/// Unlimited, but for the process that opens files from strangers.
#[global_allocator]
static MEMORY: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    if task.as_deref() == Some(reader::WORKER) {
        let limited = MEMORY.set_limit(reader::MEMORY).is_ok();
        return match limited && reader::worker_main().is_ok() {
            true => ExitCode::SUCCESS,
            false => ExitCode::FAILURE,
        };
    }
    if task.as_deref() == Some(WORKER) {
        return match easy_bizz_app::worker_main() {
            0 => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    let Some(places) = Places::system() else {
        eprintln!("easy-bizz: this user has no home folder");
        return ExitCode::FAILURE;
    };
    lang::set(places.language().unwrap_or_else(Language::of_the_system));
    // The validator takes a moment the first time; the window does not wait.
    std::thread::spawn(easy_bizz_app::warm_up);
    easy_bizz_desktop::run(Arc::new(App::new(places, Box::new(OsKeyStore))));
    ExitCode::SUCCESS
}
