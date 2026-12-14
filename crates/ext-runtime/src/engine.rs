//! The worker's Rhai engine: limits, the host functions (each a call over
//! a [`HostLink`]) and the helpers.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rhai::packages::{Package, StandardPackage};
use rhai::{Dynamic, Engine, EvalAltResult, Map, ParseErrorType, Position, Scope};
use serde_json::{Value, json};

use crate::convert::{from_json, to_json};
use crate::error::{ErrorKind, Failure, FailureKind, HostError};
use crate::rpc::{Done, Job};
use crate::{Limits, helpers};

/// The functions that cross to the host (`kind: host` in `host-api.json`).
pub const HOST_FUNCTIONS: &[&str] = &[
    "intake_put",
    "cursor_get",
    "cursor_set",
    "http_fetch",
    "credential",
    "hotfolder_list",
    "hotfolder_read",
    "imap_fetch",
    "log",
];

/// The levels `log` takes.
pub const LOG_LEVELS: &[&str] = &["debug", "info", "warn", "error"];

/// Why a host call did not return a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// A host error, thrown into the script (catchable).
    Host(HostError),
    /// The host is gone or ended the run: the script stops (not catchable).
    Abort(String),
}

/// The worker's side of the host: stdio JSON-RPC in a worker process, a
/// direct call in process.
pub trait HostLink {
    /// Calls a host function.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError>;
    /// Sends a notification (no answer).
    fn notify(&mut self, method: &str, params: Value);
}

/// A shared link.
pub type Link = Rc<RefCell<dyn HostLink>>;

/// A host error as the script sees it: `#{kind, message}`.
pub(crate) fn throw(e: HostError) -> Box<EvalAltResult> {
    let mut m = Map::new();
    m.insert("kind".into(), Dynamic::from(e.kind.name().to_string()));
    m.insert("message".into(), Dynamic::from(e.message));
    Box::new(EvalAltResult::ErrorRuntime(
        Dynamic::from_map(m),
        Position::NONE,
    ))
}

fn call(link: &Link, method: &str, params: Value) -> Result<Dynamic, Box<EvalAltResult>> {
    match link.borrow_mut().call(method, params) {
        Ok(v) => Ok(from_json(&v)),
        Err(CallError::Host(e)) => Err(throw(e)),
        Err(CallError::Abort(why)) => Err(Box::new(EvalAltResult::ErrorTerminated(
            Dynamic::from(format!("abort: {why}")),
            Position::NONE,
        ))),
    }
}

fn map_json(m: Map) -> Result<Value, Box<EvalAltResult>> {
    to_json(&Dynamic::from_map(m)).map_err(throw)
}

fn register_host(engine: &mut Engine, link: &Link) {
    let l = link.clone();
    engine.register_fn("intake_put", move |put: Map| {
        call(&l, "intake_put", map_json(put)?)
    });
    let l = link.clone();
    engine.register_fn("cursor_get", move || call(&l, "cursor_get", json!({})));
    let l = link.clone();
    engine.register_fn("cursor_set", move |cursor: &str| {
        call(&l, "cursor_set", json!({ "cursor": cursor })).map(|_| ())
    });
    let l = link.clone();
    engine.register_fn("http_fetch", move |request: Map| {
        call(&l, "http_fetch", map_json(request)?)
    });
    let l = link.clone();
    engine.register_fn("credential", move |slot: &str| {
        call(&l, "credential", json!({ "slot": slot }))
    });
    let l = link.clone();
    engine.register_fn("hotfolder_list", move |folder: &str| {
        call(&l, "hotfolder_list", json!({ "folder": folder }))
    });
    let l = link.clone();
    engine.register_fn("hotfolder_read", move |folder: &str, name: &str| {
        call(
            &l,
            "hotfolder_read",
            json!({ "folder": folder, "name": name }),
        )
    });
    let l = link.clone();
    engine.register_fn("imap_fetch", move |request: Map| {
        call(&l, "imap_fetch", map_json(request)?)
    });
    let l = link.clone();
    engine.register_fn(
        "log",
        move |level: &str, message: &str| -> Result<(), Box<EvalAltResult>> {
            if !LOG_LEVELS.contains(&level) {
                return Err(throw(HostError::invalid(format!(
                    "log level {level} is not one of {LOG_LEVELS:?}"
                ))));
            }
            l.borrow_mut()
                .notify("log", json!({ "level": level, "message": message }));
            Ok(())
        },
    );
    let l = link.clone();
    engine.on_print(move |s| {
        l.borrow_mut()
            .notify("log", json!({ "level": "info", "message": s }));
    });
    let l = link.clone();
    engine.on_debug(move |s, _, _| {
        l.borrow_mut()
            .notify("log", json!({ "level": "debug", "message": s }));
    });
}

