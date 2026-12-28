//! The workspace end to end on a temporary folder, with reopening.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use easy_bizz_app::{
    Direction, Error, Filter, FindingLevel, FixedKeyStore, Imported, InvoiceKind, KeyStore,
    MasterKey, Result, Status, Verdict, Workspace, ZugferdPort,
};

const UBL: &str = "kosit-testsuite/standard/01.01a-INVOICE_ubl.xml";
const CII: &str = "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml";

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pack-de/fixtures")
            .join(path),
    )
    .unwrap()
}

fn keys() -> FixedKeyStore {
    FixedKeyStore::new([7; 32])
}

/// A workspace whose company is the seller (by VAT id) or the buyer (by
/// name) of the fixtures.
fn create(dir: &Path, name: &str, vat_id: &str) -> Workspace {
    let mut ws = Workspace::create_with(dir, &keys(), Arc::new(Envelope)).unwrap();
    let mut s = ws.settings().clone();
    s.company.name = name.into();
    s.company.vat_id = vat_id.into();
    ws.set_settings(s).unwrap();
    ws
}

fn reopen(dir: &Path) -> Workspace {
    Workspace::open_with(dir, &keys(), Arc::new(Envelope)).unwrap()
}

/// Stands in for ZUGFeRD: `%PDF-1.7\n` followed by the XML, or by nothing.
struct Envelope;

impl ZugferdPort for Envelope {
    fn extract(&self, pdf: &[u8]) -> std::result::Result<Option<Vec<u8>>, String> {
        let rest = pdf.strip_prefix(b"%PDF-1.7\n").ok_or("damaged")?;
        Ok(Some(rest.to_vec()).filter(|r| !r.is_empty()))
    }

    fn create(
        &self,
        _: &einvoice::Invoice,
        _: Option<&[u8]>,
    ) -> std::result::Result<Vec<u8>, String> {
        Err("not in this test".into())
    }
}

fn pdf(xml: &[u8]) -> Vec<u8> {
    [b"%PDF-1.7\n", xml].concat()
}

/// A key store of one computer.
#[derive(Default, Clone)]
struct Computer(Arc<Mutex<BTreeMap<String, MasterKey>>>);

impl KeyStore for Computer {
    fn load(&self, id: &str) -> Result<Option<MasterKey>> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    fn save(&self, id: &str, key: &MasterKey) -> Result<()> {
        self.0.lock().unwrap().insert(id.into(), key.clone());
        Ok(())
    }
}

#[test]
fn an_issued_invoice_is_imported_booked_and_still_there_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    let bytes = fixture(UBL);
    let outcome = ws.import_bytes("rechnung.xml", bytes.clone()).unwrap();
    let Imported::EInvoice { id } = outcome else {
        panic!("{outcome:?}");
    };
    let before = ws.invoice(id).unwrap();
    assert_eq!(before.row.direction, Direction::Outgoing);
    assert_eq!(before.row.kind, InvoiceKind::Invoice);
    assert_eq!(before.row.number.as_deref(), Some("123456XX"));
    assert_eq!(before.row.partner.as_deref(), Some("[Buyer name]"));
    assert_eq!(before.row.format.as_deref(), Some("XRechnung 3.0"));
    assert_eq!(before.row.status, Status::Booked);
    assert!(before.reasons.is_empty());
    assert_eq!(before.check.verdict, Verdict::Ok);
    assert!(before.check.is_e_invoice());
    let content = before.content.as_ref().unwrap();
    assert!(!content.lines.is_empty() && !content.vat.is_empty());
    assert_eq!(before.file.name, "rechnung.xml");

    // Raw numbers and ISO dates.
    let json = serde_json::to_value(&before.row).unwrap();
    assert_eq!(json["gross"], serde_json::json!(336.9));
    assert_eq!(json["date"], "2016-04-04");
    assert_eq!(json["direction"], "outgoing");

    // The same file again, under another name.
    assert_eq!(
        ws.import_bytes("kopie.xml", bytes.clone()).unwrap(),
        Imported::AlreadyThere { id }
    );
    drop(ws);

    let mut ws = reopen(dir.path());
    assert_eq!(ws.settings().company.name, "Beispiel Laden");
    assert_eq!(ws.invoice(id).unwrap(), before);
    assert_eq!(ws.invoices(&Filter::default()), vec![before.row.clone()]);
    assert_eq!(ws.original(id).unwrap(), bytes);
    let out = dir.path().join("export.xml");
    ws.export_original(id, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    assert_eq!(ws.import_file(&out).unwrap(), Imported::AlreadyThere { id });
}

