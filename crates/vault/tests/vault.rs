//! The vault end to end: documents, keys, sharing, retention, the log.

use chrono::{NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use vault::keys::{AeadKeyWrap, KeyHolder, Period};
use vault::retention::ProposalReason;
use vault::{
    Added, Error, FieldValue, Fields, Guid, HolderRole, LinkKind, LinkTarget, Money, NewDocument,
    PersonRole, Ports, SpaceId, TypeRegistry, Vault,
};

const OWNER_KEY: [u8; 32] = [7; 32];
const STB_KEY: [u8; 32] = [9; 32];

fn owner_ekey() -> Box<AeadKeyWrap> {
    Box::new(AeadKeyWrap::from_bytes("owner", OWNER_KEY))
}

fn stb_ekey() -> AeadKeyWrap {
    AeadKeyWrap::from_bytes("stb", STB_KEY)
}

fn date(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

fn eur(a: &str) -> FieldValue {
    FieldValue::Money(Money {
        amount: a.parse::<Decimal>().unwrap(),
        currency: "EUR".into(),
    })
}

fn invoice_fields(number: &str, day: &str) -> Fields {
    [
        ("invoice_number".into(), FieldValue::String(number.into())),
        ("invoice_date".into(), FieldValue::Date(date(day))),
        (
            "seller_name".into(),
            FieldValue::String("Muster Lieferant GmbH".into()),
        ),
        ("gross_total".into(), eur("119.00")),
    ]
    .into()
}

fn invoice(space: SpaceId, number: &str, day: &str) -> NewDocument {
    NewDocument {
        space,
        doc_type: "eingangsrechnung".into(),
        original: format!("<Invoice><ID>{number}</ID></Invoice>").into_bytes(),
        media_type: "application/xml".into(),
        fields: invoice_fields(number, day),
        source: "test".into(),
        source_ref: Some(number.into()),
        original_name: Some(format!("{number}.xml")),
        inbox: None,
        received_at: Some(Utc.with_ymd_and_hms(2025, 3, 2, 9, 0, 0).unwrap()),
    }
}

fn new_vault() -> (Vault, SpaceId) {
    let mut v = Vault::create(
        TypeRegistry::builtin(),
        Ports::in_memory(),
        owner_ekey(),
        "Inhaberin",
    )
    .unwrap();
    let shop = v
        .create_business_space("Beispiel Laden", &["DE123456789"])
        .unwrap();
    (v, shop)
}

#[test]
fn guid_is_a_lowercase_hyphenated_uuid_v4() {
    let g = Guid::new();
    let s = g.to_string();
    assert_eq!(s.len(), 36);
    assert_eq!(s, s.to_lowercase());
    assert_eq!(s.matches('-').count(), 4);
    assert_eq!(g.uuid().get_version_num(), 4);
    assert_eq!(g.beleglink(), format!("BEDI \"{s}\""));
    assert_eq!(s.parse::<Guid>().unwrap(), g);
}

#[test]
fn a_document_keeps_its_original_unchanged() {
    let (mut v, shop) = new_vault();
    let new = invoice(shop, "R-2025-001", "2025-03-01");
    let bytes = new.original.clone();
    let guid = v.add_document(new).unwrap().guid();

    let d = v.document(guid).unwrap();
    assert_eq!(d.sha256, vault::Sha256::of(&bytes));
    assert_eq!(d.size, bytes.len() as u64);
    assert_eq!(d.date, date("2025-03-01"));
    assert_eq!(d.provenance.source_ref.as_deref(), Some("R-2025-001"));
    assert_eq!(v.original(guid).unwrap(), bytes);
}

#[test]
fn a_second_put_of_the_same_source_ref_is_a_no_op() {
    let (mut v, shop) = new_vault();
    let first = v.add_document(invoice(shop, "R-1", "2025-03-01")).unwrap();
    let again = v.add_document(invoice(shop, "R-1", "2025-03-01")).unwrap();
    assert!(matches!(first, Added::New(_)));
    assert_eq!(again, Added::Existing(first.guid()));
    assert_eq!(v.documents().count(), 1);

    // Another source with the same ref is another item.
    let mut other = invoice(shop, "R-1", "2025-03-01");
    other.source = "other".into();
    assert!(matches!(v.add_document(other).unwrap(), Added::New(_)));
}

#[test]
fn the_vault_reopens_from_its_log_and_seals_content() {
    let dir = tempfile::tempdir().unwrap();
    let guid;
    {
        let mut v = Vault::create(
            TypeRegistry::builtin(),
            Ports::fs(dir.path()).unwrap(),
            owner_ekey(),
            "Inhaberin",
        )
        .unwrap();
        let shop = v
            .create_business_space("Beispiel Laden", &["DE123456789"])
            .unwrap();
        guid = v
            .add_document(invoice(shop, "R-SECRET-42", "2025-03-01"))
            .unwrap()
            .guid();
        v.set_secret(shop, "pos/api_token", b"tok-very-secret")
            .unwrap();
    }
    // Neither the log nor the blobs show content in plaintext.
    let log = std::fs::read_to_string(dir.path().join("events.jsonl")).unwrap();
    assert!(!log.contains("R-SECRET-42"));
    assert!(!log.contains("Beispiel Laden"));
    assert!(!log.contains("tok-very-secret"));
    for entry in walk(&dir.path().join("blobs")) {
        let blob = std::fs::read(entry).unwrap();
        assert!(!String::from_utf8_lossy(&blob).contains("R-SECRET-42"));
    }

    let v = Vault::open(
        TypeRegistry::builtin(),
        Ports::fs(dir.path()).unwrap(),
        owner_ekey(),
    )
    .unwrap();
    v.verify_log().unwrap();
    let d = v.document(guid).unwrap();
    assert_eq!(
        d.fields["invoice_number"],
        FieldValue::String("R-SECRET-42".into())
    );
    assert!(
        String::from_utf8(v.original(guid).unwrap())
            .unwrap()
            .contains("R-SECRET-42")
    );
    let shop = v.spaces().next().unwrap().id;
    assert_eq!(v.space(shop).unwrap().name, "Beispiel Laden");
    assert_eq!(
        v.secret(shop, "pos/api_token").unwrap().unwrap(),
        b"tok-very-secret"
    );
    assert_eq!(v.search("R-SECRET-42"), vec![guid]);

    // A stranger's ekey is not a holder.
    let stranger = Box::new(AeadKeyWrap::from_bytes("owner", [1; 32]));
    assert!(
        Vault::open(
            TypeRegistry::builtin(),
            Ports::fs(dir.path()).unwrap(),
            stranger
        )
        .is_err()
    );
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn a_tampered_log_does_not_open() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut v = Vault::create(
            TypeRegistry::builtin(),
            Ports::fs(dir.path()).unwrap(),
            owner_ekey(),
            "Inhaberin",
        )
        .unwrap();
        let shop = v.create_business_space("Laden", &[]).unwrap();
        v.add_document(invoice(shop, "R-1", "2025-03-01")).unwrap();
    }
    let path = dir.path().join("events.jsonl");
    let log = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = log.lines().collect();
    // Drop a record in the middle.
    lines.remove(1);
    std::fs::write(&path, lines.join("\n")).unwrap();
    let err = Vault::open(
        TypeRegistry::builtin(),
        Ports::fs(dir.path()).unwrap(),
        owner_ekey(),
    )
    .err()
    .unwrap();
    assert!(matches!(err, Error::Log { .. }), "{err}");
}

#[test]
fn steuerberater_sees_shared_spaces_and_periods_only() {
    let dir = tempfile::tempdir().unwrap();
    let (r2024, r2025, payslip, shop);
    {
        let mut v = Vault::create(
            TypeRegistry::builtin(),
            Ports::fs(dir.path()).unwrap(),
            owner_ekey(),
            "Inhaberin",
        )
        .unwrap();
        shop = v.create_business_space("Laden", &["DE123456789"]).unwrap();
        let other = v.create_business_space("Zweitfirma", &[]).unwrap();
        let anna = v
            .add_person(shop, "Anna Beispiel", &[PersonRole::Employee])
            .unwrap();
        let anna_space = v.create_person_space(anna).unwrap();

        r2024 = v
            .add_document(invoice(shop, "R-2024", "2024-06-01"))
            .unwrap()
            .guid();
        r2025 = v
            .add_document(invoice(shop, "R-2025", "2025-06-01"))
            .unwrap()
            .guid();
        v.add_document(invoice(other, "R-OTHER", "2025-06-01"))
            .unwrap();
        payslip = v
            .add_document(NewDocument {
                space: anna_space,
                doc_type: "lohnabrechnung".into(),
                original: b"payslip".to_vec(),
                media_type: "application/pdf".into(),
                fields: [
                    ("period".into(), FieldValue::String("2025-05".into())),
                    ("pay_date".into(), FieldValue::Date(date("2025-05-30"))),
                    ("gross_pay".into(), eur("3000.00")),
                    ("net_pay".into(), eur("2000.00")),
                ]
                .into(),
                source: "manual".into(),
                source_ref: None,
                original_name: None,
                inbox: None,
                received_at: None,
            })
            .unwrap()
            .guid();

        v.add_holder(KeyHolder {
            id: "stb".into(),
            role: HolderRole::Steuerberater,
            name: "Kanzlei Beispiel".into(),
        })
        .unwrap();
        v.share(
            shop,
            &stb_ekey(),
            Some(Period {
                from: date("2025-01-01"),
                to: date("2025-12-31"),
            }),
        )
        .unwrap();
        // The owner holds every space.
        assert_eq!(v.spaces().count(), 3);
        assert_eq!(v.documents().count(), 4);
    }

    let mut stb = Vault::open(
        TypeRegistry::builtin(),
        Ports::fs(dir.path()).unwrap(),
        Box::new(stb_ekey()),
    )
    .unwrap();
    assert_eq!(stb.me().role, HolderRole::Steuerberater);
    assert_eq!(stb.spaces().map(|s| s.id).collect::<Vec<_>>(), vec![shop]);
    let seen: Vec<Guid> = stb.documents().map(|d| d.guid).collect();
    assert_eq!(seen, vec![r2025]);
    assert!(stb.document(r2024).is_none(), "outside the shared period");
    assert!(stb.document(payslip).is_none(), "person space not shared");
    assert!(stb.original(r2025).is_ok());
    assert!(stb.search("R-2024").is_empty());
    // A Steuerberater does not write.
    assert!(
        stb.add_document(invoice(shop, "R-X", "2025-07-01"))
            .is_err()
    );

    // Revoked: gone on the next open.
    let mut owner = Vault::open(
        TypeRegistry::builtin(),
        Ports::fs(dir.path()).unwrap(),
        owner_ekey(),
    )
    .unwrap();
    owner.revoke(shop, "stb").unwrap();
    stb = Vault::open(
        TypeRegistry::builtin(),
        Ports::fs(dir.path()).unwrap(),
        Box::new(stb_ekey()),
    )
    .unwrap();
    assert_eq!(stb.documents().count(), 0);
}

#[test]
fn retention_blocks_deletion_until_the_period_ends() {
    let (mut v, shop) = new_vault();
    let guid = v
        .add_document(invoice(shop, "R-1", "2025-03-01"))
        .unwrap()
        .guid();
    // 8 years from the end of 2025.
    assert_eq!(v.keep_until(guid).unwrap(), date("2033-12-31"));
    assert!(v.deletion_proposals(date("2033-12-31")).is_empty());
    let err = v.delete(guid, date("2033-12-31")).unwrap_err();
    assert!(matches!(err, Error::RetentionNotExpired { until, .. } if until == date("2033-12-31")));
    assert!(v.original(guid).is_ok());

    let proposals = v.deletion_proposals(date("2034-01-01"));
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].reason, ProposalReason::Expired);
    // Proposing deletes nothing.
    assert!(v.document(guid).is_some());

    v.delete(guid, date("2034-01-01")).unwrap();
    assert!(v.document(guid).is_none());
    assert!(matches!(v.original(guid), Err(Error::NotFound(_))));
    // A deleted item stays deleted on re-import.
    assert_eq!(
        v.add_document(invoice(shop, "R-1", "2025-03-01")).unwrap(),
        Added::Existing(guid)
    );
    v.verify_log().unwrap();
}

