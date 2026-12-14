//! Intake end to end: the bundled e-invoice extensions on official
//! fixtures, idempotency, cursors, credentials, the posting hand-off.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use intake::bundled::{self, HOTFOLDER, UPLOAD};
use intake::cursor::{CursorStore, FsCursors};
use intake::{
    Error, Intake, IntakeHost, MailboxGrant, Manifest, PostingHandoff, PostingRequest, Put,
    PutOutcome,
};
use vault::hotfolder::FsHotfolder;
use vault::keys::AeadKeyWrap;
use vault::{BookingKind, FieldValue, Money, Ports, SpaceId, TypeRegistry, Vault};

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pack-de/fixtures")
            .join(path),
    )
    .unwrap()
}

const UBL: &str = "kosit-testsuite/standard/01.01a-INVOICE_ubl.xml";
const CII: &str = "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml";

#[derive(Clone, Default)]
struct Recorded(Arc<Mutex<Vec<PostingRequest>>>);

impl PostingHandoff for Recorded {
    fn propose(&mut self, r: &PostingRequest) -> intake::Result<intake::Handoff> {
        self.0.lock().unwrap().push(r.clone());
        Ok(intake::Handoff::default())
    }
}

/// A vault with one business space, the bundled extensions installed.
fn setup(name: &str, vat_ids: &[&str]) -> (Intake, SpaceId, Recorded) {
    let mut v = Vault::create(
        TypeRegistry::builtin(),
        Ports::in_memory(),
        Box::new(AeadKeyWrap::generate("owner")),
        "Inhaberin",
    )
    .unwrap();
    let shop = v.create_business_space(name, vat_ids).unwrap();
    let rec = Recorded::default();
    let mut i = Intake::new(v, bundled::pipeline()).with_posting(Box::new(rec.clone()));
    bundled::install(&mut i, shop).unwrap();
    (i, shop, rec)
}

#[test]
fn an_uploaded_invoice_from_us_is_an_ausgangsrechnung() {
    // The fixture's seller has VAT id "DE 123456789".
    let (mut i, shop, rec) = setup("Beispiel Laden", &["DE123456789"]);
    let bytes = fixture(UBL);
    let out = bundled::upload(&mut i, bytes.clone(), "01.01a-INVOICE_ubl.xml").unwrap();
    let PutOutcome::Filed { guid, proposed } = out else {
        panic!("{out:?}");
    };
    assert!(proposed);
    let d = i.vault().document(guid).unwrap();
    assert_eq!(d.doc_type, "ausgangsrechnung");
    assert_eq!(d.space, shop);
    assert!(d.inbox.is_none());
    assert_eq!(d.provenance.source, UPLOAD);
    assert_eq!(
        d.fields["invoice_number"],
        FieldValue::String("123456XX".into())
    );
    assert_eq!(
        d.fields["gross_total"],
        FieldValue::Money(Money {
            amount: "336.9".parse().unwrap(),
            currency: "EUR".into()
        })
    );
    // The XML is the original, unchanged.
    assert_eq!(i.vault().original(guid).unwrap(), bytes);

    let r = rec.0.lock().unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].guid, guid);
    assert_eq!(r[0].booking, BookingKind::OutgoingInvoice);
    assert_eq!(r[0].beleglink, format!("BEDI \"{guid}\""));
}

#[test]
fn an_invoice_to_us_is_an_eingangsrechnung_and_a_second_upload_is_a_no_op() {
    // Matched by the buyer's name: the fixture's buyer has no VAT id.
    let (mut i, shop, _) = setup("[Buyer name]", &["DE999999999"]);
    let first = bundled::upload(&mut i, fixture(CII), "a.xml").unwrap();
    let guid = first.guid().unwrap();
    assert!(matches!(first, PutOutcome::Filed { .. }), "{first:?}");
    let d = i.vault().document(guid).unwrap();
    assert_eq!(d.doc_type, "eingangsrechnung");
    assert_eq!(d.space, shop);

    let again = bundled::upload(&mut i, fixture(CII), "renamed.xml").unwrap();
    assert_eq!(again, PutOutcome::Existing { guid });
    assert_eq!(i.vault().documents().count(), 1);
}

#[test]
fn an_unknown_owner_goes_to_the_inbox() {
    let (mut i, shop, rec) = setup("Fremdfirma", &["DE111111111"]);
    let out = bundled::upload(&mut i, fixture(UBL), "x.xml").unwrap();
    let PutOutcome::Inbox { guid, reason } = out else {
        panic!("{out:?}");
    };
    assert!(reason.contains("not recognised"), "{reason}");
    let d = i.vault().document(guid).unwrap();
    assert_eq!(d.space, shop);
    assert_eq!(d.inbox.as_deref(), Some(reason.as_str()));
    assert!(
        rec.0.lock().unwrap().is_empty(),
        "nothing is proposed from the inbox"
    );

    // A person files it; then it is handed off.
    i.vault_mut().file(guid).unwrap();
    i.propose(guid).unwrap();
    assert_eq!(rec.0.lock().unwrap().len(), 1);
}

