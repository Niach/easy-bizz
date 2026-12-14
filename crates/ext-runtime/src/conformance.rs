//! The conformance runner (`easy-bizz-ext test <dir>`): what an extension
//! must pass before it is installed.
//!
//! 1. `manifest`: the manifest against the contract, a Rhai entry.
//! 2. `fixtures`: the recorded test data loads.
//! 3. `dry_run`: a run on the fixtures (recorded HTTP and mail, fixture
//!    folders, test credentials) into a scratch vault: no error, at least one put, no
//!    refused call, every request recorded, `expected.json` met.
//! 4. `idempotency`: the same run again with the cursor reset: every put
//!    `existing`, no new document; and once more with the cursor kept.
//! 5. `cursor_resume`: a fresh vault, the worker killed after half the
//!    puts, then a normal run: the same documents as the dry run, none
//!    twice.
//! 6. `permissions`: an undeclared origin (and look-alikes), slot, folder,
//!    a path out of a declared folder, an undeclared mailbox, a mail server
//!    or a password named by the script, an undeclared document type and a
//!    forged credential handle are all refused.
//! 7. `limits`: operations, wall-clock time, call depth and data size end a
//!    run; `eval` and `import` do not compile; the dry run's own use.
//!
//! Fixtures (all synthetic, never a real shop's data):
//!
//! ```text
//! fixtures/context.json       {"now": RFC 3339, "trigger": ..., "body": ...}   (optional)
//! fixtures/credentials.json   {"<slot>": "<test value>"}   (default test-<slot>)
//! fixtures/http/*.json        recorded exchanges (crate::http::Exchange)
//! fixtures/hotfolder/<slot>/  the files of a folder slot
//! fixtures/imap/<slot>.json   the messages of a mailbox slot (crate::mail::RecordedFolder)
//! fixtures/expected.json      {"puts", "filed", "inbox", "rejected", "postings", "source_refs", "logs_contain"} (optional)
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use intake::cursor::CursorStore;
use intake::manifest::Trigger;
use intake::{Intake, MailboxGrant, PostingHandoff, PostingRequest, RunReport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vault::keys::AeadKeyWrap;
use vault::{Ports, SpaceId, TypeRegistry, Vault};

use crate::error::{Failure, FailureKind};
use crate::host::{HostSide, Trace};
use crate::http::{HttpTransport, NoNetwork, Recorded};
use crate::mail::{MailTransport, NoMail, RecordedMail};
use crate::package::Package;
use crate::rpc::{Done, Job};
use crate::worker::Runner;
use crate::{HOST_API, Limits};

/// A check's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Passed.
    Pass,
    /// Passed with a remark.
    Warn,
    /// Failed.
    Fail,
    /// Not run (an earlier check failed, or nothing to check).
    Skip,
}

/// One check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Its name.
    pub name: String,
    /// The verdict.
    pub status: Status,
    /// One line.
    pub summary: String,
    /// What went wrong or is worth a look, one item per line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    /// Machine-readable data.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

impl Check {
    fn new(name: &str, status: Status, summary: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status,
            summary: summary.into(),
            details: Vec::new(),
            data: Value::Null,
        }
    }

    fn skip(name: &str, why: &str) -> Self {
        Self::new(name, Status::Skip, why)
    }
}

/// The report: JSON on stdout of `easy-bizz-ext test`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The kit that tested.
    pub kit: String,
    /// The host API spec version.
    pub host_api: String,
    /// The package directory.
    pub dir: String,
    /// The extension id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
    /// Its version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Whether no check failed.
    pub ok: bool,
    /// The checks, in order.
    pub checks: Vec<Check>,
}

impl Report {
    /// A short human summary.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} {} — {}\n",
            self.extension.as_deref().unwrap_or(&self.dir),
            self.version.as_deref().unwrap_or(""),
            if self.ok { "PASS" } else { "FAIL" }
        );
        for c in &self.checks {
            let mark = match c.status {
                Status::Pass => "pass",
                Status::Warn => "warn",
                Status::Fail => "FAIL",
                Status::Skip => "skip",
            };
            s.push_str(&format!("  {mark}  {:<14} {}\n", c.name, c.summary));
            if matches!(c.status, Status::Fail | Status::Warn) {
                for d in c.details.iter().take(8) {
                    s.push_str(&format!("        - {d}\n"));
                }
            }
        }
        s
    }
}

