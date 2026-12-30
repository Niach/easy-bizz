//! The conformance runner and the CLI, on the reference DSFinV-K extension
//! and small test extensions.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use ext_runtime::conformance::{self, Options, Report, Status};
use ext_runtime::package::Package;
use ext_runtime::{HOST_API, Limits};
use rust_decimal::Decimal;
use serde::Deserialize;
use vault::{FieldValue, TypeRegistry};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn example() -> PathBuf {
    root().join("examples/extensions/dsfinvk-import")
}

fn test_ext(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/extensions")
        .join(name)
}

fn run_test(dir: &Path) -> Report {
    conformance::test(
        dir,
        &Options {
            runner: common::worker(),
            limits: Limits::default(),
        },
    )
}

fn status(r: &Report, name: &str) -> Status {
    r.checks.iter().find(|c| c.name == name).unwrap().status
}

#[test]
fn the_dsfinvk_reference_extension_passes() {
    let r = run_test(&example());
    assert!(r.ok, "{}", r.summary());
    for c in &r.checks {
        assert_eq!(c.status, Status::Pass, "{}", r.summary());
    }
}

#[test]
fn the_till_extension_passes() {
    let r = run_test(&root().join("examples/extensions/till-closings"));
    for c in &r.checks {
        assert_eq!(c.status, Status::Pass, "{}", r.summary());
    }
}

#[test]
fn the_imap_extension_passes() {
    let r = run_test(&root().join("examples/extensions/imap-intake"));
    for c in &r.checks {
        assert_eq!(c.status, Status::Pass, "{}", r.summary());
    }
    let p = r.checks.iter().find(|c| c.name == "permissions").unwrap();
    assert_eq!(
        p.data["mail server named by the script"],
        "invalid_argument"
    );
    assert_eq!(p.data["forged password handle"], "permission_denied");
}

#[test]
fn an_api_extension_passes_on_recorded_http() {
    let r = run_test(&test_ext("pos-api"));
    assert!(r.ok, "{}", r.summary());
    assert_eq!(status(&r, "cursor_resume"), Status::Pass, "{}", r.summary());
    assert_eq!(status(&r, "permissions"), Status::Pass, "{}", r.summary());
    // Look-alike origins and a forged handle are probed when origins exist.
    let p = r.checks.iter().find(|c| c.name == "permissions").unwrap();
    assert!(p.data.get("forged credential handle").is_some());
    assert!(p.data.get("origin look-alike").is_some());
}

#[test]
fn a_swallowed_denial_still_fails_the_dry_run() {
    let r = run_test(&test_ext("bad-origin"));
    assert!(!r.ok);
    let dry = r.checks.iter().find(|c| c.name == "dry_run").unwrap();
    assert_eq!(dry.status, Status::Fail);
    assert!(
        dry.details.iter().any(|d| d.contains("refused http_fetch")),
        "{:?}",
        dry.details
    );
}

#[test]
fn a_missing_manifest_is_reported_not_panicked() {
    let dir = tempfile::tempdir().unwrap();
    let r = run_test(dir.path());
    assert!(!r.ok);
    assert_eq!(status(&r, "manifest"), Status::Fail);
    assert_eq!(status(&r, "dry_run"), Status::Skip);
}

