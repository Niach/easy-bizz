//! The bank account: statements come in, payments are matched with invoices.

use std::path::Path;

use easy_bizz_app::{
    Certainty, Details, Filter, FixedKeyStore, InvoiceId, Part, PaymentRow, PaymentState,
    StatementImport, Workspace,
};
use rust_decimal::Decimal;

const SHOP: &str = "DE02120300000000202051";
const PAPER: &str = "DE62210500001234567890";

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn open(dir: &Path) -> Workspace {
    let keys = FixedKeyStore::new([7; 32]);
    if Workspace::exists(dir) {
        return Workspace::open(dir, &keys).unwrap();
    }
    let mut ws = Workspace::create(dir, &keys).unwrap();
    let mut s = ws.settings().clone();
    s.company.name = "Laden am Markt".into();
    ws.set_settings(s).unwrap();
    ws
}

/// A plain PDF with these data, confirmed by the owner.
fn invoice(ws: &mut Workspace, number: &str, net: &str, vat: &str, credit: bool) -> InvoiceId {
    // Any file will do, but no two the same.
    let pdf = format!("%PDF-1.7\n%{number}\n");
    let done = ws.import_bytes(&format!("{number}.pdf"), pdf.into_bytes());
    let id = done.unwrap().id().unwrap();
    let details = Details {
        credit_note: credit,
        number: number.into(),
        date: "2026-12-01".parse().unwrap(),
        partner: "Nordpapier GmbH".into(),
        iban: PAPER.into(),
        net: dec(net),
        vat: dec(vat),
        due_date: None,
        due: None,
        vat_id: String::new(),
        reference: String::new(),
    };
    ws.confirm_details(id, details).unwrap();
    id
}

/// `[(day, amount, name, reference)]`, to or from the supplier's account.
fn statement(iban: &str, entries: &[(u32, &str, &str, &str)]) -> Vec<u8> {
    let entry = |(day, amount, name, reference): &(u32, &str, &str, &str)| {
        let (side, role) = match amount.starts_with('-') {
            true => ("DBIT", "Cdtr"),
            false => ("CRDT", "Dbtr"),
        };
        let amount = amount.trim_start_matches('-');
        let account = match *name {
            "Nordpapier GmbH" => {
                format!("<{role}Acct><Id><IBAN>{PAPER}</IBAN></Id></{role}Acct>")
            }
            _ => String::new(),
        };
        format!(
            "<Ntry><Amt Ccy=\"EUR\">{amount}</Amt><CdtDbtInd>{side}</CdtDbtInd><Sts>BOOK</Sts>\
             <BookgDt><Dt>2026-12-{day:02}</Dt></BookgDt><NtryDtls><TxDtls><RltdPties>\
             <{role}><Nm>{name}</Nm></{role}>{account}</RltdPties>\
             <RmtInf><Ustrd>{reference}</Ustrd></RmtInf></TxDtls></NtryDtls></Ntry>"
        )
    };
    let entries: String = entries.iter().map(entry).collect();
    format!(
        "<Document><BkToCstmrStmt><Stmt><Acct><Id><IBAN>{iban}</IBAN></Id>\
         <Ownr><Nm>Laden am Markt</Nm></Ownr></Acct><Bal><Tp><CdOrPrtry><Cd>CLBD</Cd></CdOrPrtry>\
         </Tp><Amt Ccy=\"EUR\">4218.39</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2026-12-29</Dt></Dt>\
         </Bal>{entries}</Stmt></BkToCstmrStmt></Document>"
    )
    .into_bytes()
}

fn import(ws: &mut Workspace, entries: &[(u32, &str, &str, &str)]) -> StatementImport {
    let file = ("auszug.xml".to_string(), statement(SHOP, entries));
    ws.import_statements(&[file], &[SHOP.into()]).unwrap()
}

fn payment(ws: &Workspace, reference: &str) -> PaymentRow {
    let mut rows = ws.payments().into_iter();
    let found = rows.find(|r| r.transaction.reference == reference);
    found.unwrap()
}

fn part(id: InvoiceId, amount: &str, discount: &str) -> Part<InvoiceId> {
    Part {
        id,
        amount: dec(amount),
        discount: dec(discount),
    }
}

