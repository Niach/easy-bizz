//! Intake → accounting → DATEV, end to end: a synthetic DSFinV-K
//! 3.0 month (alphanumeric Z_NR) through the reference extension in its
//! worker process, two e-invoices through the bundled upload, accounting's
//! posting hand-off into the ledger, and the DATEV EXTF batches and
//! Beleg-ZIP through the DATEV validator.
//!
//! Everything is invented: the fictional "Muster Moden GmbH", register
//! `KASSE-01`, and the KoSIT test-suite invoices with the shop's name put
//! in as buyer (incoming) or seller (outgoing). No real shop data.

mod common;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use accounting::chart::Chart;
use accounting::handoff::{Accounting, Books};
use accounting::rules::{PostingRules, SupplierAccount, SupplierRule};
use accounting::{Direction, Party, PartyRole, Period, PersonalAccounts};
use chrono::{Datelike, NaiveDate, Weekday};
use datev::{
    DocumentFile, PackageSettings, Settings, buchungsstapel, check_beleglinks, master, package,
    validate_extf, validate_package,
};
use ext_runtime::Limits;
use ext_runtime::host::HostSide;
use ext_runtime::package::Package;
use ext_runtime::rpc::Job;
use intake::{Intake, PutOutcome};
use serde_json::json;
use vault::keys::AeadKeyWrap;
use vault::{LinkKind, LinkTarget, Ports, TypeRegistry, Vault};

const SHOP: &str = "Muster Moden GmbH";
const REGISTER: &str = "KASSE-01";
const INCOMING: &str = "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml";
const OUTGOING: &str = "kosit-testsuite/standard/01.05a-INVOICE_ubl.xml";
/// The day the month's export leaves out; it comes late, after the lock.
const LATE_DAY: u32 = 17;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A KoSIT test invoice with the shop as `role` ("[Buyer name]" or
/// "[Seller name]"), so the recogniser files it in the shop's space.
fn invoice(rel: &str, role: &str) -> Vec<u8> {
    let path = root().join("crates/pack-de/fixtures").join(rel);
    let xml = std::fs::read_to_string(&path).unwrap();
    assert!(xml.contains(role), "{rel} names {role}");
    xml.replace(role, SHOP).into_bytes()
}

// ---------------------------------------------------------------------
// A synthetic DSFinV-K 3.0 export: the tables the import reads, in the
// column names of the BZSt specification, `;`-separated, decimal comma.

struct Receipt {
    id: String,
    /// (UST_SCHLUESSEL, gross cents).
    lines: Vec<(u16, i64)>,
    /// (ZAHLART_TYP, ZAHLART_NAME).
    payment: (&'static str, &'static str),
}

struct Closing {
    z: String,
    day: NaiveDate,
    receipts: Vec<Receipt>,
    /// (GV_TYP, gross cents, signed).
    others: Vec<(&'static str, i64)>,
}

fn z_number(day: NaiveDate) -> String {
    // Alphanumeric, as DSFinV-K 3.0 allows.
    format!("K1-{:04}", 500 + day.ordinal0() - 273)
}

fn closing(day: NaiveDate) -> Closing {
    let d = i64::from(day.day());
    let z = z_number(day);
    let receipt = |n: i64, lines, payment| Receipt {
        id: format!("{z}-{n}"),
        lines,
        payment,
    };
    Closing {
        receipts: vec![
            receipt(1, vec![(1, 6_990 + d * 100)], ("Bar", "Bargeld")),
            receipt(
                2,
                vec![(1, 12_900 + d * 10), (2, 1_480 + d)],
                ("ECKarte", "girocard"),
            ),
            receipt(3, vec![(1, 2_495)], ("Kreditkarte", "Visa/Mastercard")),
        ],
        others: if day.weekday() == Weekday::Fri {
            vec![("Privatentnahme", -5_000)]
        } else {
            Vec::new()
        },
        z,
        day,
    }
}

fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}{},{:02}", cents.abs() / 100, cents.abs() % 100)
}

fn csv(header: &str, rows: &[String]) -> Vec<u8> {
    let mut out = String::from(header);
    out.push_str("\r\n");
    for r in rows {
        out.push_str(r);
        out.push_str("\r\n");
    }
    out.into_bytes()
}