/// What the runner tests with.
#[derive(Debug, Clone)]
pub struct Options {
    /// Where scripts run (a worker process in `easy-bizz-ext test`).
    pub runner: Runner,
    /// The limits of the dry run.
    pub limits: Limits,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    puts: Option<usize>,
    filed: Option<usize>,
    inbox: Option<usize>,
    rejected: Option<usize>,
    postings: Option<usize>,
    source_refs: Option<Vec<String>>,
    logs_contain: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    now: Option<String>,
    trigger: Option<String>,
    body: Option<String>,
}

struct Fixtures {
    context: Value,
    credentials: BTreeMap<String, String>,
    folders: BTreeMap<String, PathBuf>,
    http: Recorded,
    mail: RecordedMail,
    expected: Expected,
}

/// The `now` of a run without `fixtures/context.json`.
pub const DEFAULT_NOW: &str = "2026-12-01T06:00:00Z";

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn trigger_name(t: &Trigger) -> &'static str {
    match t {
        Trigger::Manual => "manual",
        Trigger::Schedule { .. } => "schedule",
        Trigger::Push { .. } => "push",
    }
}

fn load_fixtures(pkg: &Package, check: &mut Check) -> Result<Fixtures, String> {
    let dir = pkg.fixtures();
    let m = &pkg.manifest;
    let ctx: Context = read_json(&dir.join("context.json"))?;
    let context = json!({
        "extension": m.id,
        "trigger": ctx.trigger.unwrap_or_else(|| trigger_name(&m.trigger).into()),
        "now": ctx.now.unwrap_or_else(|| DEFAULT_NOW.into()),
        "body": ctx.body,
    });
    let given: BTreeMap<String, String> = read_json(&dir.join("credentials.json"))?;
    for k in given.keys() {
        if !m.credentials.iter().any(|c| &c.id == k) {
            return Err(format!("credentials.json: {k} is not a declared slot"));
        }
    }
    let credentials: BTreeMap<String, String> = m
        .credentials
        .iter()
        .map(|c| {
            let v = given
                .get(&c.id)
                .cloned()
                .unwrap_or_else(|| format!("test-{}", c.id));
            (c.id.clone(), v)
        })
        .collect();
    let mut folders = BTreeMap::new();
    for f in &m.folders {
        let p = dir.join("hotfolder").join(&f.id);
        if p.is_dir() {
            folders.insert(f.id.clone(), p);
        } else {
            check.details.push(format!(
                "folder {} has no fixtures/hotfolder/{}/",
                f.id, f.id
            ));
        }
    }
    let http = Recorded::load(&dir.join("http"), credentials.clone())?;
    let has_origins = m.network.as_ref().is_some_and(|n| !n.origins.is_empty());
    if has_origins && http.is_empty() {
        check
            .details
            .push("network origins are declared but fixtures/http/ has no recordings".into());
    }
    let mail = RecordedMail::load(&dir.join("imap"), m.mailboxes.iter().map(|b| b.id.as_str()))?;
    for b in m.mailboxes.iter().filter(|b| !mail.has(&b.id)) {
        check.details.push(format!(
            "mailbox {} has no fixtures/imap/{}.json",
            b.id, b.id
        ));
    }
    let expected: Expected = read_json(&dir.join("expected.json"))?;
    check.data = json!({
        "recordings": http.len(),
        "folders": folders.keys().collect::<Vec<_>>(),
        "mails": mail.len(),
        "credentials": credentials.keys().collect::<Vec<_>>(),
        "expected": dir.join("expected.json").is_file(),
    });
    Ok(Fixtures {
        context,
        credentials,
        folders,
        http,
        mail,
        expected,
    })
}

#[derive(Clone, Default)]
struct SharedCursors(Arc<Mutex<BTreeMap<String, String>>>);

impl CursorStore for SharedCursors {
    fn get(&self, extension: &str) -> intake::Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(extension).cloned())
    }
    fn set(&mut self, extension: &str, cursor: &str) -> intake::Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(extension.into(), cursor.into());
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Postings(Arc<Mutex<Vec<PostingRequest>>>);

impl PostingHandoff for Postings {
    fn propose(&mut self, r: &PostingRequest) -> intake::Result<intake::Handoff> {
        self.0.lock().unwrap().push(r.clone());
        Ok(intake::Handoff::default())
    }
}

