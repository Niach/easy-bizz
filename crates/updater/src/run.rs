//! Other programs, with an end.

use std::io;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Nothing of it shows, and it does not end with this program.
fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    // What an AppImage tells its own program is wrong for another one.
    for name in ["APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
        command.env_remove(name);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

/// How it ended; `None` if it had to be stopped after `most`.
pub(crate) fn wait(child: &mut Child, most: Duration) -> io::Result<Option<ExitStatus>> {
    let from = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if from.elapsed() >= most {
            stop(child);
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Starts it. A program that was written just now may still count as open.
pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    let command = quiet(command);
    for _ in 0..20 {
        match command.spawn() {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
    command.spawn()
}

pub(crate) fn run(command: &mut Command, most: Duration) -> io::Result<Option<ExitStatus>> {
    wait(&mut spawn(command)?, most)
}