#[test]
fn contracts_count_from_their_end_and_hr_documents_are_erased() {
    let (mut v, shop) = new_vault();
    let contract = v
        .add_document(NewDocument {
            space: shop,
            doc_type: "vertrag".into(),
            original: b"Mietvertrag".to_vec(),
            media_type: "application/pdf".into(),
            fields: [
                (
                    "counterparty".into(),
                    FieldValue::String("Vermieter".into()),
                ),
                ("start_date".into(), FieldValue::Date(date("2020-01-01"))),
                ("end_date".into(), FieldValue::Date(date("2026-06-30"))),
            ]
            .into(),
            source: "manual".into(),
            source_ref: None,
            original_name: None,
            inbox: None,
            received_at: None,
        })
        .unwrap()
        .guid();
    assert_eq!(v.keep_until(contract).unwrap(), date("2032-12-31"));

    let anna = v.add_person(shop, "Anna", &[PersonRole::Employee]).unwrap();
    let anna_space = v.create_person_space(anna).unwrap();
    let au = NewDocument {
        space: anna_space,
        doc_type: "au".into(),
        original: b"AU".to_vec(),
        media_type: "application/pdf".into(),
        fields: [
            ("from_date".into(), FieldValue::Date(date("2025-02-03"))),
            ("to_date".into(), FieldValue::Date(date("2025-02-07"))),
        ]
        .into(),
        source: "manual".into(),
        source_ref: None,
        original_name: None,
        inbox: None,
        received_at: None,
    };
    // An HR document does not belong in the business space.
    let mut wrong = au.clone();
    wrong.space = shop;
    assert!(v.add_document(wrong).is_err());

    let au = v.add_document(au).unwrap().guid();
    let p = v.deletion_proposals(date("2026-01-01"));
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].guid, au);
    assert_eq!(p[0].reason, ProposalReason::GdprErasure);
}