#[test]
fn a_file_that_is_not_an_e_invoice_is_rejected_and_rule_errors_go_to_the_inbox() {
    let (mut i, _, _) = setup("[Buyer name]", &[]);
    let out = bundled::upload(
        &mut i,
        fixture("format-negative/not-well-formed.xml"),
        "bad.xml",
    )
    .unwrap();
    assert!(
        matches!(&out, PutOutcome::Rejected { reason } if reason.starts_with("not an e-invoice")),
        "{out:?}"
    );
    assert_eq!(i.vault().documents().count(), 0);

    let out = bundled::upload(
        &mut i,
        fixture("format-negative/cii-rules-missing-typecode.xml"),
        "rules.xml",
    );
    // Schema-valid but breaking rules: a rule finding does not make it less
    // of an invoice. Stored in the inbox, even though the codec cannot read
    // it into the model; a person completes it.
    match out {
        Ok(PutOutcome::Inbox { reason, .. }) => {
            assert!(reason.contains("business-rule errors"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_hot_folder_resumes_after_its_cursor() {
    let (mut i, _, _) = setup("[Buyer name]", &["DE123456789"]);
    let dir = tempfile::tempdir().unwrap();
    let folder = FsHotfolder::new(dir.path());
    let set_mtime = |name: &str, secs: u64| {
        let f = std::fs::File::options()
            .write(true)
            .open(dir.path().join(name))
            .unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    std::fs::write(dir.path().join("1.xml"), fixture(UBL)).unwrap();
    set_mtime("1.xml", 1_000);
    std::fs::write(
        dir.path().join("2.xml"),
        fixture("kosit-testsuite/standard/01.02a-INVOICE_ubl.xml"),
    )
    .unwrap();
    set_mtime("2.xml", 2_000);
    std::fs::write(dir.path().join("3.xml.part"), b"half").unwrap();

    let r = bundled::run_hotfolder(&mut i, &folder).unwrap();
    assert_eq!(r.filed + r.inbox, 2, "{r:?}");
    assert!(r.cursor.as_deref().unwrap().ends_with("|2.xml"));

    // Nothing new: nothing put.
    let r = bundled::run_hotfolder(&mut i, &folder).unwrap();
    assert_eq!((r.filed, r.inbox, r.existing, r.rejected), (0, 0, 0, 0));

    // A newer file, and the first one dropped again under a new name.
    std::fs::write(dir.path().join("4.xml"), fixture(CII)).unwrap();
    set_mtime("4.xml", 3_000);
    std::fs::write(dir.path().join("1-copy.xml"), fixture(UBL)).unwrap();
    set_mtime("1-copy.xml", 4_000);
    let r = bundled::run_hotfolder(&mut i, &folder).unwrap();
    assert_eq!(r.filed + r.inbox, 1, "{r:?}");
    assert_eq!(r.existing, 1);
    assert_eq!(i.vault().documents().count(), 3);
    assert!(
        i.vault()
            .documents()
            .all(|d| d.provenance.source == HOTFOLDER)
    );
}

#[test]
fn fs_cursors_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state/cursors.json");
    let mut c = FsCursors::new(&path);
    assert_eq!(c.get("a").unwrap(), None);
    c.set("a", "42").unwrap();
    c.set("b", "x").unwrap();
    let c = FsCursors::new(&path);
    assert_eq!(c.get("a").unwrap().as_deref(), Some("42"));
    assert_eq!(c.get("b").unwrap().as_deref(), Some("x"));
}

fn pos_manifest(types: &TypeRegistry) -> Manifest {
    let json = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/manifests/valid/pos-api.json"),
    )
    .unwrap();
    Manifest::parse(&json, types).unwrap()
}

#[test]
fn the_host_api_of_a_script_extension() {
    let (mut i, shop, rec) = setup("Beispiel Laden", &[]);
    let m = pos_manifest(i.vault().types());
    let id = m.id.clone();
    i.install(m, shop).unwrap();

    // Credentials: only declared slots, sealed in the vault.
    i.set_credential(&id, "api_token", b"tok-123").unwrap();
    assert!(matches!(
        i.set_credential(&id, "password", b"x"),
        Err(Error::NotAllowed { .. })
    ));
    let log = format!("{:?}", i.vault().log().unwrap());
    assert!(!log.contains("tok-123"));

    let receipt = |n: u32| Put {
        original: format!("{{\"receipt\":{n}}}").into_bytes(),
        doc_type: Some("kassenbeleg".into()),
        fields: [
            ("receipt_number".into(), FieldValue::String(n.to_string())),
            (
                "receipt_date".into(),
                FieldValue::Date("2025-03-01".parse().unwrap()),
            ),
            (
                "gross_total".into(),
                FieldValue::Money(Money {
                    amount: "4.50".parse().unwrap(),
                    currency: "EUR".into(),
                }),
            ),
            ("payment_type".into(), FieldValue::Enum("bar".into())),
        ]
        .into(),
        source_ref: format!("receipt-{n}"),
        media_type: "application/json".into(),
        filename: None,
        posting: None,
    };

    {
        let mut run = i.run(&id).unwrap();
        assert_eq!(run.credential("api_token").unwrap().unwrap(), b"tok-123");
        assert!(run.credential("password").is_err());
        assert!(run.may_fetch("https://api.pos.example/v1/receipts?from=1"));
        assert!(run.may_fetch("https://auth.pos.example:8443"));
        assert!(!run.may_fetch("https://api.pos.example.evil.test/"));
        assert!(!run.may_fetch("https://auth.pos.example/"));
        assert!(!run.may_fetch("http://api.pos.example/"));
        assert_eq!(run.cursor().unwrap(), None);

        for n in 1..=3 {
            assert!(matches!(
                run.put(receipt(n)).unwrap(),
                PutOutcome::Filed { proposed: true, .. }
            ));
            run.set_cursor(&n.to_string()).unwrap();
        }
        // A type it does not declare.
        let mut wrong = receipt(9);
        wrong.doc_type = Some("eingangsrechnung".into());
        assert!(matches!(run.put(wrong), Err(Error::NotAllowed { .. })));
        let report = run.finish();
        assert_eq!(report.filed, 3);
        assert_eq!(report.cursor.as_deref(), Some("3"));
    }

    // A re-sync starts at the cursor; an overlapping item is a no-op.
    let mut run = i.run(&id).unwrap();
    assert_eq!(run.cursor().unwrap().as_deref(), Some("3"));
    let first = i_guid(&mut run, receipt(3));
    assert!(matches!(first, PutOutcome::Existing { .. }));
    assert!(matches!(
        run.put(receipt(4)).unwrap(),
        PutOutcome::Filed { .. }
    ));
    drop(run);
    assert_eq!(i.vault().documents().count(), 4);
    assert!(
        rec.0
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.booking == BookingKind::CashReceipt)
    );

    // Another extension's ref space is separate; an unknown one is refused.
    assert!(matches!(
        i.run("example.unknown"),
        Err(Error::UnknownExtension(_))
    ));
}

fn i_guid(run: &mut intake::Run<'_>, put: Put) -> PutOutcome {
    run.put(put).unwrap()
}

#[test]
fn folder_slots_and_posting_payloads() {
    let (mut i, shop, rec) = setup("Beispiel Laden", &[]);
    let json = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/manifests/valid/pos-files.json"),
    )
    .unwrap();
    let m = Manifest::parse(&json, i.vault().types()).unwrap();
    let id = m.id.clone();
    i.install(m, shop).unwrap();

    // Folders: only declared slots; unbound until a person picks one.
    assert!(i.run(&id).unwrap().folder("exports").unwrap().is_none());
    assert!(matches!(
        i.set_folder(&id, "elsewhere", "/tmp"),
        Err(Error::NotAllowed { .. })
    ));
    i.set_folder(&id, "exports", "/srv/pos/exports").unwrap();
    let mut run = i.run(&id).unwrap();
    assert_eq!(
        run.folder("exports").unwrap(),
        Some(PathBuf::from("/srv/pos/exports"))
    );
    assert!(matches!(
        run.folder("elsewhere"),
        Err(Error::NotAllowed { .. })
    ));

    // The payload travels with the posting request.
    let payload = serde_json::json!({ "register_id": "KASSE-01", "z_number": 7 });
    let out = run
        .put(Put {
            original: b"{}".to_vec(),
            doc_type: Some("z_bon".into()),
            fields: [
                ("closing_number".into(), FieldValue::String("7".into())),
                (
                    "closing_date".into(),
                    FieldValue::Date("2026-11-02".parse().unwrap()),
                ),
                ("register_id".into(), FieldValue::String("KASSE-01".into())),
                (
                    "gross_total".into(),
                    FieldValue::Money(Money {
                        amount: "10.00".parse().unwrap(),
                        currency: "EUR".into(),
                    }),
                ),
            ]
            .into(),
            source_ref: "KASSE-01/7".into(),
            media_type: "application/json".into(),
            filename: None,
            posting: Some(payload.clone()),
        })
        .unwrap();
    assert!(matches!(out, PutOutcome::Filed { proposed: true, .. }));
    drop(run);
    let r = rec.0.lock().unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].booking, BookingKind::CashClosing);
    assert_eq!(r[0].payload, Some(payload));
}