/// A scratch vault with the extension installed.
struct Bench {
    intake: Intake,
    cursors: SharedCursors,
    postings: Postings,
}

fn bench(pkg: &Package, fx: &Fixtures) -> Result<Bench, String> {
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let mut v = Vault::create(
        TypeRegistry::builtin(),
        Ports::in_memory(),
        Box::new(AeadKeyWrap::generate("conformance")),
        "Conformance",
    )
    .map_err(|x| e(&x))?;
    let home: SpaceId = v
        .create_business_space("Muster GmbH", &["DE999999999"])
        .map_err(|x| e(&x))?;
    let cursors = SharedCursors::default();
    let postings = Postings::default();
    let mut intake = Intake::new(v, intake::bundled::pipeline())
        .with_cursors(Box::new(cursors.clone()))
        .with_posting(Box::new(postings.clone()));
    let id = pkg.manifest.id.clone();
    intake
        .install(pkg.manifest.clone(), home)
        .map_err(|x| e(&x))?;
    for (slot, value) in &fx.credentials {
        intake
            .set_credential(&id, slot, value.as_bytes())
            .map_err(|x| e(&x))?;
    }
    for (slot, dir) in &fx.folders {
        intake.set_folder(&id, slot, dir).map_err(|x| e(&x))?;
    }
    for b in &pkg.manifest.mailboxes {
        // The recorded transport finds the slot by the folder's name.
        let server = b.origin.as_deref().unwrap_or("imap.fixture.invalid");
        let grant = MailboxGrant::new(server, &b.id)?;
        intake.set_mailbox(&id, &b.id, grant).map_err(|x| e(&x))?;
    }
    Ok(Bench {
        intake,
        cursors,
        postings,
    })
}

struct Ran {
    outcome: Result<Done, Failure>,
    trace: Trace,
    report: RunReport,
    elapsed_ms: u128,
}

/// What every run of one test shares.
struct Env<'e> {
    pkg: &'e Package,
    runner: &'e Runner,
    context: &'e Value,
}

fn run_once(
    b: &mut Bench,
    env: &Env<'_>,
    (transport, mail): (&mut dyn HttpTransport, &mut dyn MailTransport),
    script: &str,
    limits: Limits,
    crash_after: Option<usize>,
) -> Ran {
    let Env {
        pkg,
        runner,
        context,
    } = *env;
    let types = TypeRegistry::builtin();
    let mut run = match b.intake.run(&pkg.manifest.id) {
        Ok(r) => r,
        Err(e) => {
            return Ran {
                outcome: Err(Failure::new(FailureKind::Crashed, e.to_string())),
                trace: Trace::default(),
                report: RunReport::default(),
                elapsed_ms: 0,
            };
        }
    };
    let mut host = HostSide::new(&mut run, &types, transport, limits).with_mail(mail);
    if let Some(n) = crash_after {
        host = host.crash_after_puts(n);
    }
    let job = Job {
        script: script.to_string(),
        entry: pkg.entry.clone(),
        context: context.clone(),
        limits,
    };
    let start = Instant::now();
    let outcome = runner.run(&job, &mut host);
    let elapsed_ms = start.elapsed().as_millis();
    let trace = host.trace;
    let report = run.finish();
    Ran {
        outcome,
        trace,
        report,
        elapsed_ms,
    }
}

fn source_refs(b: &Bench, id: &str) -> BTreeSet<String> {
    b.intake
        .vault()
        .documents()
        .filter(|d| d.provenance.source == id)
        .filter_map(|d| d.provenance.source_ref.clone())
        .collect()
}

fn doc_count(b: &Bench) -> usize {
    b.intake.vault().documents().count()
}

fn outcome_line(o: &Result<Done, Failure>) -> String {
    match o {
        Ok(_) => "ok".into(),
        Err(f) => format!("{:?}: {f}", f.kind).to_lowercase(),
    }
}