/// accounting's `CashClosing` (crates/accounting/src/cash.rs, PR #7), as
/// JSON: the payload must deserialize into it once accounting adds
/// `source_document`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct CashClosing {
    date: chrono::NaiveDate,
    register_id: String,
    z_number: String,
    sales_by_vat_rate: Vec<VatSales>,
    payments_by_type: Vec<PaymentTotal>,
    #[serde(default)]
    other_business_cases: Vec<BusinessCaseTotal>,
    source_document: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VatSales {
    vat_key: u16,
    gross: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct PaymentTotal {
    payment_type: PaymentType,
    #[serde(default)]
    name: Option<String>,
    amount: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct BusinessCaseTotal {
    kind: String,
    #[serde(default)]
    vat_key: Option<u16>,
    gross: Decimal,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
enum PaymentType {
    Bar,
    Unbar,
    Keine,
    #[serde(rename = "ECKarte")]
    EcKarte,
    Kreditkarte,
    ElZahlungsdienstleister,
    Guthabenkarte,
}

#[test]
fn the_dsfinvk_import_fills_z_bons_receipts_and_cash_closings() {
    let types = TypeRegistry::builtin();
    let pkg = Package::load(&example(), &types).unwrap();
    let mut v = vault::Vault::create(
        types.clone(),
        vault::Ports::in_memory(),
        Box::new(vault::keys::AeadKeyWrap::generate("o")),
        "O",
    )
    .unwrap();
    let shop = v.create_business_space("Muster Moden GmbH", &[]).unwrap();
    let postings = common::Postings::default();
    let mut intake = intake::Intake::new(v, intake::bundled::pipeline())
        .with_posting(Box::new(postings.clone()));
    intake.install(pkg.manifest.clone(), shop).unwrap();
    intake
        .set_folder(
            &pkg.manifest.id,
            "exports",
            pkg.fixtures().join("hotfolder/exports"),
        )
        .unwrap();
    let mut b = common::Bench {
        intake,
        postings,
        id: pkg.manifest.id.clone(),
        folder: tempfile::tempdir().unwrap(),
    };
    let r = common::run_with(
        &mut b,
        &common::worker(),
        &mut ext_runtime::http::NoNetwork,
        &pkg.script,
        Limits::default(),
        None,
    );
    assert_eq!(common::value(&r)["exports"], 2);

    let docs: Vec<_> = b.intake.vault().documents().collect();
    let z: Vec<_> = docs.iter().filter(|d| d.doc_type == "z_bon").collect();
    assert_eq!(z.len(), 3);
    let z413 = z
        .iter()
        .find(|d| d.provenance.source_ref.as_deref() == Some("KASSE-01/413"))
        .unwrap();
    assert_eq!(
        z413.fields["closing_number"],
        FieldValue::String("413".into())
    );
    assert_eq!(z413.fields["gross_total"].display(), "228.65 EUR");
    assert_eq!(z413.fields["card_total"].display(), "168.75 EUR");
    assert_eq!(
        z413.fields["dsfinvk_version"],
        FieldValue::Enum("2.3".into())
    );
    let z415 = z
        .iter()
        .find(|d| d.provenance.source_ref.as_deref() == Some("KASSE-01/415"))
        .unwrap();
    assert_eq!(
        z415.fields["dsfinvk_version"],
        FieldValue::Enum("3.0".into())
    );
    let original: serde_json::Value =
        serde_json::from_slice(&b.intake.vault().original(z413.guid).unwrap()).unwrap();
    assert_eq!(original["cashpointclosing"]["Z_NR"], "413");

    let receipts: Vec<_> = docs
        .iter()
        .filter(|d| d.doc_type == "kassenbeleg")
        .collect();
    assert_eq!(receipts.len(), 8, "the AVTraining receipt is skipped");
    let r1 = receipts
        .iter()
        .find(|d| d.provenance.source_ref.as_deref() == Some("KASSE-01/414/414-1"))
        .unwrap();
    assert_eq!(
        r1.fields["payment_type"],
        FieldValue::Enum("sonstige".into())
    );
    assert!(matches!(&r1.fields["tse_signature"], FieldValue::Text(s) if s.len() > 40));

    // Every closing's payload is accounting's CashClosing.
    let p = b.postings.0.lock().unwrap();
    let closings: Vec<CashClosing> = p
        .iter()
        .filter(|r| r.doc_type == "z_bon")
        .filter_map(|r| {
            let mut v = r.payload.clone()?;
            v["source_document"] = serde_json::Value::String(r.guid.to_string());
            Some(serde_json::from_value(v).unwrap())
        })
        .collect();
    assert_eq!(closings.len(), 3);
    let c413 = closings.iter().find(|c| c.z_number == "413").unwrap();
    let keys: Vec<u16> = c413.sales_by_vat_rate.iter().map(|s| s.vat_key).collect();
    assert_eq!(keys, [1, 2]);
    let sales: Decimal = c413.sales_by_vat_rate.iter().map(|s| s.gross).sum();
    let paid: Decimal = c413.payments_by_type.iter().map(|p| p.amount).sum();
    assert_eq!(sales, paid);
    assert_eq!(sales.to_string(), "228.65");
    let c415 = closings.iter().find(|c| c.z_number == "415").unwrap();
    assert_eq!(c415.other_business_cases[0].kind, "Privatentnahme");
    assert!(
        c415.payments_by_type
            .iter()
            .any(|p| p.payment_type == PaymentType::ElZahlungsdienstleister)
    );
}

fn cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_easy-bizz-ext"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn the_cli_scaffolds_tests_installs_and_prints_the_spec() {
    let spec = cli(&["spec"]);
    assert!(spec.status.success());
    assert_eq!(String::from_utf8(spec.stdout).unwrap(), HOST_API);

    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().to_str().unwrap();
    let new = cli(&[
        "new",
        "example.intake.mypos",
        "--dir",
        parent,
        "--produces",
        "z_bon,kassenbeleg",
        "--trigger",
        "schedule:60",
        "--origin",
        "https://api.mypos.example",
        "--credential",
        "api_token:api_key:API token",
    ]);
    assert!(
        new.status.success(),
        "{}",
        String::from_utf8_lossy(&new.stderr)
    );
    let pkg = dir.path().join("example.intake.mypos");
    for f in [
        "manifest.json",
        "main.rhai",
        "README.md",
        "fixtures/http/001-items.json",
    ] {
        assert!(pkg.join(f).is_file(), "{f}");
    }
    // The scaffold is valid but not done: its TODO fields fail the dry run.
    let test = cli(&["test", pkg.to_str().unwrap()]);
    assert_eq!(test.status.code(), Some(1));
    let report: Report = serde_json::from_slice(&test.stdout).unwrap();
    assert_eq!(status(&report, "manifest"), Status::Pass);
    assert_eq!(status(&report, "permissions"), Status::Pass);
    assert_eq!(status(&report, "dry_run"), Status::Fail);
    assert!(String::from_utf8_lossy(&test.stderr).contains("FAIL"));

    let into = dir.path().join("installed");
    let install = cli(&[
        "install",
        example().to_str().unwrap(),
        "--into",
        into.to_str().unwrap(),
    ]);
    assert!(
        install.status.success(),
        "{}",
        String::from_utf8_lossy(&install.stderr)
    );
    let target = into.join("example.intake.dsfinvk");
    assert!(target.join("manifest.json").is_file());
    assert!(target.join("main.rhai").is_file());
    assert!(!target.join("fixtures").exists(), "fixtures stay behind");
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(target.join("installed.json")).unwrap()).unwrap();
    assert_eq!(meta["conformance"]["idempotency"], "pass");
    assert_eq!(meta["files"]["main.rhai"].as_str().unwrap().len(), 64);
    let stderr = String::from_utf8_lossy(&install.stderr);
    assert!(stderr.contains("Folder"), "{stderr}");

    // A failing package is not installed.
    let refused = cli(&[
        "install",
        test_ext("bad-origin").to_str().unwrap(),
        "--into",
        into.to_str().unwrap(),
    ]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(!into.join("test.intake.bad-origin").exists());
}

#[test]
fn a_scaffolded_mailbox_extension_compiles_and_asks_for_its_server() {
    let dir = tempfile::tempdir().unwrap();
    let new = cli(&[
        "new",
        "example.intake.mymail",
        "--dir",
        dir.path().to_str().unwrap(),
        "--produces",
        "eingangsrechnung",
        "--credential",
        "login:username",
        "--credential",
        "secret:password",
        "--mailbox",
        "invoices:Invoice mailbox",
    ]);
    assert!(
        new.status.success(),
        "{}",
        String::from_utf8_lossy(&new.stderr)
    );
    let pkg = dir.path().join("example.intake.mymail");
    let script = std::fs::read_to_string(pkg.join("main.rhai")).unwrap();
    ext_runtime::engine::compile_check(&script).unwrap();
    assert!(script.contains("credential(\"login\")") && script.contains("credential(\"secret\")"));
    assert!(pkg.join("fixtures/imap/invoices.json").is_file());
    let readme = std::fs::read_to_string(pkg.join("README.md")).unwrap();
    assert!(readme.contains("IMAP over TLS"), "{readme}");
    // The TODO attachment is no invoice, yet the script runs to its end.
    let r = run_test(&pkg);
    assert_eq!(status(&r, "permissions"), Status::Pass, "{}", r.summary());
    assert_eq!(status(&r, "dry_run"), Status::Pass, "{}", r.summary());
}
