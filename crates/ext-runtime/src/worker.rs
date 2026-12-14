//! Running a job: in a worker process (the sandbox: one process per run,
//! killed on timeout, memory or a simulated crash) or in process (tests).

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::engine::{self, CallError, HostLink, Link};
use crate::error::{Failure, FailureKind, HostError};
use crate::host::{HostSide, Reply};
use crate::rpc::{self, Done, Job, Message};

/// How a run ended.
pub type Outcome = Result<Done, Failure>;

/// Where jobs run.
#[derive(Debug, Clone)]
pub enum Runner {
    /// A worker process: `program args…` speaking [`rpc`] on stdio
    /// (`easy-bizz-ext worker`).
    Process {
        /// The program.
        program: PathBuf,
        /// Its arguments.
        args: Vec<String>,
    },
    /// In this process: no memory watchdog, no crash isolation.
    InProcess,
}

impl Runner {
    /// `easy-bizz-ext worker` at `program`.
    #[must_use]
    pub fn process(program: impl Into<PathBuf>) -> Self {
        Runner::Process {
            program: program.into(),
            args: vec!["worker".into()],
        }
    }

    /// Runs a job against the host side.
    pub fn run(&self, job: &Job, host: &mut HostSide<'_>) -> Outcome {
        match self {
            Runner::InProcess => run_in_process(job, host),
            Runner::Process { program, args } => {
                let mut cmd = Command::new(program);
                cmd.args(args);
                run_process(cmd, job, host)
            }
        }
    }
}

/// The worker's end: serves one job over stdin/stdout and returns the exit
/// code. Nothing else may write to stdout.
pub fn worker_main() -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = stdin.lock();
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return 2;
    }
    let job = serde_json::from_str::<Message>(&line)
        .ok()
        .filter(|m| m.method.as_deref() == Some("run"))
        .and_then(|m| m.params)
        .and_then(|p| serde_json::from_value::<Job>(p).ok());
    let Some(job) = job else {
        let _ = stdout.lock().write_all(
            Message::err(rpc::RUN_ID, -32600, "expected a run request".into(), None)
                .line()
                .as_bytes(),
        );
        return 2;
    };
    let stdio = Rc::new(RefCell::new(StdioLink {
        reader: Box::new(reader),
        writer: Box::new(stdout.lock()),
        next_id: 1,
    }));
    let link: Link = stdio.clone();
    let reply = match engine::execute(&job, &link) {
        Ok(done) => Message::ok(
            rpc::RUN_ID,
            serde_json::to_value(done).unwrap_or(Value::Null),
        ),
        Err(f) => Message::err(
            rpc::RUN_ID,
            rpc::RUN_FAILED,
            f.to_string(),
            serde_json::to_value(&f).ok(),
        ),
    };
    drop(link);
    stdio.borrow_mut().send(&reply);
    0
}

struct StdioLink {
    reader: Box<dyn BufRead>,
    writer: Box<dyn Write>,
    next_id: u64,
}

impl StdioLink {
    fn send(&mut self, m: &Message) -> bool {
        self.writer.write_all(m.line().as_bytes()).is_ok() && self.writer.flush().is_ok()
    }
}

impl HostLink for StdioLink {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        let id = self.next_id;
        self.next_id += 1;
        if !self.send(&Message::request(id, method, params)) {
            return Err(CallError::Abort("the host is gone".into()));
        }
        let mut line = String::new();
        if self.reader.read_line(&mut line).unwrap_or(0) == 0 {
            return Err(CallError::Abort("the host is gone".into()));
        }
        let m: Message = serde_json::from_str(&line)
            .map_err(|e| CallError::Abort(format!("bad host message: {e}")))?;
        if m.id != Some(id) {
            return Err(CallError::Abort("the host answered another call".into()));
        }
        match (m.result, m.error) {
            (_, Some(e)) => Err(CallError::Host(
                e.data
                    .and_then(|d| serde_json::from_value::<HostError>(d).ok())
                    .unwrap_or_else(|| HostError::new(crate::ErrorKind::Host, e.message)),
            )),
            (Some(v), None) => Ok(v),
            (None, None) => Ok(Value::Null),
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&Message::notification(method, params));
    }
}