#[test]
fn a_confirmed_payment_makes_an_invoice_paid() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let id = invoice(&mut ws, "R-2841", "180.00", "34.20", false);
    let entries = [
        (18, "-214.20", "Nordpapier GmbH", "R-2841 / 10842"),
        (19, "-950.00", "Hofhaus KG", "Miete"),
    ];
    let done = import(&mut ws, &entries);
    assert_eq!((done.new, done.known), (2, 0));
    let done = import(&mut ws, &entries);
    assert_eq!((done.new, done.known), (0, 2));
    assert_eq!(ws.bank_accounts()[0].balance.unwrap().1, dec("4218.39"));

    // Only a suggestion so far.
    let paid = payment(&ws, "R-2841 / 10842");
    let PaymentState::Open(Some(m)) = &paid.state else {
        panic!("{paid:?}")
    };
    assert_eq!(m.certainty, Certainty::Certain);
    assert!(ws.invoice(id).unwrap().row.open);
    assert_eq!(payment(&ws, "Miete").state, PaymentState::Open(None));

    let shown = [(paid.id, m.parts.clone())];
    // Another amount than on show: something has changed.
    let other = [(paid.id, vec![part(id, "-200", "0")])];
    assert!(ws.settle_as_suggested(&other).is_err());
    ws.settle_as_suggested(&shown).unwrap();
    let row = ws.invoice(id).unwrap().row;
    assert_eq!(row.paid, "2026-12-18".parse().ok());
    assert_eq!((row.open, row.rest), (false, Some(dec("0"))));
    let open_only = Filter {
        open: true,
        ..Filter::default()
    };
    assert!(ws.invoices(&open_only).is_empty());
    assert_eq!(ws.paid_by(id)[0].amount, dec("214.20"));
    // The bank says so: a note cannot say otherwise.
    assert!(ws.set_paid(id, None).is_err());
    // Not a second time, and nothing is lost with the window.
    drop(ws);
    let mut ws = open(dir.path());
    assert!(ws.to_settle().is_empty());
    assert!(ws.settle_as_suggested(&shown).is_err());
    // What it was put to can be chosen again.
    assert_eq!(ws.to_settle_with(paid.id).unwrap().len(), 1);
    assert!(ws.to_settle().is_empty());
    assert_eq!(ws.payments().len(), 2);

    ws.unsettle(paid.id).unwrap();
    assert!(ws.invoice(id).unwrap().row.open);
    // What the owner tells the app is sealed like everything else.
    let sealed = std::fs::read(dir.path().join("bank.bin")).unwrap();
    assert!(!sealed.windows(5).any(|w| w == b"Miete"));
}

#[test]
fn part_payments_discounts_and_credit_notes_add_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let one = invoice(&mut ws, "R-2841", "180.00", "34.20", false);
    let two = invoice(&mut ws, "R-2847", "100.00", "19.00", false);
    let credit = invoice(&mut ws, "GS-184", "10.00", "1.90", true);
    import(
        &mut ws,
        &[
            (10, "-150.00", "Nordpapier GmbH", "eins"),
            (11, "-64.20", "Nordpapier GmbH", "zwei"),
            (12, "-104.72", "Nordpapier GmbH", "drei"),
        ],
    );
    let id = |ws: &Workspace, reference| payment(ws, reference).id;
    let first = id(&ws, "eins");
    // More than is open, more than was paid, the wrong way, nothing.
    for wrong in [
        vec![part(one, "-214.20", "0")],
        vec![part(one, "150", "0")],
        vec![part(one, "-100", "-120")],
        vec![part(one, "-75", "0"), part(one, "-75", "0")],
        vec![],
    ] {
        assert!(ws.settle(first, wrong).is_err());
    }
    ws.settle(first, vec![part(one, "-150", "0")]).unwrap();
    let row = ws.invoice(one).unwrap().row;
    assert_eq!((row.open, row.rest), (true, Some(dec("64.20"))));
    assert_eq!(row.paid, None);
    // Said again, it replaces what was said before.
    ws.settle(first, vec![part(one, "-150", "0")]).unwrap();
    let second = id(&ws, "zwei");
    ws.settle(second, vec![part(one, "-64.20", "0")]).unwrap();
    assert_eq!(ws.invoice(one).unwrap().row.paid, "2026-12-11".parse().ok());
    assert_eq!(ws.paid_by(one).len(), 2);

    // 119.00 less 2 % are 116.62, less a credit note of 11.90 are 104.72.
    let third = id(&ws, "drei");
    let parts = vec![part(two, "-116.62", "-2.38"), part(credit, "11.90", "0")];
    ws.settle(third, parts).unwrap();
    assert!(!ws.invoice(two).unwrap().row.open);
    assert_eq!(ws.paid_by(two)[0].discount, dec("2.38"));
    assert!(ws.to_settle().is_empty());
    // All of it is taken back together.
    ws.unsettle(third).unwrap();
    assert_eq!(ws.to_settle().len(), 2);
}

#[test]
fn rent_is_said_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    import(
        &mut ws,
        &[
            (1, "-950.00", "Hofhaus KG", "Miete Dezember"),
            (2, "-8.50", "Sparkasse Musterhafen", "Entgelt"),
            (28, "-950.00", "HOFHAUS KG", "Miete Januar"),
        ],
    );
    let rent = payment(&ws, "Miete Dezember").id;
    assert_eq!(ws.settle_as_other(rent, true).unwrap(), 2);
    assert_eq!(payment(&ws, "Entgelt").state, PaymentState::Open(None));
    import(&mut ws, &[(29, "-950.00", "Hofhaus KG", "Miete Februar")]);
    assert_eq!(payment(&ws, "Miete Februar").state, PaymentState::Other);
    // Reopened, the next one is asked about again.
    ws.unsettle(rent).unwrap();
    import(&mut ws, &[(30, "-950.00", "Hofhaus KG", "Miete März")]);
    assert_eq!(payment(&ws, "Miete März").state, PaymentState::Open(None));
}