fn export(closings: &[Closing]) -> Vec<u8> {
    let key = |c: &Closing| format!("\"{REGISTER}\";\"{}T21:00:00+02:00\";\"{}\"", c.day, c.z);
    let (mut cpc, mut cases, mut payments) = (Vec::new(), Vec::new(), Vec::new());
    let (mut bons, mut bon_payments, mut tse) = (Vec::new(), Vec::new(), Vec::new());
    let mut tanr = 7_000;
    for c in closings {
        let k = key(c);
        let mut sales: BTreeMap<u16, i64> = BTreeMap::new();
        let mut paid: BTreeMap<(&str, &str), i64> = BTreeMap::new();
        for r in &c.receipts {
            let gross: i64 = r.lines.iter().map(|l| l.1).sum();
            for (vat, cents) in &r.lines {
                *sales.entry(*vat).or_default() += cents;
            }
            *paid.entry(r.payment).or_default() += gross;
            tanr += 1;
            bons.push(format!(
                "{k};\"{}\";{tanr};\"Beleg\";\"T1\";0;\"{}T12:00:00\";\"{}T12:01:00\";{}",
                r.id,
                c.day,
                c.day,
                money(gross)
            ));
            bon_payments.push(format!(
                "{k};\"{}\";\"{}\";\"{}\";\"EUR\";{};{}",
                r.id,
                r.payment.0,
                r.payment.1,
                money(gross),
                money(gross)
            ));
            tse.push(format!(
                "{k};\"{}\";1;{tanr};\"c3ludGhldGljLXNpZ25hdHVyZS0{tanr}\"",
                r.id
            ));
        }
        for (kind, cents) in &c.others {
            *paid.entry(("Bar", "Bargeld")).or_default() += cents;
            cases.push(format!(
                "{k};\"{kind}\";\"{kind}\";0;5;{};{};0,00",
                money(*cents),
                money(*cents)
            ));
        }
        for (vat, cents) in &sales {
            cases.push(format!("{k};\"Umsatz\";\"\";0;{vat};{};;", money(*cents)));
        }
        for ((t, name), cents) in &paid {
            payments.push(format!("{k};\"{t}\";\"{name}\";{}", money(*cents)));
        }
        let total: i64 = paid.values().sum();
        cpc.push(format!(
            "{k};\"{}\";\"3.0.0\";\"{SHOP}\";\"DE999999999\";\"\";{};{}",
            c.day,
            money(total),
            money(paid.get(&("Bar", "Bargeld")).copied().unwrap_or(0))
        ));
    }
    const KEY: &str = "Z_KASSE_ID;Z_ERSTELLUNG;Z_NR";
    let mut zip = datev::zip::ZipWriter::new(
        NaiveDate::from_ymd_opt(2026, 11, 1)
            .unwrap()
            .and_hms_opt(6, 0, 0)
            .unwrap(),
    );
    for (name, header, rows) in [
        (
            "cashpointclosing.csv",
            "Z_BUCHUNGSTAG;TAXONOMIE_VERSION;NAME;USTID;W_IDNR;Z_SE_ZAHLUNGEN;Z_SE_BARZAHLUNGEN",
            &cpc,
        ),
        (
            "businesscases.csv",
            "GV_TYP;GV_NAME;AGENTUR_ID;UST_SCHLUESSEL;Z_UMS_BRUTTO;Z_UMS_NETTO;Z_UST",
            &cases,
        ),
        (
            "payment.csv",
            "ZAHLART_TYP;ZAHLART_NAME;Z_ZAHLART_BETRAG",
            &payments,
        ),
        (
            "transactions.csv",
            "BON_ID;BON_NR;BON_TYP;TERMINAL_ID;BON_STORNO;BON_START;BON_ENDE;UMS_BRUTTO",
            &bons,
        ),
        (
            "datapayment.csv",
            "BON_ID;ZAHLART_TYP;ZAHLART_NAME;ZAHLWAEH_CODE;ZAHLWAEH_BETRAG;BASISWAEH_BETRAG",
            &bon_payments,
        ),
        (
            "transactions_tse.csv",
            "BON_ID;TSE_ID;TSE_TANR;TSE_TA_SIG",
            &tse,
        ),
    ] {
        zip.add(name, &csv(&format!("{KEY};{header}"), rows));
    }
    zip.finish()
}