#[test]
fn inbox_move_and_file() {
    let (mut v, shop) = new_vault();
    let anna = v.add_person(shop, "Anna", &[PersonRole::Employee]).unwrap();
    let anna_space = v.create_person_space(anna).unwrap();
    let mut new = NewDocument {
        space: shop,
        doc_type: "arbeitsvertrag".into(),
        original: b"Arbeitsvertrag Anna".to_vec(),
        media_type: "text/plain".into(),
        fields: [("start_date".into(), FieldValue::Date(date("2024-04-01")))].into(),
        source: "manual".into(),
        source_ref: None,
        original_name: None,
        inbox: Some("owner unsure".into()),
        received_at: None,
    };
    let guid = v.add_document(new.clone()).unwrap().guid();
    assert_eq!(v.inbox().count(), 1);
    // Filing in the wrong space is refused.
    assert!(v.file(guid).is_err());
    let before = v.document(guid).unwrap().clone();
    v.move_to(guid, anna_space).unwrap();
    v.file(guid).unwrap();
    let after = v.document(guid).unwrap();
    assert_eq!(after.guid, before.guid);
    assert_eq!(after.sha256, before.sha256);
    assert_eq!(after.space, anna_space);
    assert_ne!(after.blob, before.blob);
    assert!(after.inbox.is_none());
    assert_eq!(v.original(guid).unwrap(), new.original);
    // The stub OCR read the text.
    assert_eq!(v.search("arbeitsvertrag anna"), vec![guid]);

    new.inbox = None;
    new.space = anna_space;
    new.fields
        .insert("end_date".into(), FieldValue::Date(date("2025-03-31")));
    let second = v.add_document(new).unwrap().guid();
    v.set_fields(
        second,
        [("position".into(), FieldValue::String("Verkauf".into()))].into(),
    )
    .unwrap();
    assert_eq!(
        v.document(second).unwrap().fields["position"],
        FieldValue::String("Verkauf".into())
    );
    assert!(
        v.set_fields(second, [("position".into(), FieldValue::Integer(1))].into())
            .is_err()
    );
}