#[test]
fn two_payments_for_one_invoice_are_both_looked_at() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    invoice(&mut ws, "R-2841", "180.00", "34.20", false);
    import(
        &mut ws,
        &[
            (18, "-214.20", "Nordpapier GmbH", "R-2841"),
            (19, "-214.20", "Nordpapier GmbH", "R-2841 nochmal"),
        ],
    );
    let suggested = |row: PaymentRow| match row.state {
        PaymentState::Open(m) => m.map(|m| m.certainty),
        other => panic!("{other:?}"),
    };
    let first = suggested(payment(&ws, "R-2841"));
    assert_eq!(first, Some(Certainty::Check));
    // No invoice is suggested twice.
    assert_eq!(suggested(payment(&ws, "R-2841 nochmal")), None);
}

#[test]
fn an_unknown_account_is_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let private = "DE89370400440532013000";
    let entry = [(18, "-20.00", "Kino", "Karten")];
    let files = [
        ("privat.xml".into(), statement(private, &entry)),
        ("foto.xml".into(), b"<Foto/>".to_vec()),
    ];
    let done = ws.import_statements(&files, &[]).unwrap();
    assert_eq!((done.new, done.accounts.len()), (0, 1));
    assert_eq!(done.accounts[0].iban, private);
    assert_eq!(done.problems.len(), 1);
    assert!(ws.payments().is_empty() && ws.bank_accounts().is_empty());
}

#[test]
fn a_folder_is_read_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(&dir.path().join("daten"));
    let folder = dir.path().join("Kontoauszüge");
    assert!(ws.set_statement_folder(Some(folder.clone())).is_err());
    std::fs::create_dir(&folder).unwrap();
    ws.set_statement_folder(Some(folder.clone())).unwrap();
    let file = folder.join("dezember.xml");
    let entry = [(18, "-20.00", "Kino", "Karten")];
    std::fs::write(&file, statement(SHOP, &entry)).unwrap();
    std::fs::write(folder.join("notiz.txt"), "hallo").unwrap();
    std::fs::write(folder.join("anderes.xml"), "<Anderes/>").unwrap();

    let first = ws.read_statement_folder(&[]).unwrap();
    assert_eq!((first.new, first.accounts.len()), (0, 1));
    let first = ws.read_statement_folder(&[SHOP.into()]).unwrap();
    assert_eq!((first.new, first.problems.len()), (1, 0));
    // Read once, and still there.
    let again = ws.read_statement_folder(&[]).unwrap();
    assert_eq!(again, StatementImport::default());
    assert!(file.exists());
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(ws.read_statement_folder(&[]).is_err());
    ws.set_statement_folder(None).unwrap();
    assert_eq!(ws.payments().len(), 1);
}

#[test]
fn a_removed_account_leaves_what_was_settled() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(&dir.path().join("daten"));
    let id = invoice(&mut ws, "R-2841", "180.00", "34.20", false);
    let folder = dir.path().join("Kontoauszüge");
    std::fs::create_dir(&folder).unwrap();
    let entries = [
        (18, "-214.20", "Nordpapier GmbH", "R-2841"),
        (19, "-20.00", "Kino", "Karten"),
    ];
    let write = |name: &str, entries| {
        std::fs::write(folder.join(name), statement(SHOP, entries)).unwrap();
    };
    write("dezember.xml", &entries);
    ws.set_statement_folder(Some(folder.clone())).unwrap();
    let accept = [SHOP.to_string()];
    assert_eq!(ws.read_statement_folder(&accept).unwrap().new, 2);
    let paid = payment(&ws, "R-2841").id;
    ws.settle(paid, vec![part(id, "-214.20", "0")]).unwrap();

    ws.remove_account(SHOP).unwrap();
    assert!(ws.bank_accounts().is_empty());
    assert_eq!(ws.payments().len(), 1);
    assert!(!ws.invoice(id).unwrap().row.open);
    // Its next file is not asked about.
    write("januar.xml", &[(30, "-5.00", "Kino", "Popcorn")]);
    assert_eq!(
        ws.read_statement_folder(&[]).unwrap(),
        StatementImport::default()
    );
    // Added again: all that is in the folder, and nothing twice.
    let back = ws.read_statement_folder(&accept).unwrap();
    assert_eq!(back.new, 0);
    let file = ("dezember.xml".to_string(), statement(SHOP, &entries));
    let back = ws.import_statements(&[file], &accept).unwrap();
    assert_eq!((back.new, back.known), (1, 1));
    assert_eq!(ws.read_statement_folder(&[]).unwrap().new, 1);
    assert_eq!(ws.payments().len(), 3);
}