fn with_manifest(i: &mut Intake, shop: SpaceId, name: &str) -> String {
    let json = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/manifests/valid")
            .join(name),
    )
    .unwrap();
    let m = Manifest::parse(&json, i.vault().types()).unwrap();
    let id = m.id.clone();
    i.install(m, shop).unwrap();
    id
}

#[test]
fn a_mailbox_is_what_a_person_granted_and_nothing_else() {
    let (mut i, shop, _) = setup("Beispiel Laden", &[]);
    let id = with_manifest(&mut i, shop, "mailbox.json");
    assert_eq!(i.run(&id).unwrap().mailbox("invoices").unwrap(), None);
    let first = MailboxGrant::new("imap.example.org", "INBOX").unwrap();
    assert!(matches!(
        i.set_mailbox(&id, "elsewhere", first.clone()),
        Err(Error::NotAllowed { .. })
    ));
    i.set_mailbox(&id, "invoices", first).unwrap();
    // A second grant replaces the first: never two servers.
    let second = MailboxGrant::new("mail.other.example", "Rechnungen").unwrap();
    i.set_mailbox(&id, "invoices", second.clone()).unwrap();
    let run = i.run(&id).unwrap();
    assert_eq!(run.mailbox("invoices").unwrap(), Some(second));
    assert!(matches!(
        run.mailbox("elsewhere"),
        Err(Error::NotAllowed { .. })
    ));
    // A grant read back from a settings file is checked again.
    let tampered = MailboxGrant {
        origin: "imap://imap.example.org".into(),
        folder: "INBOX".into(),
    };
    assert!(i.set_mailbox(&id, "invoices", tampered).is_err());
    i.clear_mailbox(&id, "invoices");
    assert_eq!(i.run(&id).unwrap().mailbox("invoices").unwrap(), None);
}

