//! A scratch vault with one extension installed, and a way to run a script
//! against it.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ext_runtime::host::{HostSide, Trace};
use ext_runtime::http::HttpTransport;
use ext_runtime::rpc::{Done, Job};
use ext_runtime::worker::Runner;
use ext_runtime::{Failure, Limits};
use intake::{Intake, Manifest, PostingHandoff, PostingRequest};
use serde_json::{Value, json};
use vault::keys::AeadKeyWrap;
use vault::{Ports, TypeRegistry, Vault};

pub const MANIFEST: &str = r#"{
  "id": "test.intake.pos",
  "name": "Test POS",
  "version": "0.1.0",
  "produces": ["z_bon", "kassenbeleg"],
  "trigger": { "kind": "schedule", "every_minutes": 60 },
  "network": { "origins": ["https://api.pos.example"] },
  "files": true,
  "folders": [{ "id": "inbox", "label": "Inbox" }],
  "credentials": [{ "id": "api_token", "label": "API token", "kind": "api_key" }],
  "sandbox": { "entry": "main.rhai" }
}"#;

pub const SECRET: &str = "s3cret-token-value";

#[derive(Clone, Default)]
pub struct Postings(pub Arc<Mutex<Vec<PostingRequest>>>);

impl PostingHandoff for Postings {
    fn propose(&mut self, r: &PostingRequest) -> intake::Result<intake::Handoff> {
        self.0.lock().unwrap().push(r.clone());
        Ok(intake::Handoff::default())
    }
}

pub struct Bench {
    pub intake: Intake,
    pub postings: Postings,
    pub id: String,
    pub folder: tempfile::TempDir,
}

pub fn bench() -> Bench {
    let types = TypeRegistry::builtin();
    let mut v = Vault::create(
        TypeRegistry::builtin(),
        Ports::in_memory(),
        Box::new(AeadKeyWrap::generate("owner")),
        "Owner",
    )
    .unwrap();
    let shop = v.create_business_space("Muster GmbH", &[]).unwrap();
    let postings = Postings::default();
    let mut intake =
        Intake::new(v, intake::bundled::pipeline()).with_posting(Box::new(postings.clone()));
    let m = Manifest::parse(MANIFEST, &types).unwrap();
    let id = m.id.clone();
    intake.install(m, shop).unwrap();
    intake
        .set_credential(&id, "api_token", SECRET.as_bytes())
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    intake.set_folder(&id, "inbox", folder.path()).unwrap();
    Bench {
        intake,
        postings,
        id,
        folder,
    }
}

pub fn worker() -> Runner {
    Runner::process(PathBuf::from(env!("CARGO_BIN_EXE_easy-bizz-ext")))
}

pub fn run_with(
    b: &mut Bench,
    runner: &Runner,
    transport: &mut dyn HttpTransport,
    script: &str,
    limits: Limits,
    crash_after: Option<usize>,
) -> (Result<Done, Failure>, Trace) {
    let types = TypeRegistry::builtin();
    let mut run = b.intake.run(&b.id).unwrap();
    let mut host = HostSide::new(&mut run, &types, transport, limits);
    if let Some(n) = crash_after {
        host = host.crash_after_puts(n);
    }
    let job = Job {
        script: script.into(),
        entry: "main.rhai".into(),
        context: json!({ "extension": "test.intake.pos", "trigger": "manual", "now": "2026-12-01T06:00:00Z" }),
        limits,
    };
    let out = runner.run(&job, &mut host);
    (out, host.trace)
}

pub fn run(b: &mut Bench, script: &str) -> (Result<Done, Failure>, Trace) {
    run_with(
        b,
        &Runner::InProcess,
        &mut ext_runtime::http::NoNetwork,
        script,
        Limits::default(),
        None,
    )
}

pub fn value(r: &(Result<Done, Failure>, Trace)) -> Value {
    match &r.0 {
        Ok(d) => d.value.clone(),
        Err(f) => panic!("run failed: {f:?}\nlogs: {:?}", r.1.logs),
    }
}
