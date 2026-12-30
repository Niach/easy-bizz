//! Statement files, all made up.

use std::io::{Cursor, Write};

use bank::{Error, Transaction, merge, statements};
use rust_decimal::Decimal;
use zip::write::SimpleFileOptions;

fn d(text: &str) -> Decimal {
    text.parse().unwrap()
}

fn wrap(version: &str, inside: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.{version}"><BkToCstmrStmt>
<GrpHdr><MsgId>1</MsgId><CreDtTm>2026-12-20T18:00:00+01:00</CreDtTm></GrpHdr>
<Stmt><Id>1</Id><Acct><Id><IBAN>DE02 1203 0000 0000 2020 51</IBAN></Id><Ccy>EUR</Ccy>
<Ownr><Nm>Blumen Beispiel</Nm></Ownr></Acct>{inside}</Stmt></BkToCstmrStmt></Document>"#
    )
}

fn balance(code: &str, amount: &str) -> String {
    format!(
        "<Bal><Tp><CdOrPrtry><Cd>{code}</Cd></CdOrPrtry></Tp><Amt Ccy=\"EUR\">{amount}</Amt>\
         <CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2026-12-20</Dt></Dt></Bal>"
    )
}

/// 2019: a supplier is paid, a customer pays, a fee without details.
fn old() -> String {
    wrap(
        "02",
        &format!(
            r#"{}{}
<Ntry><Amt Ccy="EUR">214.20</Amt><CdtDbtInd>DBIT</CdtDbtInd><Sts>BOOK</Sts>
<BookgDt><Dt>2026-12-18</Dt></BookgDt><ValDt><Dt>2026-12-19</Dt></ValDt>
<NtryDtls><TxDtls><Refs><EndToEndId>NOTPROVIDED</EndToEndId></Refs>
<RltdPties><Dbtr><Nm>Blumen Beispiel</Nm></Dbtr>
<DbtrAcct><Id><IBAN>DE02120300000000202051</IBAN></Id></DbtrAcct>
<Cdtr><Nm>Nordpapier GmbH</Nm></Cdtr><CdtrAcct><Id><IBAN>DE62210500001234567890</IBAN></Id></CdtrAcct></RltdPties>
<RmtInf><Ustrd>R-2841 /</Ustrd><Ustrd>10842</Ustrd></RmtInf></TxDtls></NtryDtls>
<AddtlNtryInf>Überweisung</AddtlNtryInf></Ntry>
<Ntry><Amt Ccy="EUR">938.56</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts>BOOK</Sts>
<BookgDt><DtTm>2026-12-19T00:00:00</DtTm></BookgDt>
<NtryDtls><TxDtls><Refs><EndToEndId>RE-2026-0004</EndToEndId></Refs>
<RltdPties><Dbtr><Nm>Hotel am Park GmbH</Nm></Dbtr></RltdPties></TxDtls></NtryDtls></Ntry>
<Ntry><Amt Ccy="EUR">7.90</Amt><CdtDbtInd>DBIT</CdtDbtInd><Sts>BOOK</Sts>
<BookgDt><Dt>2026-12-20</Dt></BookgDt><AddtlNtryInf>Entgelt</AddtlNtryInf></Ntry>
<Ntry><Amt Ccy="EUR">55.00</Amt><CdtDbtInd>DBIT</CdtDbtInd><Sts>PDNG</Sts>
<BookgDt><Dt>2026-12-20</Dt></BookgDt></Ntry>"#,
            balance("OPBD", "1000.00"),
            balance("CLBD", "1716.46"),
        ),
    )
}

#[test]
fn a_statement_is_read() {
    let [s] = &statements(old().as_bytes()).unwrap()[..] else {
        panic!("one statement")
    };
    assert_eq!(s.iban, "DE02120300000000202051");
    assert_eq!(s.owner.as_deref(), Some("Blumen Beispiel"));
    assert_eq!(s.balance.unwrap().1, d("1716.46"));
    let [paper, hotel, fee] = &s.transactions[..] else {
        panic!("{:?}", s.transactions)
    };
    assert_eq!(paper.amount, d("-214.20"));
    assert_eq!(paper.date.to_string(), "2026-12-18");
    assert_eq!(paper.name.as_deref(), Some("Nordpapier GmbH"));
    assert_eq!(paper.iban.as_deref(), Some("DE62210500001234567890"));
    assert_eq!(paper.reference, "R-2841 / 10842");
    assert_eq!(paper.kind.as_deref(), Some("Überweisung"));
    assert_eq!(hotel.amount, d("938.56"));
    assert_eq!(hotel.name.as_deref(), Some("Hotel am Park GmbH"));
    assert_eq!(hotel.reference, "RE-2026-0004");
    assert_eq!(
        (fee.name.as_ref(), fee.kind.as_deref()),
        (None, Some("Entgelt"))
    );
}

