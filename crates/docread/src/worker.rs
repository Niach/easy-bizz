//! The reader in a process of its own: the files come from strangers. It
//! gets the file on stdin and nothing else (no environment, no file names),
//! has a limited time, limited memory and half of the processor, and when it
//! dies, only this one file was not read.

use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Error, Known, Suggestion};

/// The argument that makes a program the worker.
pub const WORKER: &str = "read-document";

/// How long one file may take.
const TIME: Duration = Duration::from_secs(90);
/// The most memory a worker may take, in bytes: ten times what a scanned
/// page needs. The program sets it in its allocator.
pub const MEMORY: usize = 1536 << 20;
/// The most a worker may answer.
const MAX_ANSWER: u64 = 64 << 20;

/// What to do with a file.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Job {
    /// Read it.
    Suggest(Known),
    /// Draw a page.
    Picture { page: usize, width: u32, turn: u8 },
}

/// The first line of an answer. The PNG of a picture follows it.
#[derive(Debug, Serialize, Deserialize)]
enum Answer {
    Suggestion(Box<Suggestion>),
    /// With the number of pages.
    Picture(Vec<f32>),
    Error(Error),
}

/// Where files are read.
#[derive(Debug, Clone)]
pub enum Reader {
    /// In a process of its own: this program with the argument [`WORKER`].
    Process(PathBuf),
    /// In this process, for tests.
    Here,
}

impl Reader {
    /// What a document says.
    pub fn suggest(&self, bytes: Vec<u8>, known: &Known) -> Result<Suggestion, Error> {
        match self.run(&Job::Suggest(known.clone()), bytes)? {
            (Answer::Suggestion(s), _) => Ok(*s),
            _ => Err(Error::Stopped),
        }
    }

    /// A page as a PNG, and the height of every page by its width, as they
    /// lie in the file. See
    /// [`picture`](crate::picture).
    pub fn picture(
        &self,
        bytes: Vec<u8>,
        page: usize,
        width: u32,
        turn: u8,
    ) -> Result<(Vec<u8>, Vec<f32>), Error> {
        match self.run(&Job::Picture { page, width, turn }, bytes)? {
            (Answer::Picture(shapes), png) => Ok((png, shapes)),
            _ => Err(Error::Stopped),
        }
    }

    fn run(&self, job: &Job, bytes: Vec<u8>) -> Result<(Answer, Vec<u8>), Error> {
        let (answer, rest) = match self {
            Reader::Here => work(job, bytes),
            Reader::Process(program) => {
                let mut command = Command::new(program);
                command.arg(WORKER);
                in_process(command, job, bytes, TIME)?
            }
        };
        match answer {
            Answer::Error(e) => Err(e),
            answer => Ok((answer, rest)),
        }
    }
}

fn work(job: &Job, bytes: Vec<u8>) -> (Answer, Vec<u8>) {
    let done = match job {
        Job::Suggest(known) => crate::read(bytes).map(|d| {
            (
                Answer::Suggestion(Box::new(crate::suggest(&d, known))),
                Vec::new(),
            )
        }),
        Job::Picture { page, width, turn } => crate::draw(bytes, *page, *width, *turn)
            .map(|(png, shapes)| (Answer::Picture(shapes), png)),
    };
    done.unwrap_or_else(|e| (Answer::Error(e), Vec::new()))
}

fn in_process(
    mut command: Command,
    job: &Job,
    bytes: Vec<u8>,
    time: Duration,
) -> Result<(Answer, Vec<u8>), Error> {
    let stopped = |_| Error::Stopped;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    let mut child = command
        .env_clear()
        .env("RTEN_NUM_THREADS", threads.to_string())
        .env("RAYON_NUM_THREADS", threads.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(stopped)?;
    let mut stdin = child.stdin.take().ok_or(Error::Stopped)?;
    let stdout = child.stdout.take().ok_or(Error::Stopped)?;
    let mut head = serde_json::to_vec(job).map_err(|_| Error::Stopped)?;
    head.push(b'\n');
    // A worker that does not read must not stop this thread.
    std::thread::spawn(move || {
        let _ = stdin
            .write_all(&head)
            .and_then(|()| stdin.write_all(&bytes));
    });
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut answer = Vec::new();
        let read = stdout.take(MAX_ANSWER).read_to_end(&mut answer);
        let _ = send.send(read.map(|_| answer));
    });
    let answer = receive.recv_timeout(time);
    let _ = child.kill();
    let _ = child.wait();
    let mut answer = answer.map_err(|_| Error::Stopped)?.map_err(stopped)?;
    let line = answer
        .iter()
        .position(|b| *b == b'\n')
        .ok_or(Error::Stopped)?;
    let rest = answer.split_off(line + 1);
    let answer = serde_json::from_slice(&answer).map_err(|_| Error::Stopped)?;
    Ok((answer, rest))
}

/// The worker's end: one job from stdin, its answer to stdout.
pub fn worker_main() -> std::io::Result<()> {
    let mut stdin = std::io::stdin().lock();
    let mut line = Vec::new();
    stdin.read_until(b'\n', &mut line)?;
    let job: Job = serde_json::from_slice(&line)?;
    let mut bytes = Vec::new();
    stdin.read_to_end(&mut bytes)?;
    let (answer, rest) = work(&job, bytes);
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &answer)?;
    stdout.write_all(b"\n")?;
    stdout.write_all(&rest)?;
    stdout.flush()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str, time: u64) -> Result<(Answer, Vec<u8>), Error> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let job = Job::Suggest(Known::default());
        in_process(command, &job, vec![0; 1 << 20], Duration::from_millis(time))
    }

    #[test]
    fn a_worker_that_hangs_dies_or_babbles_is_one_unread_file() {
        assert!(matches!(sh("sleep 5", 200), Err(Error::Stopped)));
        assert!(matches!(sh("exit 3", 5000), Err(Error::Stopped)));
        assert!(matches!(sh("echo nonsense", 5000), Err(Error::Stopped)));
        // The environment stays outside.
        let told = r#"cat >/dev/null; [ -z "$HOME" ] && echo '{"Picture":[1.4]}' && printf png"#;
        let (answer, rest) = sh(told, 5000).unwrap();
        assert!(matches!(answer, Answer::Picture(p) if p == [1.4]));
        assert_eq!(rest, b"png");
    }
}