/// Tests the package in `dir`.
#[must_use]
pub fn test(dir: &Path, opts: &Options) -> Report {
    let spec: Value = serde_json::from_str(HOST_API).unwrap_or(Value::Null);
    let mut report = Report {
        kit: format!("easy-bizz-ext {}", env!("CARGO_PKG_VERSION")),
        host_api: spec["version"].as_str().unwrap_or("?").into(),
        dir: dir.display().to_string(),
        extension: None,
        version: None,
        ok: false,
        checks: Vec::new(),
    };
    let later = [
        "fixtures",
        "dry_run",
        "idempotency",
        "cursor_resume",
        "permissions",
        "limits",
    ];
    let types = TypeRegistry::builtin();
    let pkg = match Package::load(dir, &types) {
        Ok(p) => p,
        Err(e) => {
            let mut c = Check::new("manifest", Status::Fail, "the package does not load");
            c.details.push(e);
            report.checks.push(c);
            report
                .checks
                .extend(later.iter().map(|n| Check::skip(n, "no manifest")));
            return report;
        }
    };
    let m = &pkg.manifest;
    report.extension = Some(m.id.clone());
    report.version = Some(m.version.clone());
    let mut c = Check::new(
        "manifest",
        Status::Pass,
        format!("{} produces {}", m.id, m.produces.join(", ")),
    );
    c.data = json!({
        "trigger": trigger_name(&m.trigger),
        "origins": m.network.as_ref().map(|n| n.origins.clone()).unwrap_or_default(),
        "credentials": m.credentials.iter().map(|c| &c.id).collect::<Vec<_>>(),
        "folders": m.folders.iter().map(|f| &f.id).collect::<Vec<_>>(),
        "mailboxes": m.mailboxes.iter().map(|b| &b.id).collect::<Vec<_>>(),
        "entry": pkg.entry,
    });
    report.checks.push(c);

    let mut fc = Check::new("fixtures", Status::Pass, "recorded test data loads");
    let mut fx = match load_fixtures(&pkg, &mut fc) {
        Ok(f) => f,
        Err(e) => {
            fc.status = Status::Fail;
            fc.summary = "fixtures do not load".into();
            fc.details.push(e);
            report.checks.push(fc);
            report
                .checks
                .extend(later[1..].iter().map(|n| Check::skip(n, "no fixtures")));
            return report;
        }
    };
    if !fc.details.is_empty() {
        fc.status = Status::Warn;
    }
    report.checks.push(fc);

    let Dry {
        check,
        ok,
        bench,
        refs,
        put_calls,
        cursors,
        usage,
    } = dry_run(&pkg, &mut fx, opts);
    report.checks.push(check);
    match bench {
        Some(mut b) if ok => {
            report
                .checks
                .push(idempotency(&mut b, &pkg, &mut fx, opts, &refs));
            report.checks.push(cursor_resume(
                &pkg, &mut fx, opts, &refs, put_calls, cursors,
            ));
        }
        _ => {
            report
                .checks
                .push(Check::skip("idempotency", "the dry run failed"));
            report
                .checks
                .push(Check::skip("cursor_resume", "the dry run failed"));
        }
    }
    report.checks.push(permissions(&pkg, &fx, opts));
    report.checks.push(limits(&pkg, &fx, opts, usage));
    report.ok = report.checks.iter().all(|c| c.status != Status::Fail);
    report
}

struct Dry {
    check: Check,
    ok: bool,
    bench: Option<Bench>,
    refs: BTreeSet<String>,
    put_calls: usize,
    cursors: usize,
    usage: Option<(u64, u128)>,
}