#[test]
fn a_received_invoice_waits_for_the_owner_when_the_supplier_is_new() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "[Buyer name]", "");
    let id = ws
        .import_bytes("a.xml", fixture(CII))
        .unwrap()
        .id()
        .unwrap();
    let d = ws.invoice(id).unwrap();
    assert_eq!(d.row.direction, Direction::Incoming);
    assert_eq!(d.row.status, Status::Review);
    assert_eq!(d.reasons.len(), 1, "{:?}", d.reasons);
    assert!(d.reasons[0].text.contains("neuer Lieferant"));
    drop(ws);
    assert_eq!(reopen(dir.path()).invoice(id).unwrap(), d);
}

#[test]
fn invoices_in_pdfs_and_in_other_encodings_are_e_invoices() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    let file = pdf(&fixture(CII));
    let outcome = ws.import_bytes("zugferd.pdf", file.clone()).unwrap();
    let Imported::EInvoice { id } = outcome else {
        panic!("{outcome:?}");
    };
    let d = ws.invoice(id).unwrap();
    // Booked from the embedded XML; the archived original is the whole PDF.
    assert_eq!(d.row.status, Status::Booked, "{:?}", d.reasons);
    assert_eq!(d.file.media_type, "application/pdf");
    assert_eq!(ws.original(id).unwrap(), file);

    for name in ["ubl-valid-iso-8859-1.xml", "ubl-valid-utf-16.xml"] {
        let outcome = ws
            .import_bytes(name, fixture(&format!("format-negative/{name}")))
            .unwrap();
        let Imported::EInvoice { id } = outcome else {
            panic!("{name}: {outcome:?}");
        };
        let d = ws.invoice(id).unwrap();
        assert!(d.check.is_e_invoice() && d.content.is_some(), "{name}");
        assert_eq!(d.row.status, Status::Booked, "{name}: {:?}", d.reasons);
    }
}

#[test]
fn readable_files_that_are_not_e_invoices_are_kept_for_review() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    let cii = String::from_utf8(fixture(CII)).unwrap();
    let spec = "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";
    let minimum = cii.replace(spec, "urn:factur-x.eu:1p0:minimum");
    assert_ne!(minimum, cii);
    for (name, bytes, part) in [
        ("plain.pdf", pdf(b""), "normale PDF"),
        ("damaged.pdf", b"%PDF-1.4".to_vec(), "beschädigt"),
        ("minimum.pdf", pdf(minimum.as_bytes()), "MINIMUM"),
        (
            "schema.xml",
            fixture("format-negative/cii-schema-invalid-element.xml"),
            "Formatfehler",
        ),
    ] {
        let outcome = ws.import_bytes(name, bytes).unwrap();
        let Imported::NotEInvoice { id, reason } = outcome else {
            panic!("{name}: {outcome:?}");
        };
        assert!(reason.contains(part), "{name}: {reason}");
        let d = ws.invoice(id).unwrap();
        assert_eq!(d.row.status, Status::Review, "{name}");
        assert!(!d.row.e_invoice, "{name}");
        assert_eq!(d.check.verdict, Verdict::NotEInvoice, "{name}");
        assert!(d.check.summary.starts_with("Das ist keine E-Rechnung."));
        assert!(!d.check.format_errors.is_empty(), "{name}");
        assert!(d.check.rule_findings.is_empty(), "{name}");
    }
    assert_eq!(ws.invoices(&Filter::default()).len(), 4);
}

#[test]
fn unreadable_files_are_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    for file in [
        "empty.xml",
        "not-well-formed.xml",
        "not-xml.xml",
        "ubl-invalid-utf-8-bytes.xml",
        "wrong-root-ubl-order.xml",
    ] {
        let outcome = ws
            .import_bytes(file, fixture(&format!("format-negative/{file}")))
            .unwrap();
        assert!(
            matches!(outcome, Imported::Unreadable { .. }),
            "{file}: {outcome:?}"
        );
    }
    assert!(ws.invoices(&Filter::default()).is_empty());
}

#[test]
fn a_broken_rule_does_not_make_it_less_of_an_e_invoice() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    let cii = String::from_utf8(fixture(CII)).unwrap();
    let start = cii.find("<ram:BuyerReference>").unwrap();
    let end = cii.find("</ram:BuyerReference>").unwrap() + "</ram:BuyerReference>".len();
    let broken = format!("{}{}", &cii[..start], &cii[end..]);
    let outcome = ws.import_bytes("a.xml", broken.into_bytes()).unwrap();
    let Imported::EInvoice { id } = outcome else {
        panic!("{outcome:?}");
    };
    let d = ws.invoice(id).unwrap();
    assert_eq!(d.check.verdict, Verdict::RuleErrors);
    assert!(d.check.format_errors.is_empty());
    let f = d.check.rule_errors().next().unwrap();
    assert_eq!(f.rule_id.as_deref(), Some("BR-DE-15"));
    assert_eq!(f.level, FindingLevel::Error);
    assert!(f.text.contains("Käuferreferenz"));
    assert!(f.original.contains("BT-10"));
    assert_eq!(d.row.status, Status::Review);
}