fn run_in_process(job: &Job, host: &mut HostSide<'_>) -> Outcome {
    in_process::run(job, host)
}

mod in_process {
    //! The engine's closures must be `'static`, the host side is not: the
    //! script runs on a second thread that speaks [`rpc`] over channels,
    //! and this thread serves its calls — the same protocol as a process.

    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::{
        CallError, Done, Failure, FailureKind, HostLink, HostSide, Job, Link, Outcome, Reply,
    };
    use crate::engine;
    use crate::error::HostError;
    use serde_json::Value;
    use std::cell::RefCell;
    use std::rc::Rc;

    enum Up {
        Call(String, Value),
        Notify(String, Value),
        Done(Result<Done, Failure>),
    }

    enum Down {
        Value(Value),
        Error(HostError),
        Abort,
    }

    struct ChanLink {
        up: Sender<Up>,
        down: Receiver<Down>,
    }

    impl HostLink for ChanLink {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
            if self.up.send(Up::Call(method.into(), params)).is_err() {
                return Err(CallError::Abort("the host is gone".into()));
            }
            match self.down.recv() {
                Ok(Down::Value(v)) => Ok(v),
                Ok(Down::Error(e)) => Err(CallError::Host(e)),
                Ok(Down::Abort) | Err(_) => Err(CallError::Abort("simulated crash".into())),
            }
        }

        fn notify(&mut self, method: &str, params: Value) {
            let _ = self.up.send(Up::Notify(method.into(), params));
        }
    }

    pub(super) fn run(job: &Job, host: &mut HostSide<'_>) -> Outcome {
        let (up_tx, up_rx) = channel();
        let (down_tx, down_rx) = channel();
        let job = job.clone();
        let script = std::thread::spawn(move || {
            let done_tx = up_tx.clone();
            let link: Link = Rc::new(RefCell::new(ChanLink {
                up: up_tx,
                down: down_rx,
            }));
            let r = engine::execute(&job, &link);
            let _ = done_tx.send(Up::Done(r));
        });
        let mut outcome = Err(Failure::new(
            FailureKind::Crashed,
            "the script thread ended",
        ));
        while let Ok(m) = up_rx.recv() {
            match m {
                Up::Call(method, params) => {
                    let reply = match host.dispatch(&method, &params) {
                        Reply::Value(v) => Down::Value(v),
                        Reply::Error(e) => Down::Error(e),
                        Reply::Crash => Down::Abort,
                    };
                    let _ = down_tx.send(reply);
                }
                Up::Notify(method, params) => {
                    if method == "log" {
                        host.log(&params);
                    }
                }
                Up::Done(r) => {
                    outcome = r;
                    break;
                }
            }
        }
        let _ = script.join();
        outcome
    }
}

/// The resident memory of a process in KiB, where the platform tells.
fn rss_kib(pid: u32) -> Option<u64> {
    if let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
        return s
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.split_whitespace().next()?.parse().ok());
    }
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