/// The version banks send since November 2025, with a collective payment
/// and one that came back.
#[test]
fn a_collective_payment_is_told_apart() {
    let tx = |amount: &str, name: &str, reference: &str| {
        format!(
            r#"<TxDtls><Amt Ccy="EUR">{amount}</Amt><CdtDbtInd>DBIT</CdtDbtInd>
<RltdPties><Cdtr><Pty><Nm>{name}</Nm></Pty></Cdtr></RltdPties>
<RmtInf><Ustrd>{reference}</Ustrd></RmtInf></TxDtls>"#
        )
    };
    let entry = |details: &str| {
        format!(
            r#"<Ntry><Amt Ccy="EUR">300.00</Amt><CdtDbtInd>DBIT</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts>
<BookgDt><Dt>2026-12-18</Dt></BookgDt><NtryDtls>{details}</NtryDtls></Ntry>"#
        )
    };
    let both = tx("214.20", "Nordpapier GmbH", "R-2841") + &tx("85.80", "Glaswerk", "0931");
    let read = |xml: String| statements(xml.as_bytes()).unwrap().remove(0).transactions;
    let found = read(wrap("08", &entry(&both)));
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].amount, d("-214.20"));
    assert_eq!(found[1].name.as_deref(), Some("Glaswerk"));
    // Parts that are not the whole: only the sum is certain.
    let some = tx("214.20", "Nordpapier GmbH", "R-2841") + &tx("80.80", "Glaswerk", "0931");
    let found = read(wrap("08", &entry(&some)));
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].amount, found[0].name.as_ref()), (d("-300"), None));
    assert_eq!(found[0].reference, "R-2841 · 0931");
    // Our own payment comes back: still theirs, though it is a credit now.
    let back = r#"<Ntry><Amt Ccy="EUR">85.80</Amt><CdtDbtInd>CRDT</CdtDbtInd><RvslInd>true</RvslInd>
<Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>2026-12-19</Dt></BookgDt><NtryDtls><TxDtls><RltdPties>
<Dbtr><Pty><Nm>Blumen Beispiel</Nm></Pty></Dbtr><Cdtr><Pty><Nm>Glaswerk</Nm></Pty></Cdtr>
</RltdPties></TxDtls></NtryDtls></Ntry>"#;
    let found = read(wrap("08", back));
    assert_eq!(found[0].name.as_deref(), Some("Glaswerk"));
    assert_eq!(found[0].amount, d("85.80"));
}

fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn statements_come_zipped() {
    let old = old();
    let zip = zipped(&[
        ("2026-12-19.xml", old.as_bytes()),
        ("LIESMICH.txt", b"hallo"),
        ("anderes.xml", b"<Document/>"),
        ("2026-12-20.XML", old.as_bytes()),
    ]);
    assert_eq!(statements(&zip).unwrap().len(), 2);
    assert_eq!(statements(&zipped(&[])), Err(Error::NotAStatement));
    // Small as a file, enormous once open.
    let bomb = vec![b' '; 65 << 20];
    assert_eq!(
        statements(&zipped(&[("a.xml", &bomb)])),
        Err(Error::TooLarge)
    );
}

#[test]
fn what_is_no_statement_is_refused() {
    for nonsense in ["", "hallo", "<Document/>", "<Invoice/>", "PK\u{3}\u{4}xx"] {
        assert_eq!(
            statements(nonsense.as_bytes()),
            Err(Error::NotAStatement),
            "{nonsense}"
        );
    }
    // Entities could make a small file enormous.
    let entity = old().replacen(
        "<Document",
        "<!DOCTYPE Document [<!ENTITY a \"aaaa\">]><Document",
        1,
    );
    assert!(statements(entity.as_bytes()).is_err());
    let deep = "<a>".repeat(200_000) + &"</a>".repeat(200_000);
    assert!(statements(deep.as_bytes()).is_err());
    let damaged = |xml: String| {
        let read = statements(xml.as_bytes());
        assert!(matches!(read, Err(Error::Damaged(_))), "{read:?}");
    };
    damaged(old().replace("938.56", "938.57"));
    damaged(old().replace(">214.20<", ">viel<"));
    damaged(old().replace("DE02 1203 0000 0000 2020 51", ""));
}

fn paid(amount: &str, reference: &str) -> Transaction {
    Transaction {
        date: "2026-12-18".parse().unwrap(),
        amount: d(amount),
        currency: "EUR".into(),
        name: Some("Parkhaus".into()),
        iban: None,
        reference: reference.into(),
        kind: None,
    }
}

#[test]
fn nothing_is_there_twice() {
    let first = statements(old().as_bytes()).unwrap().remove(0).transactions;
    assert_eq!(merge([], first.clone()).len(), 3);
    assert_eq!(merge(&first, first.clone()), []);
    // The same transaction with other line breaks.
    let known = [paid("-2.50", "Ticket 4711")];
    assert_eq!(merge(&known, vec![paid("-2.5", "TICKET\n47 11")]), []);
    // Two equal tickets on one day are two.
    let twice = vec![known[0].clone(), known[0].clone()];
    assert_eq!(merge([], twice.clone()).len(), 2);
    assert_eq!(merge(&known, twice.clone()).len(), 1);
    assert_eq!(merge(&twice, twice.clone()), []);
}