/// Writes `bytes` into the hot folder with modification time `minutes`
/// after a fixed instant (the extension's cursor orders by it).
fn drop_file(dir: &Path, name: &str, bytes: &[u8], minutes: u64) {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_793_000_000 + minutes * 60);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

// ---------------------------------------------------------------------

struct Shop {
    intake: Intake,
    accounting: Accounting,
    dsfinvk: Package,
    exports: tempfile::TempDir,
}

fn shop() -> Shop {
    let types = TypeRegistry::builtin();
    let mut v = Vault::create(
        types.clone(),
        Ports::in_memory(),
        Box::new(AeadKeyWrap::generate("owner")),
        "Owner",
    )
    .unwrap();
    let space = v.create_business_space(SHOP, &["DE999999999"]).unwrap();

    let chart = Chart::skr03();
    let supplier = einvoice::read(&invoice(INCOMING, "[Buyer name]"))
        .unwrap()
        .invoice
        .seller;
    let rules = PostingRules {
        suppliers: vec![SupplierRule {
            supplier: Party::from_seller(&supplier).key(),
            account: SupplierAccount::Goods,
        }],
        ..PostingRules::default()
    };
    let accounting = Accounting::new(Books::new(
        chart,
        rules,
        PersonalAccounts::new(chart.sachkontenlaenge),
    ));

    let mut intake =
        Intake::new(v, intake::bundled::pipeline()).with_posting(Box::new(accounting.clone()));
    intake::bundled::install(&mut intake, space).unwrap();
    let dsfinvk =
        Package::load(&root().join("examples/extensions/dsfinvk-import"), &types).unwrap();
    intake.install(dsfinvk.manifest.clone(), space).unwrap();
    let exports = tempfile::tempdir().unwrap();
    intake
        .set_folder(&dsfinvk.manifest.id, "exports", exports.path())
        .unwrap();
    Shop {
        intake,
        accounting,
        dsfinvk,
        exports,
    }
}

impl Shop {
    /// One scheduled run of the DSFinV-K extension in its worker process.
    fn run_dsfinvk(&mut self) -> serde_json::Value {
        let types = TypeRegistry::builtin();
        let id = self.dsfinvk.manifest.id.clone();
        let mut run = self.intake.run(&id).unwrap();
        let mut net = ext_runtime::http::NoNetwork;
        let mut host = HostSide::new(&mut run, &types, &mut net, Limits::default());
        let job = Job {
            script: self.dsfinvk.script.clone(),
            entry: self.dsfinvk.entry.clone(),
            context: json!({ "extension": id, "trigger": "schedule", "now": "2026-11-01T06:00:00Z" }),
            limits: Limits::default(),
        };
        let out = common::worker().run(&job, &mut host);
        let errors: Vec<_> = host
            .trace
            .logs
            .iter()
            .filter(|l| l.level == "error")
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        match out {
            Ok(done) => done.value,
            Err(f) => panic!("run failed: {f:?}\nlogs: {:?}", host.trace.logs),
        }
    }

    fn upload(&mut self, xml: Vec<u8>, name: &str) -> PutOutcome {
        intake::bundled::upload(&mut self.intake, xml, name).unwrap()
    }

    fn counts(&self) -> (usize, usize, usize) {
        let v = self.intake.vault();
        (
            v.documents().count(),
            self.accounting.books().ledger.postings().count(),
            v.links().count(),
        )
    }
}