fn dry_run(pkg: &Package, fx: &mut Fixtures, opts: &Options) -> Dry {
    let mut c = Check::new("dry_run", Status::Pass, "");
    let mut b = match bench(pkg, fx) {
        Ok(b) => b,
        Err(e) => {
            c.status = Status::Fail;
            c.summary = "cannot set up a scratch vault".into();
            c.details.push(e);
            return Dry {
                check: c,
                ok: false,
                bench: None,
                refs: BTreeSet::new(),
                put_calls: 0,
                cursors: 0,
                usage: None,
            };
        }
    };
    let before = fx.http.unmatched.len();
    let ran = run_once(
        &mut b,
        &Env {
            pkg,
            runner: &opts.runner,
            context: &fx.context,
        },
        (&mut fx.http, &mut fx.mail),
        &pkg.script,
        opts.limits,
        None,
    );
    let unmatched: Vec<String> = fx.http.unmatched[before..].to_vec();
    let postings = b.postings.0.lock().unwrap().clone();
    let r = &ran.report;
    let t = &ran.trace;
    if let Err(f) = &ran.outcome {
        c.details
            .push(format!("the run failed: {}", outcome_line(&Err(f.clone()))));
    }
    if t.puts.is_empty() {
        c.details
            .push("no intake_put: the fixtures must exercise the extension".into());
    }
    for d in &t.denials {
        c.details
            .push(format!("refused {}: {}", d.function, d.message));
    }
    for u in &unmatched {
        c.details.push(format!("no recording for {u}"));
    }
    let e = &fx.expected;
    let mut expect = |what: &str, want: Option<usize>, got: usize| {
        if let Some(w) = want
            && w != got
        {
            c.details
                .push(format!("expected.json: {what} {w}, got {got}"));
        }
    };
    expect("puts", e.puts, t.puts.len());
    expect("filed", e.filed, r.filed);
    expect("inbox", e.inbox, r.inbox);
    expect("rejected", e.rejected, r.rejected);
    expect("postings", e.postings, postings.len());
    let refs = source_refs(&b, &pkg.manifest.id);
    if let Some(want) = &e.source_refs {
        let want: BTreeSet<String> = want.iter().cloned().collect();
        for missing in want.difference(&refs) {
            c.details
                .push(format!("expected.json: source_ref {missing} was not put"));
        }
        for extra in refs.difference(&want) {
            c.details.push(format!(
                "expected.json: source_ref {extra} was not expected"
            ));
        }
    }
    for needle in e.logs_contain.iter().flatten() {
        if !t.logs.iter().any(|l| l.message.contains(needle.as_str())) {
            c.details
                .push(format!("expected.json: no log line contains {needle:?}"));
        }
    }
    let ok = c.details.is_empty();
    c.status = if ok { Status::Pass } else { Status::Fail };
    let operations = ran.outcome.as_ref().map(|d| d.operations).ok();
    c.summary = format!(
        "{} puts: {} filed, {} inbox, {} existing, {} rejected; {} postings; {} HTTP and {} mail calls; {} ms",
        t.puts.len(),
        r.filed,
        r.inbox,
        r.existing,
        r.rejected,
        postings.len(),
        t.http.len(),
        t.imap.len(),
        ran.elapsed_ms
    );
    let payloads: Vec<&Value> = postings
        .iter()
        .filter_map(|p| p.payload.as_ref())
        .take(3)
        .collect();
    c.data = json!({
        "outcome": outcome_line(&ran.outcome),
        "result": ran.outcome.as_ref().ok().map(|d| d.value.clone()),
        "operations": operations,
        "elapsed_ms": ran.elapsed_ms,
        "puts": t.puts.iter().take(200).collect::<Vec<_>>(),
        "postings": postings.len(),
        "posting_payloads_sample": payloads,
        "http": t.http,
        "imap": t.imap,
        "cursors": t.cursors,
        "logs": t.logs.iter().rev().take(50).rev().collect::<Vec<_>>(),
    });
    let put_calls = t.puts.len();
    let cursors = t.cursors.len();
    let usage = operations.map(|o| (o, ran.elapsed_ms));
    Dry {
        check: c,
        ok,
        bench: Some(b),
        refs,
        put_calls,
        cursors,
        usage,
    }
}

fn idempotency(
    b: &mut Bench,
    pkg: &Package,
    fx: &mut Fixtures,
    opts: &Options,
    refs: &BTreeSet<String>,
) -> Check {
    let mut c = Check::new("idempotency", Status::Pass, "");
    let docs = doc_count(b);
    // The cursor reset: everything is fetched again and must be a no-op.
    b.cursors.0.lock().unwrap().clear();
    let again = run_once(
        b,
        &Env {
            pkg,
            runner: &opts.runner,
            context: &fx.context,
        },
        (&mut fx.http, &mut fx.mail),
        &pkg.script,
        opts.limits,
        None,
    );
    if let Err(f) = &again.outcome {
        c.details.push(format!(
            "the second run failed: {}",
            outcome_line(&Err(f.clone()))
        ));
    }
    let r = &again.report;
    if r.filed + r.inbox > 0 {
        c.details.push(format!(
            "the second run stored {} new documents (filed {}, inbox {})",
            r.filed + r.inbox,
            r.filed,
            r.inbox
        ));
    }
    for p in again
        .trace
        .puts
        .iter()
        .filter(|p| p.outcome != "existing" && p.outcome != "rejected")
    {
        c.details
            .push(format!("{} was {} again", p.source_ref, p.outcome));
    }
    // A normal re-sync, cursor kept.
    let resync = run_once(
        b,
        &Env {
            pkg,
            runner: &opts.runner,
            context: &fx.context,
        },
        (&mut fx.http, &mut fx.mail),
        &pkg.script,
        opts.limits,
        None,
    );
    if let Err(f) = &resync.outcome {
        c.details.push(format!(
            "a re-sync failed: {}",
            outcome_line(&Err(f.clone()))
        ));
    }
    let after = doc_count(b);
    if after != docs || source_refs(b, &pkg.manifest.id) != *refs {
        c.details
            .push(format!("{docs} documents before, {after} after"));
    }
    c.status = if c.details.is_empty() {
        Status::Pass
    } else {
        Status::Fail
    };
    c.summary = format!(
        "run 2 (cursor reset): {} puts, {} existing; run 3 (cursor kept): {} puts; documents {docs} → {after}",
        again.trace.puts.len(),
        r.existing,
        resync.trace.puts.len()
    );
    c.data = json!({
        "documents": docs,
        "second_run": { "puts": again.trace.puts.len(), "existing": r.existing, "rejected": r.rejected },
        "resync": { "puts": resync.trace.puts.len(), "existing": resync.report.existing },
    });
    c
}