#[test]
fn links_to_documents_and_bookings() {
    let (mut v, shop) = new_vault();
    let xml = v
        .add_document(invoice(shop, "R-1", "2025-03-01"))
        .unwrap()
        .guid();
    let pdf = v
        .add_document(invoice(shop, "R-1-pdf", "2025-03-01"))
        .unwrap()
        .guid();
    v.link(pdf, LinkTarget::Document(xml), LinkKind::Rendition)
        .unwrap();
    v.link(
        xml,
        LinkTarget::Booking("buchung-17".into()),
        LinkKind::BookedAs,
    )
    .unwrap();
    assert!(
        v.link(xml, LinkTarget::Document(Guid::new()), LinkKind::Related)
            .is_err()
    );
    assert_eq!(v.links().count(), 2);
    assert_eq!(
        v.links_from(xml).next().unwrap().to,
        LinkTarget::Booking("buchung-17".into())
    );
}

#[test]
fn the_log_is_append_only_and_hash_chained() {
    let (mut v, shop) = new_vault();
    v.add_document(invoice(shop, "R-1", "2025-03-01")).unwrap();
    let log = v.log().unwrap();
    assert!(log.len() >= 4);
    for (i, r) in log.iter().enumerate() {
        assert_eq!(r.seq, i as u64 + 1);
        assert_eq!(r.hash, r.compute_hash());
    }
    for w in log.windows(2) {
        assert_eq!(w[1].prev, w[0].hash);
    }
    let mut tampered = log.clone();
    tampered[2].actor = "someone".into();
    assert!(vault::events::verify(&tampered).is_err());
}