#[test]
fn a_declared_mail_server_narrows_the_grant() {
    let (mut i, shop, _) = setup("Beispiel Laden", &[]);
    let id = with_manifest(&mut i, shop, "mailbox-one-provider.json");
    // Declared is not granted: without a person's decision there is no access.
    assert_eq!(i.run(&id).unwrap().mailbox("invoices").unwrap(), None);
    let other = MailboxGrant::new("imap.other.example", "INBOX").unwrap();
    assert!(i.set_mailbox(&id, "invoices", other).is_err());
    let grant = MailboxGrant::new("imap.provider.example", "INBOX").unwrap();
    i.set_mailbox(&id, "invoices", grant.clone()).unwrap();
    assert_eq!(
        i.run(&id).unwrap().mailbox("invoices").unwrap(),
        Some(grant)
    );
}

fn mailed(original: Vec<u8>, media_type: &str, filename: &str) -> Put {
    Put {
        source_ref: format!("mail/{}", vault::Sha256::of(&original)),
        original,
        doc_type: Some("eingangsrechnung".into()),
        fields: vault::Fields::new(),
        media_type: media_type.into(),
        filename: Some(filename.into()),
        posting: None,
    }
}

#[test]
fn a_pdf_nobody_has_read_waits_in_the_inbox() {
    let (mut i, shop, rec) = setup("Beispiel Laden", &[]);
    let id = with_manifest(&mut i, shop, "mailbox.json");
    let pdf = mailed(b"%PDF-1.7\n".to_vec(), "application/pdf", "rechnung.pdf");
    let out = i.put(&id, pdf.clone()).unwrap();
    assert!(
        matches!(&out, PutOutcome::Inbox { reason, .. } if reason.contains("PDF")),
        "{out:?}"
    );
    assert!(rec.0.lock().unwrap().is_empty());
    assert!(matches!(
        i.put(&id, pdf).unwrap(),
        PutOutcome::Existing { .. }
    ));
}

#[test]
fn the_same_invoice_from_a_second_source_is_not_booked_twice() {
    let (mut i, shop, rec) = setup("[Buyer name]", &[]);
    let id = with_manifest(&mut i, shop, "mailbox.json");
    let first = bundled::upload(&mut i, fixture(CII), "a.xml").unwrap();
    assert!(matches!(first, PutOutcome::Filed { .. }), "{first:?}");
    let out = i
        .put(&id, mailed(fixture(CII), "application/xml", "a.xml"))
        .unwrap();
    assert!(
        matches!(&out, PutOutcome::Inbox { reason, .. } if reason.contains("already")),
        "{out:?}"
    );
    assert_eq!(rec.0.lock().unwrap().len(), 1);
}