/// The engine of one run: the standard package, the limits, the host
/// functions over `link`, the helpers. `operations` follows the count.
pub fn build(limits: &Limits, link: &Link, operations: Rc<Cell<u64>>) -> Engine {
    let mut engine = Engine::new_raw();
    engine.register_global_module(StandardPackage::new().as_shared_module());
    engine
        .set_max_operations(limits.max_operations)
        .set_max_call_levels(limits.max_call_depth)
        .set_max_expr_depths(limits.max_expr_depth, limits.max_expr_depth)
        .set_max_string_size(limits.max_string_bytes)
        .set_max_array_size(limits.max_array_len)
        .set_max_map_size(limits.max_map_len);
    engine.disable_symbol("eval");
    let start = Instant::now();
    let timeout = Duration::from_millis(limits.timeout_ms);
    engine.on_progress(move |n| {
        operations.set(n);
        (n % 1024 == 0 && start.elapsed() > timeout).then(|| Dynamic::from("timeout".to_string()))
    });
    register_host(&mut engine, link);
    helpers::register(&mut engine, limits);
    engine
}

struct NoHost;

impl HostLink for NoHost {
    fn call(&mut self, _: &str, _: Value) -> Result<Value, CallError> {
        Err(CallError::Abort("no host".into()))
    }
    fn notify(&mut self, _: &str, _: Value) {}
}

/// The `(name, arity)` of every function the worker registers (host
/// functions and helpers), for the spec test.
#[must_use]
pub fn registered_functions() -> BTreeSet<(String, usize)> {
    let link: Link = Rc::new(RefCell::new(NoHost));
    let engine = build(&Limits::default(), &link, Rc::default());
    engine
        .gen_fn_signatures(false)
        .iter()
        .filter_map(|sig| {
            let (name, rest) = sig.split_once('(')?;
            let params = rest.split_once(')')?.0.trim();
            let arity = if params.is_empty() {
                0
            } else {
                params.split(',').count()
            };
            Some((name.to_string(), arity))
        })
        .collect()
}

/// Why `err` ended the run.
fn failure(err: &EvalAltResult) -> Failure {
    match err {
        EvalAltResult::ErrorTooManyOperations(_) => {
            Failure::limit("operations", "too many operations")
        }
        EvalAltResult::ErrorStackOverflow(_) => {
            Failure::limit("call_depth", "calls nested too deep")
        }
        EvalAltResult::ErrorDataTooLarge(what, _) => {
            Failure::limit("data_size", format!("{what} too large"))
        }
        EvalAltResult::ErrorTerminated(token, _) => {
            let token = token.to_string();
            if token == "timeout" {
                Failure::limit("timeout", "wall-clock time is up")
            } else {
                Failure::new(FailureKind::Crashed, token)
            }
        }
        EvalAltResult::ErrorParsing(ParseErrorType::ExprTooDeep, _) => {
            Failure::limit("expr_depth", "expression nested too deep")
        }
        EvalAltResult::ErrorInFunctionCall(name, _, inner, pos) => {
            let mut f = failure(inner);
            if f.kind == FailureKind::Script {
                f.message = format!("{} (in fn {name} at {pos})", f.message);
            }
            f
        }
        EvalAltResult::ErrorRuntime(v, pos) => {
            let kind = v
                .read_lock::<Map>()
                .and_then(|m| m.get("kind").map(ToString::to_string))
                .and_then(|k| ErrorKind::from_name(&k));
            let message = v
                .read_lock::<Map>()
                .and_then(|m| m.get("message").map(ToString::to_string))
                .unwrap_or_else(|| v.to_string());
            Failure {
                kind: FailureKind::Script,
                limit: None,
                error: kind,
                message: format!("{message} (uncaught, at {pos})"),
            }
        }
        e => Failure::new(FailureKind::Script, e.to_string()),
    }
}

/// Runs a job: compiles the script and calls `fn run(ctx)`.
pub fn execute(job: &Job, link: &Link) -> Result<Done, Failure> {
    let operations = Rc::new(Cell::new(0));
    let engine = build(&job.limits, link, operations.clone());
    let ast = engine.compile(&job.script).map_err(|e| {
        if matches!(e.err_type(), ParseErrorType::ExprTooDeep) {
            Failure::limit("expr_depth", format!("{}: {e}", job.entry))
        } else {
            Failure::new(FailureKind::Compile, format!("{}: {e}", job.entry))
        }
    })?;
    if !ast
        .iter_functions()
        .any(|f| f.name == "run" && f.params.len() == 1)
    {
        return Err(Failure::new(
            FailureKind::Compile,
            format!("{} defines no fn run(ctx)", job.entry),
        ));
    }
    let mut scope = Scope::new();
    let value = engine
        .call_fn::<Dynamic>(&mut scope, &ast, "run", (from_json(&job.context),))
        .map_err(|e| failure(&e))?;
    Ok(Done {
        value: to_json(&value).unwrap_or(Value::Null),
        operations: operations.get(),
    })
}

/// Whether a script compiles in the worker's engine (no host, no run).
pub fn compile_check(script: &str) -> Result<(), String> {
    let link: Link = Rc::new(RefCell::new(NoHost));
    build(&Limits::default(), &link, Rc::default())
        .compile(script)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