enum Line {
    Text(String),
    TooLong,
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn write_line(stdin: &mut ChildStdin, m: &Message) -> bool {
    stdin.write_all(m.line().as_bytes()).is_ok() && stdin.flush().is_ok()
}

/// Runs a job in a worker process.
pub fn run_process(mut cmd: Command, job: &Job, host: &mut HostSide<'_>) -> Outcome {
    let crashed = |m: String| Failure::new(FailureKind::Crashed, m);
    let mut child = cmd
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| crashed(format!("cannot start the worker: {e}")))?;
    let pid = child.id();
    let mut stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let err_tail = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stderr).take(64 << 10).read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        loop {
            let mut buf = Vec::new();
            match (&mut r)
                .take(rpc::MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut buf)
            {
                Ok(0) | Err(_) => break,
                Ok(_) if buf.len() > rpc::MAX_LINE => {
                    let _ = tx.send(Line::TooLong);
                    break;
                }
                Ok(_) => {
                    if tx
                        .send(Line::Text(String::from_utf8_lossy(&buf).into_owned()))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    let request = Message::request(
        rpc::RUN_ID,
        "run",
        serde_json::to_value(job).unwrap_or(Value::Null),
    );
    if !write_line(&mut stdin, &request) {
        kill(&mut child);
        return Err(crashed(format!(
            "the worker did not start: {}",
            err_tail.join().unwrap_or_default()
        )));
    }
    let limits = *host.limits();
    // The worker stops itself on time; the host waits a grace period.
    let deadline =
        Instant::now() + Duration::from_millis(limits.timeout_ms) + Duration::from_secs(2);
    let max_kib = limits.max_memory_mb.saturating_mul(1024);
    let mut last_rss = Instant::now();
    let outcome = loop {
        let now = Instant::now();
        if now >= deadline {
            kill(&mut child);
            break Err(Failure::limit("timeout", "the worker did not stop in time"));
        }
        if now.duration_since(last_rss) >= Duration::from_millis(250) {
            last_rss = now;
            if rss_kib(pid).is_some_and(|k| k > max_kib) {
                kill(&mut child);
                break Err(Failure::limit(
                    "memory",
                    format!("the worker used more than {} MiB", limits.max_memory_mb),
                ));
            }
        }
        let line = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Line::Text(l)) => l,
            Ok(Line::TooLong) => {
                kill(&mut child);
                break Err(Failure::new(
                    FailureKind::Protocol,
                    "a message longer than allowed",
                ));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.wait().map(|s| s.to_string()).unwrap_or_default();
                break Err(crashed(format!("the worker exited ({status})")));
            }
        };
        let Ok(m) = serde_json::from_str::<Message>(&line) else {
            kill(&mut child);
            break Err(Failure::new(
                FailureKind::Protocol,
                format!("not JSON-RPC: {}", line.trim()),
            ));
        };
        match (m.id, m.method) {
            (None, Some(method)) => {
                if method == "log" {
                    host.log(&m.params.unwrap_or(Value::Null));
                }
            }
            (Some(id), Some(method)) => {
                let reply = match host.dispatch(&method, &m.params.unwrap_or(Value::Null)) {
                    Reply::Value(v) => Message::ok(id, v),
                    Reply::Error(e) => Message::err(
                        id,
                        rpc::HOST_ERROR,
                        e.to_string(),
                        serde_json::to_value(&e).ok(),
                    ),
                    Reply::Crash => {
                        kill(&mut child);
                        break Err(crashed("killed after a put (simulated crash)".into()));
                    }
                };
                if !write_line(&mut stdin, &reply) {
                    kill(&mut child);
                    break Err(crashed("the worker stopped reading".into()));
                }
            }
            (Some(rpc::RUN_ID), None) => {
                let _ = child.wait();
                break match (m.result, m.error) {
                    (Some(v), None) => serde_json::from_value::<Done>(v)
                        .map_err(|e| Failure::new(FailureKind::Protocol, e.to_string())),
                    (_, Some(e)) => Err(e
                        .data
                        .and_then(|d| serde_json::from_value::<Failure>(d).ok())
                        .unwrap_or_else(|| Failure::new(FailureKind::Script, e.message))),
                    (None, None) => Err(Failure::new(FailureKind::Protocol, "an empty run result")),
                };
            }
            _ => {
                kill(&mut child);
                break Err(Failure::new(FailureKind::Protocol, "an unexpected message"));
            }
        }
    };
    drop(stdin);
    let tail = err_tail.join().unwrap_or_default();
    outcome.map_err(|mut f| {
        if f.kind == FailureKind::Crashed && !tail.trim().is_empty() {
            f.message = format!("{}: {}", f.message, tail.trim());
        }
        f
    })
}