#[test]
fn a_dsfinvk_month_and_two_e_invoices_reach_datev_once() {
    let mut s = shop();
    let october = Period::new(2026, 10);
    let days: Vec<NaiveDate> = october
        .days()
        .filter(|d| d.weekday() != Weekday::Sun)
        .collect();
    let month: Vec<Closing> = days
        .iter()
        .filter(|d| d.day() != LATE_DAY)
        .map(|d| closing(*d))
        .collect();

    // The e-invoices: filed and booked on Kreditor and Debitor.
    let incoming = s.upload(
        invoice(INCOMING, "[Buyer name]"),
        "01.01a-INVOICE_uncefact.xml",
    );
    let outgoing = s.upload(invoice(OUTGOING, "[Seller name]"), "01.05a-INVOICE_ubl.xml");
    for o in [&incoming, &outgoing] {
        assert!(
            matches!(o, PutOutcome::Filed { proposed: true, .. }),
            "{o:?}"
        );
    }

    // The month's export.
    drop_file(
        s.exports.path(),
        "dsfinvk_KASSE-01_2026-10.zip",
        &export(&month),
        0,
    );
    assert_eq!(s.run_dsfinvk()["exports"], 1);

    let vault = s.intake.vault();
    assert_eq!(vault.inbox().count(), 0, "everything filed");
    let z_bons: Vec<_> = vault
        .documents()
        .filter(|d| d.doc_type == "z_bon")
        .collect();
    let receipts: Vec<_> = vault
        .documents()
        .filter(|d| d.doc_type == "kassenbeleg")
        .collect();
    assert_eq!(z_bons.len(), month.len());
    assert_eq!(receipts.len(), 3 * month.len());
    let first = z_bons
        .iter()
        .find(|d| d.provenance.source_ref.as_deref() == Some("KASSE-01/K1-0500"))
        .unwrap();
    assert_eq!(
        first.fields["closing_number"],
        vault::FieldValue::String("K1-0500".into()),
        "the alphanumeric Z_NR is kept"
    );
    assert_eq!(
        first.fields["dsfinvk_version"],
        vault::FieldValue::Enum("3.0".into())
    );

    {
        let books = s.accounting.books();
        assert!(books.reviews.is_empty(), "{:?}", books.reviews);
        // Every closing books its day; no receipt books anything itself.
        for z in &z_bons {
            assert!(!books.postings_of(z.guid).is_empty());
        }
        for r in &receipts {
            assert!(
                books
                    .ledger
                    .postings()
                    .all(|p| p.source_document != r.guid.uuid()),
                "a Kassenbeleg is never booked on its own"
            );
            let closing = books.receipts[&r.guid];
            let links: Vec<_> = vault.links_from(r.guid).collect();
            assert!(
                links
                    .iter()
                    .any(|l| l.kind == LinkKind::PartOf && l.to == LinkTarget::Document(closing))
            );
            let booked: Vec<_> = links
                .iter()
                .filter(|l| l.kind == LinkKind::BookedAs)
                .collect();
            assert_eq!(booked.len(), books.postings_of(closing).len());
        }
        let closings: usize = z_bons.iter().map(|z| books.postings_of(z.guid).len()).sum();
        assert_eq!(books.ledger.postings().count(), closings + 2);
    }

    // A second import creates nothing: the next run (cursor), the same
    // export delivered again under another name, the invoices again.
    let before = s.counts();
    assert_eq!(s.run_dsfinvk()["exports"], 0);
    drop_file(
        s.exports.path(),
        "dsfinvk_KASSE-01_2026-10_resent.zip",
        &export(&month),
        60,
    );
    assert_eq!(s.run_dsfinvk()["exports"], 1);
    for (xml, name) in [
        (
            invoice(INCOMING, "[Buyer name]"),
            "01.01a-INVOICE_uncefact.xml",
        ),
        (invoice(OUTGOING, "[Seller name]"), "01.05a-INVOICE_ubl.xml"),
    ] {
        assert!(matches!(s.upload(xml, name), PutOutcome::Existing { .. }));
    }
    assert_eq!(s.counts(), before, "no duplicates, no new postings");

    // October is locked; its forgotten closing comes late and goes to the
    // owner's inbox instead of the ledger.
    s.accounting.books().ledger.lock(
        october,
        NaiveDate::from_ymd_opt(2026, 11, 5)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap(),
    );
    let late = NaiveDate::from_ymd_opt(2026, 10, LATE_DAY).unwrap();
    drop_file(
        s.exports.path(),
        "dsfinvk_KASSE-01_2026-10-17.zip",
        &export(&[closing(late)]),
        120,
    );
    assert_eq!(s.run_dsfinvk()["exports"], 1);
    let late_ref = format!("KASSE-01/{}", z_number(late));
    let late_guid = s
        .intake
        .vault()
        .find_by_source(&s.dsfinvk.manifest.id, &late_ref)
        .unwrap();
    let inbox: Vec<_> = s.intake.vault().inbox().collect();
    assert_eq!(
        inbox.len(),
        1,
        "only the closing; its receipts book nothing"
    );
    assert_eq!(inbox[0].guid, late_guid);
    assert!(
        inbox[0].inbox.as_deref().unwrap().contains("locked"),
        "{:?}",
        inbox[0].inbox
    );
    assert_eq!(s.counts().1, before.1, "the locked period took no posting");
    assert!(s.accounting.books().reviews.contains_key(&late_guid.uuid()));
    // Its receipts are filed and wait for the closing to be booked.
    let vault = s.intake.vault();
    let late_receipts: Vec<_> = vault
        .documents()
        .filter(|d| {
            d.doc_type == "kassenbeleg"
                && d.provenance
                    .source_ref
                    .as_deref()
                    .is_some_and(|r| r.starts_with(&format!("{late_ref}/")))
        })
        .collect();
    assert_eq!(late_receipts.len(), 3);
    for r in late_receipts {
        assert!(r.inbox.is_none());
        assert_eq!(vault.links_from(r.guid).count(), 0);
    }

    // DATEV: a batch per period, the Beleg-ZIP of every booked document,
    // the Debitoren/Kreditoren; the validator finds nothing.
    let created = NaiveDate::from_ymd_opt(2026, 12, 7)
        .unwrap()
        .and_hms_opt(9, 30, 0)
        .unwrap();
    let settings = Settings::new(1001, 1, created);
    let books = s.accounting.books();
    let vault = s.intake.vault();
    let booked: std::collections::BTreeSet<_> =
        books.ledger.postings().map(|p| p.source_document).collect();
    let documents: Vec<DocumentFile> = vault
        .documents()
        .filter(|d| booked.contains(&d.guid.uuid()))
        .map(|d| {
            let name = d.provenance.original_name.clone().unwrap();
            DocumentFile {
                guid: d.guid.uuid(),
                // DATEV takes no .json; the Z-Bon's rows go as text.
                filename: name.replace(".json", ".txt"),
                bytes: vault.original(d.guid).unwrap(),
                direction: match d.doc_type.as_str() {
                    "eingangsrechnung" => Some(Direction::Incoming),
                    "ausgangsrechnung" => Some(Direction::Outgoing),
                    _ => None,
                },
            }
        })
        .collect();
    assert_eq!(documents.len(), booked.len());
    let pkg = package::write(
        &documents,
        &PackageSettings::new(created, "Buchhaltung", "2026-10"),
    )
    .unwrap();
    let pkg_report = validate_package(&pkg.zip);
    assert!(pkg_report.findings.is_empty(), "{pkg_report}");

    let mut rows = 0;
    for batch in books.ledger.batches() {
        let file = buchungsstapel::write(batch, &settings).unwrap();
        assert!(file.warnings.is_empty(), "{:?}", file.warnings);
        let report = validate_extf(&file.bytes);
        assert!(report.findings.is_empty(), "{}: {report}", file.file_name);
        assert_eq!(report.beleglinks.len(), batch.postings().len());
        assert_eq!(check_beleglinks(&report, &pkg_report), vec![]);
        rows += report.rows;
    }
    assert_eq!(rows, books.ledger.postings().count());
    assert!(books.ledger.is_locked(october));

    let mut addresses = BTreeMap::new();
    for (role, xml) in [
        (PartyRole::Kreditor, invoice(INCOMING, "[Buyer name]")),
        (PartyRole::Debitor, invoice(OUTGOING, "[Seller name]")),
    ] {
        let inv = einvoice::read(&xml).unwrap().invoice;
        let party = match role {
            PartyRole::Kreditor => Party::from_seller(&inv.seller),
            PartyRole::Debitor => Party::from_buyer(&inv.buyer),
        };
        let account = books.parties.lookup(role, &party).unwrap().number;
        addresses.insert(account, party);
    }
    let file =
        master::debitoren_kreditoren(books.parties.accounts(), &addresses, &settings).unwrap();
    let report = validate_extf(&file.bytes);
    assert!(report.findings.is_empty(), "{report}");
    assert_eq!(report.rows, 2);
}
