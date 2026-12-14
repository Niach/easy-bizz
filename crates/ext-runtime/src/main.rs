//! `easy-bizz-ext`: the extension kit's command line.

use std::path::PathBuf;
use std::process::ExitCode;

use ext_runtime::conformance::{self, Options};
use ext_runtime::package::{self, Package};
use ext_runtime::scaffold::{self, NewExtension};
use ext_runtime::worker::{self, Runner};
use ext_runtime::{HOST_API, Limits};
use vault::TypeRegistry;

const USAGE: &str = "\
easy-bizz-ext: write, test and install easy-bizz intake extensions (Rhai)

USAGE:
  easy-bizz-ext new <id> [--dir <parent>] [--name <name>] [--produces <type,type>]
                   [--trigger manual|schedule:<minutes>|push:<path>]
                   [--origin https://host]... [--credential <id>:<kind>[:<label>]]...
                   [--folder <id>[:<label>]]... [--mailbox <id>[:<label>]]...
  easy-bizz-ext test <dir> [--report <file>] [--in-process]
  easy-bizz-ext install <dir> [--into <extensions dir>]
  easy-bizz-ext spec                 print the host API spec (host-api.json)
  easy-bizz-ext schema               print the manifest JSON Schema
  easy-bizz-ext worker               (internal) serve one run over stdio

test prints the JSON report on stdout and a short summary on stderr; it
exits 0 when every check passes (warnings allowed), 1 when one fails.
";

fn usage(msg: &str) -> ExitCode {
    eprintln!("{msg}\n\n{USAGE}");
    ExitCode::from(2)
}

fn runner(in_process: bool) -> Result<Runner, String> {
    if in_process {
        return Ok(Runner::InProcess);
    }
    std::env::current_exe()
        .map(Runner::process)
        .map_err(|e| format!("cannot find easy-bizz-ext itself: {e}"))
}

fn take_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    match args.iter().position(|a| a == flag) {
        None => Ok(None),
        Some(i) => {
            if i + 1 >= args.len() {
                return Err(format!("{flag} needs a value"));
            }
            let v = args.remove(i + 1);
            args.remove(i);
            Ok(Some(v))
        }
    }
}

fn take_all(args: &mut Vec<String>, flag: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    while let Some(v) = take_value(args, flag)? {
        out.push(v);
    }
    Ok(out)
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    match args.iter().position(|a| a == flag) {
        Some(i) => {
            args.remove(i);
            true
        }
        None => false,
    }
}

fn test(dir: &str, report_to: Option<String>, in_process: bool) -> Result<ExitCode, String> {
    let opts = Options {
        runner: runner(in_process)?,
        limits: Limits::default(),
    };
    let report = conformance::test(&PathBuf::from(dir), &opts);
    let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    match report_to {
        Some(path) => std::fs::write(&path, json + "\n").map_err(|e| format!("{path}: {e}"))?,
        None => println!("{json}"),
    }
    eprint!("{}", report.summary());
    Ok(if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn install(dir: &str, into: Option<String>) -> Result<ExitCode, String> {
    let types = TypeRegistry::builtin();
    let pkg = Package::load(&PathBuf::from(dir), &types)?;
    let opts = Options {
        runner: runner(false)?,
        limits: Limits::default(),
    };
    let report = conformance::test(&pkg.dir, &opts);
    eprint!("{}", report.summary());
    if !report.ok {
        return Ok(ExitCode::from(1));
    }
    let into = into.map_or_else(package::default_extensions_dir, PathBuf::from);
    let target = package::install(&pkg, &into, &report)?;
    eprintln!(
        "\ninstalled {} {} to {}\n\nThe person now sets up in easy-bizz:\n{}",
        pkg.manifest.id,
        pkg.manifest.version,
        target.display(),
        scaffold::setup_lines(&pkg.manifest)
    );
    Ok(ExitCode::SUCCESS)
}

fn new(mut args: Vec<String>) -> Result<ExitCode, String> {
    let parent = take_value(&mut args, "--dir")?.unwrap_or_else(|| ".".into());
    let name = take_value(&mut args, "--name")?;
    let produces = take_value(&mut args, "--produces")?.unwrap_or_else(|| "kassenbeleg".into());
    let trigger = take_value(&mut args, "--trigger")?.unwrap_or_else(|| "manual".into());
    let origins = take_all(&mut args, "--origin")?;
    let credentials = take_all(&mut args, "--credential")?
        .iter()
        .map(|c| scaffold::parse_credential(c))
        .collect::<Result<Vec<_>, _>>()?;
    let folders = take_all(&mut args, "--folder")?
        .iter()
        .map(|f| scaffold::parse_folder(f))
        .collect();
    let mailboxes = take_all(&mut args, "--mailbox")?
        .iter()
        .map(|b| scaffold::parse_mailbox(b))
        .collect();
    let [id] = args.as_slice() else {
        return Err(format!("new takes one id, got {args:?}"));
    };
    let n = NewExtension {
        id: id.clone(),
        name: name.unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string()),
        produces: produces.split(',').map(|s| s.trim().to_string()).collect(),
        trigger: scaffold::parse_trigger(&trigger)?,
        origins,
        credentials,
        folders,
        mailboxes,
    };
    let dir = scaffold::create(&PathBuf::from(parent), &n)?;
    eprintln!(
        "created {}\nnext: fill the TODOs in main.rhai, add synthetic fixtures, run `easy-bizz-ext test {}`",
        dir.display(),
        dir.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return usage("no command");
    }
    let cmd = args.remove(0);
    let result = match cmd.as_str() {
        "worker" => return ExitCode::from(u8::try_from(worker::worker_main()).unwrap_or(1)),
        "spec" => {
            print!("{HOST_API}");
            Ok(ExitCode::SUCCESS)
        }
        "schema" => {
            print!("{}", intake::manifest::SCHEMA);
            Ok(ExitCode::SUCCESS)
        }
        "new" => new(args),
        "test" => (|| {
            let report = take_value(&mut args, "--report")?;
            let in_process = take_flag(&mut args, "--in-process");
            let [dir] = args.as_slice() else {
                return Err("test takes one directory".to_string());
            };
            test(dir, report, in_process)
        })(),
        "install" => (|| {
            let into = take_value(&mut args, "--into")?;
            let [dir] = args.as_slice() else {
                return Err("install takes one directory".to_string());
            };
            install(dir, into)
        })(),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        other => return usage(&format!("unknown command {other}")),
    };
    match result {
        Ok(code) => code,
        Err(e) => usage(&e),
    }
}