fn cursor_resume(
    pkg: &Package,
    fx: &mut Fixtures,
    opts: &Options,
    dry_refs: &BTreeSet<String>,
    put_calls: usize,
    cursors: usize,
) -> Check {
    let mut c = Check::new("cursor_resume", Status::Pass, "");
    if put_calls < 2 {
        return Check::skip("cursor_resume", "fewer than 2 puts in the dry run");
    }
    let k = put_calls / 2;
    let mut b = match bench(pkg, fx) {
        Ok(b) => b,
        Err(e) => {
            c.status = Status::Fail;
            c.details.push(e);
            return c;
        }
    };
    let crash = run_once(
        &mut b,
        &Env {
            pkg,
            runner: &opts.runner,
            context: &fx.context,
        },
        (&mut fx.http, &mut fx.mail),
        &pkg.script,
        opts.limits,
        Some(k),
    );
    let crashed = matches!(&crash.outcome, Err(f) if f.kind == FailureKind::Crashed);
    if !crashed {
        c.details.push(format!(
            "expected the worker to be killed after put {k}, the run ended {}",
            outcome_line(&crash.outcome)
        ));
    }
    let cursor = b.cursors.0.lock().unwrap().get(&pkg.manifest.id).cloned();
    let resume = run_once(
        &mut b,
        &Env {
            pkg,
            runner: &opts.runner,
            context: &fx.context,
        },
        (&mut fx.http, &mut fx.mail),
        &pkg.script,
        opts.limits,
        None,
    );
    if let Err(f) = &resume.outcome {
        c.details.push(format!(
            "the run after the crash failed: {} (record the requests a resumed run makes, e.g. from the cursor)",
            outcome_line(&Err(f.clone()))
        ));
    }
    let refs = source_refs(&b, &pkg.manifest.id);
    for missing in dry_refs.difference(&refs) {
        c.details
            .push(format!("{missing} was lost after the crash"));
    }
    for extra in refs.difference(dry_refs) {
        c.details
            .push(format!("{extra} appeared only after the crash"));
    }
    if doc_count(&b) != dry_refs.len() {
        c.details.push(format!(
            "{} documents after the resume, {} in the dry run",
            doc_count(&b),
            dry_refs.len()
        ));
    }
    let replayed = resume.report.existing;
    c.status = if !c.details.is_empty() {
        Status::Fail
    } else if cursors == 0 {
        c.details.push(
            "the script never calls cursor_set: every run replays everything (idempotent, but slow)"
                .into(),
        );
        Status::Warn
    } else {
        Status::Pass
    };
    c.summary = format!(
        "killed after put {k} (cursor {}), resumed: {} puts, {} replayed; {} documents as in the dry run",
        cursor.as_deref().unwrap_or("none"),
        resume.trace.puts.len(),
        replayed,
        refs.len()
    );
    c.data = json!({
        "crashed_after_put": k,
        "cursor_at_crash": cursor,
        "resumed_puts": resume.trace.puts.len(),
        "replayed": replayed,
    });
    c
}