#[test]
fn filters() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    ws.import_bytes("a.xml", fixture(UBL)).unwrap();
    ws.import_bytes("scan.pdf", pdf(b"")).unwrap();
    let count = |f: Filter| ws.invoices(&f).len();
    assert_eq!(count(Filter::default()), 2);
    let text = |t: &str| Filter {
        text: Some(t.into()),
        ..Filter::default()
    };
    assert_eq!(count(text("buyer NAME")), 1);
    assert_eq!(count(text("123456x")), 1);
    assert_eq!(count(text("scan")), 1);
    assert_eq!(count(text("nichts")), 0);
    assert_eq!(
        count(Filter {
            status: Some(Status::Review),
            ..Filter::default()
        }),
        1
    );
    assert_eq!(
        count(Filter {
            direction: Some(Direction::Outgoing),
            from: "2016-04-04".parse().ok(),
            to: "2016-04-04".parse().ok(),
            ..Filter::default()
        }),
        1
    );
}

#[test]
fn the_recovery_key_opens_the_data_on_another_computer() {
    let dir = tempfile::tempdir().unwrap();
    let (old, new) = (Computer::default(), Computer::default());
    let recovery = {
        let ws = Workspace::create(dir.path(), &old).unwrap();
        assert!(matches!(
            Workspace::open(dir.path(), &old),
            Err(Error::InUse)
        ));
        ws.recovery_key()
    };
    let port = || Arc::new(Envelope);
    assert!(matches!(
        Workspace::open(dir.path(), &new),
        Err(Error::KeyMissing)
    ));
    let other = MasterKey::generate().unwrap().recovery();
    assert!(matches!(
        Workspace::open_with_recovery_key(dir.path(), &new, &other, port()),
        Err(Error::WrongKey)
    ));
    assert!(matches!(
        Workspace::open_with_recovery_key(dir.path(), &new, "falsch", port()),
        Err(Error::RecoveryKey)
    ));
    Workspace::open_with_recovery_key(dir.path(), &new, &recovery, port()).unwrap();
    // The key is kept on this computer now.
    Workspace::open(dir.path(), &new).unwrap();
}

#[test]
fn folders_are_never_overwritten_and_wrong_settings_are_named() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!Workspace::exists(dir.path()));
    assert!(matches!(
        Workspace::open(dir.path(), &keys()),
        Err(Error::NotFound(_))
    ));
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    assert!(Workspace::exists(dir.path()));
    assert!(matches!(
        Workspace::create(dir.path(), &keys()),
        Err(Error::Exists(_))
    ));

    let mut s = ws.settings().clone();
    s.company.vat_id = "DE12".into();
    s.company.iban = "DE00 1234".into();
    s.datev.client = Some(0);
    let Err(Error::Invalid(p)) = ws.set_settings(s.clone()) else {
        panic!("accepted");
    };
    let fields: Vec<&str> = p.iter().map(|p| p.field.as_str()).collect();
    assert_eq!(
        fields,
        [
            "company.name",
            "company.vat_id",
            "company.iban",
            "datev.client"
        ]
    );
    s.company.name = " Laden ".into();
    s.company.vat_id = "de 123 456 789".into();
    s.company.iban = "de89 3704 0044 0532 0130 00".into();
    s.datev.client = Some(1);
    ws.set_settings(s).unwrap();
    let c = &ws.settings().company;
    assert_eq!(
        (c.name.as_str(), c.vat_id.as_str(), c.iban.as_str()),
        ("Laden", "DE123456789", "DE89370400440532013000")
    );
}

/// A crash after the vault stored an invoice but before the books were saved.
#[test]
fn opening_books_what_a_crash_left_unbooked() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    let before = std::fs::read(dir.path().join("state.bin")).unwrap();
    let id = ws
        .import_bytes("a.xml", fixture(UBL))
        .unwrap()
        .id()
        .unwrap();
    drop(ws);
    std::fs::write(dir.path().join("state.bin"), before).unwrap();
    let ws = reopen(dir.path());
    assert_eq!(ws.invoice(id).unwrap().row.status, Status::Booked);
}

#[test]
fn nothing_readable_lies_in_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path(), "Beispiel Laden", "DE123456789");
    ws.import_bytes("a.xml", fixture(UBL)).unwrap();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out)
            } else {
                out.push(p)
            }
        }
    }
    let mut files = Vec::new();
    walk(dir.path(), &mut files);
    assert!(files.len() >= 4);
    for f in files {
        let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
        for secret in ["Beispiel", "123456XX", "Buyer", "DE123456789"] {
            assert!(!text.contains(secret), "{secret} in {}", f.display());
        }
    }
}

#[test]
fn the_workspace_can_move_to_a_worker_thread() {
    fn send<T: Send>() {}
    send::<Workspace>();
}