#[test]
fn an_inbox_document_may_be_incomplete_until_it_is_filed() {
    let (mut v, shop) = new_vault();
    let mut new = invoice(shop, "R-1", "2025-03-01");
    new.fields.remove("gross_total");
    // Filed directly: refused.
    assert!(v.add_document(new.clone()).is_err());
    new.inbox = Some("could not read the invoice".into());
    let guid = v.add_document(new).unwrap().guid();
    assert!(v.file(guid).is_err(), "gross_total is required");
    v.set_fields(guid, [("gross_total".into(), eur("119.00"))].into())
        .unwrap();
    v.file(guid).unwrap();
    assert!(v.document(guid).unwrap().inbox.is_none());
}

#[test]
fn an_interrupted_append_is_cut_off_and_a_space_can_be_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let ekey = || Box::new(AeadKeyWrap::from_bytes("owner", [7; 32]));
    let space = {
        let ports = Ports::fs(dir.path()).unwrap();
        let mut v = Vault::create(TypeRegistry::builtin(), ports, ekey(), "Owner").unwrap();
        let space = v.create_business_space("", &[]).unwrap();
        v.set_space_profile(space, "Laden", &["DE123456789"])
            .unwrap();
        space
    };
    // Half a record, as a power loss leaves it.
    let log = dir.path().join("events.jsonl");
    let whole = std::fs::read(&log).unwrap();
    let mut torn = whole.clone();
    torn.extend_from_slice(br#"{"seq":5,"at":"20"#);
    std::fs::write(&log, &torn).unwrap();

    let ports = Ports::fs(dir.path()).unwrap();
    let mut v = Vault::open(TypeRegistry::builtin(), ports, ekey()).unwrap();
    assert_eq!(std::fs::read(&log).unwrap(), whole);
    let s = v.space(space).unwrap();
    assert_eq!((s.name.as_str(), s.vat_ids.len()), ("Laden", 1));
    v.set_space_profile(space, "Laden 2", &[]).unwrap();
    v.verify_log().unwrap();
}