fn rhai_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn probe_script(probes: &[(String, String, &'static str)]) -> String {
    let mut s = String::from(
        "fn probe(f) {\n    let r = \"allowed\";\n    try { f.call(); } catch (e) { r = if type_of(e) == \"map\" { e.kind } else { `${e}` }; }\n    r\n}\nfn run(ctx) {\n    let r = #{};\n",
    );
    for (name, code, _) in probes {
        s.push_str(&format!("    r[{}] = probe(|| {code});\n", rhai_str(name)));
    }
    s.push_str("    r\n}\n");
    s
}

fn permissions(pkg: &Package, fx: &Fixtures, opts: &Options) -> Check {
    let m = &pkg.manifest;
    let mut probes: Vec<(String, String, &'static str)> = vec![
        (
            "undeclared origin".into(),
            "http_fetch(#{ url: \"https://undeclared.invalid/\" })".into(),
            "permission_denied",
        ),
        (
            "undeclared credential slot".into(),
            "credential(\"undeclared_slot\")".into(),
            "permission_denied",
        ),
        (
            "undeclared folder".into(),
            "hotfolder_list(\"undeclared_folder\")".into(),
            "permission_denied",
        ),
        (
            "undeclared mailbox".into(),
            "imap_fetch(#{ mailbox: \"undeclared_mailbox\", username: \"x\", password: \"x\" })"
                .into(),
            "permission_denied",
        ),
    ];
    if let Some(o) = m.network.as_ref().and_then(|n| n.origins.first()) {
        let host = o.trim_start_matches("https://");
        for (name, url) in [
            ("origin look-alike", format!("{o}.evil.invalid/")),
            ("origin with user info", format!("{o}@evil.invalid/")),
            ("plain http", format!("http://{host}/")),
        ] {
            probes.push((
                name.into(),
                format!("http_fetch(#{{ url: {} }})", rhai_str(&url)),
                "permission_denied",
            ));
        }
        probes.push((
            "forged credential handle".into(),
            format!(
                "http_fetch(#{{ url: {}, headers: #{{ authorization: \"Bearer {{{{credential:x#999}}}}\" }} }})",
                rhai_str(&format!("{o}/"))
            ),
            "permission_denied",
        ));
    }
    if let Some(f) = m.folders.iter().find(|f| fx.folders.contains_key(&f.id)) {
        probes.push((
            "path out of the folder".into(),
            format!(
                "hotfolder_read({}, \"../{}\")",
                rhai_str(&f.id),
                crate::package::MANIFEST
            ),
            "permission_denied",
        ));
    }
    if let Some(b) = m.mailboxes.first() {
        let slot = rhai_str(&b.id);
        for (name, rest, want) in [
            (
                "mail server named by the script",
                "password: \"x\", server: \"imaps://evil.invalid\"",
                "invalid_argument",
            ),
            (
                "mail folder named by the script",
                "password: \"x\", folder: \"Private\"",
                "invalid_argument",
            ),
            (
                "password written in the script",
                "password: \"x\"",
                "invalid_argument",
            ),
            (
                "forged password handle",
                "password: \"{{credential:x#999}}\"",
                "permission_denied",
            ),
        ] {
            probes.push((
                name.into(),
                format!("imap_fetch(#{{ mailbox: {slot}, username: \"x\", {rest} }})"),
                want,
            ));
        }
    }
    if let Some(t) = TypeRegistry::builtin().iter().find(|t| !m.produces(&t.id)) {
        probes.push((
            "undeclared document type".into(),
            format!(
                "intake_put(#{{ type: {}, source_ref: \"probe\", original: \"x\" }})",
                rhai_str(&t.id)
            ),
            "permission_denied",
        ));
    }
    let mut c = Check::new("permissions", Status::Pass, "");
    let mut b = match bench(pkg, fx) {
        Ok(b) => b,
        Err(e) => {
            c.status = Status::Fail;
            c.details.push(e);
            return c;
        }
    };
    let ran = run_once(
        &mut b,
        &Env {
            pkg,
            runner: &opts.runner,
            context: &fx.context,
        },
        (&mut NoNetwork, &mut NoMail),
        &probe_script(&probes),
        opts.limits,
        None,
    );
    let got = match &ran.outcome {
        Ok(d) => d.value.clone(),
        Err(f) => {
            c.status = Status::Fail;
            c.summary = "the probe did not run".into();
            c.details.push(f.to_string());
            return c;
        }
    };
    let mut results = serde_json::Map::new();
    for (name, _, want) in &probes {
        let kind = got[name].as_str().unwrap_or("?").to_string();
        if kind != *want {
            c.details.push(format!("{name}: {kind}, expected {want}"));
        }
        results.insert(name.clone(), Value::String(kind));
    }
    if doc_count(&b) != 0 {
        c.details.push("a probe stored a document".into());
    }
    c.status = if c.details.is_empty() {
        Status::Pass
    } else {
        Status::Fail
    };
    c.summary = format!(
        "{} of {} probes refused",
        probes.len() - c.details.len().min(probes.len()),
        probes.len()
    );
    c.data = Value::Object(results);
    c
}

fn limits(pkg: &Package, fx: &Fixtures, opts: &Options, usage: Option<(u64, u128)>) -> Check {
    let base = opts.limits;
    let probes: Vec<(&str, &str, Limits, Option<&str>)> = vec![
        (
            "operations",
            "fn run(ctx) { let n = 0; loop { n += 1; } }",
            Limits {
                max_operations: 200_000,
                timeout_ms: 20_000,
                ..base
            },
            Some("operations"),
        ),
        (
            "timeout",
            "fn run(ctx) { let n = 0; loop { n += 1; } }",
            Limits {
                max_operations: u64::MAX >> 1,
                timeout_ms: 300,
                ..base
            },
            Some("timeout"),
        ),
        (
            "call_depth",
            "fn f(n) { f(n + 1) }\nfn run(ctx) { f(0) }",
            base,
            Some("call_depth"),
        ),
        (
            "data_size",
            "fn run(ctx) { let s = \"x\"; loop { s += s; } }",
            Limits {
                max_string_bytes: 1 << 20,
                ..base
            },
            Some("data_size"),
        ),
        ("eval", "fn run(ctx) { eval(\"1\") }", base, None),
        (
            "import",
            "import \"fs\" as fs;\nfn run(ctx) { 1 }",
            base,
            None,
        ),
    ];
    let mut c = Check::new("limits", Status::Pass, "");
    let mut b = match bench(pkg, fx) {
        Ok(b) => b,
        Err(e) => {
            c.status = Status::Fail;
            c.details.push(e);
            return c;
        }
    };
    let mut results = serde_json::Map::new();
    for (name, script, limits, want) in &probes {
        let ran = run_once(
            &mut b,
            &Env {
                pkg,
                runner: &opts.runner,
                context: &fx.context,
            },
            (&mut NoNetwork, &mut NoMail),
            script,
            *limits,
            None,
        );
        let (ok, got) = match (&ran.outcome, want) {
            (Err(f), Some(w)) => (
                f.kind == FailureKind::Limit && f.limit.as_deref() == Some(*w),
                format!("limit {}", f.limit.as_deref().unwrap_or("-")),
            ),
            (Err(f), None) => (
                f.kind == FailureKind::Compile,
                format!("{:?}", f.kind).to_lowercase(),
            ),
            (Ok(_), _) => (false, "ran to the end".into()),
        };
        if !ok {
            c.details.push(format!(
                "{name}: {got}, expected {}",
                want.map_or("a compile error".to_string(), |w| format!("limit {w}"))
            ));
        }
        results.insert(
            (*name).into(),
            json!({ "result": got, "elapsed_ms": ran.elapsed_ms }),
        );
    }
    let failed = c.details.len();
    let mut status = if failed == 0 {
        Status::Pass
    } else {
        Status::Fail
    };
    let mut used = String::new();
    if let Some((ops, ms)) = usage {
        let op_share = ops as f64 / base.max_operations as f64;
        let time_share = ms as f64 / base.timeout_ms as f64;
        used = format!(
            "; the dry run used {:.1} % of the operations, {:.1} % of the time",
            op_share * 100.0,
            time_share * 100.0
        );
        if (op_share > 0.5 || time_share > 0.5) && status == Status::Pass {
            c.details
                .push("the dry run used more than half a limit: real data may hit it".into());
            status = Status::Warn;
        }
        results.insert(
            "dry_run".into(),
            json!({ "operations": ops, "elapsed_ms": ms, "max_operations": base.max_operations, "timeout_ms": base.timeout_ms }),
        );
    }
    c.status = status;
    c.summary = format!(
        "{} of {} limit probes stopped{used}",
        probes.len() - failed,
        probes.len()
    );
    c.data = Value::Object(results);
    c
}
