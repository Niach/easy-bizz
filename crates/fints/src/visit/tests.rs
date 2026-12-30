//! Against a made-up bank in the same process: no network, no real data.

use std::sync::atomic::{AtomicUsize, Ordering};

use fints_client_testbank::{
    Account as Konto, BankHandle, BankModel, Booking, JobSpec, LoginSca, TanMethod, TanRule,
    TestBank, date,
};

use super::*;
use crate::{Https, NoAnswer};

/// The made-up bank, and how many messages reached it.
struct Wire(BankHandle, AtomicUsize);

impl Line for Wire {
    fn send(&self, _: &str, message: &[u8]) -> Result<Vec<u8>, NoAnswer> {
        self.1.fetch_add(1, Ordering::Relaxed);
        let answer = self.0.exchange(message);
        answer.map_err(|_| NoAnswer::Status(500))
    }
}

const FIRST: &str = "0001234567";

fn model() -> BankModel {
    let mut model = BankModel::default();
    let bookings = vec![
        Booking::new(date(2026, 3, 2), "-214.20", "SVWZ+Rechnung R-2841")
            .posting_text("UEBERWEISUNG")
            .counterparty("Nordpapier Test"),
        Booking::new(date(2026, 3, 5), "860.00", "SVWZ+A-1072").counterparty("Werkstatt Test"),
    ];
    model.accounts = vec![
        Konto::giro("12345678", FIRST, "Testladen Eins")
            .with_bookings("500.00".parse().unwrap(), bookings),
        Konto::giro("12345678", "0001234568", "Testladen Eins"),
    ];
    model
}

fn wire(model: BankModel) -> Arc<Wire> {
    Arc::new(Wire(TestBank::new(model).handle(), AtomicUsize::new(0)))
}

fn access(pin: &str) -> Access {
    Access {
        bank: "12345678".into(),
        user: "testuser1".into(),
        pin: pin.into(),
    }
}

fn start(wire: &Arc<Wire>, pin: &str, memory: Option<&str>) -> Result<(Visit, Step), Error> {
    let config = BankConfig::new("Testbank", "12345678", "TESTDEFFXXX", "test:");
    Visit::at(config, &access(pin), memory, "TEST-123", wire.clone())
}

fn first(step: &Step) -> String {
    match step {
        Step::Accounts(accounts) => accounts[0].iban.clone(),
        other => panic!("{other:?}"),
    }
}

fn since() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()
}

#[test]
fn balance_and_transactions_are_read() {
    let wire = wire(model());
    let (mut visit, step) = start(&wire, "test-pin-1", None).unwrap();
    let Step::Accounts(accounts) = &step else {
        panic!("{step:?}");
    };
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].owner.as_deref(), Some("Testladen Eins"));

    let Step::Read(read) = visit.read(&[first(&step)], since()).unwrap() else {
        panic!();
    };
    let [statement] = &read[..] else {
        panic!("{read:?}");
    };
    assert_eq!(statement.iban, first(&step));
    assert_eq!(statement.currency, "EUR");
    assert_eq!(statement.balance.unwrap().1, "1145.80".parse().unwrap());
    let [paid, got] = &statement.transactions[..] else {
        panic!("{statement:?}");
    };
    assert_eq!(paid.amount, "-214.20".parse().unwrap());
    assert_eq!(paid.date, NaiveDate::from_ymd_opt(2026, 3, 2).unwrap());
    assert_eq!(paid.reference, "Rechnung R-2841");
    assert_eq!(paid.name.as_deref(), Some("Nordpapier Test"));
    assert_eq!(paid.kind.as_deref(), Some("UEBERWEISUNG"));
    assert_eq!(got.amount, "860.00".parse().unwrap());

    // A second time nothing is new.
    let known = statement.transactions.clone();
    assert!(bank::merge(&known, known.clone()).is_empty());

    // The next visit is the same computer for the bank.
    let memory = visit.leave().unwrap();
    assert!(!memory.contains("test-pin-1"));
    let (_, step) = start(&wire, "test-pin-1", Some(&memory)).unwrap();
    assert!(matches!(step, Step::Accounts(_)));
    assert_eq!(wire.0.issued_system_ids().len(), 1);
    wire.0.assert_clean();
}

#[test]
fn approval_in_the_app_is_waited_for() {
    let mut model = model();
    model.login_sca = LoginSca::Tan;
    model.hitans_version = 7;
    model.tan_methods = vec![
        TanMethod::typed(921, "chipTAN manuell", "123456"),
        TanMethod::decoupled(923, "pushTAN 2.0", 2),
    ];
    let wire = wire(model);
    let (mut visit, mut step) = start(&wire, "test-pin-1", None).unwrap();
    let Step::Approve(challenge) = &step else {
        panic!("{step:?}");
    };
    let by_itself = matches!(
        challenge.proof,
        Proof::App {
            by_itself: true,
            ..
        }
    );
    assert!(by_itself, "{challenge:?}");
    // Not that way, and the bank goes on waiting.
    assert_eq!(visit.tan("123456"), Err(Error::OutOfTurn));
    let mut asked = 0;
    while matches!(step, Step::Approve(_)) {
        step = visit.approved().unwrap();
        asked += 1;
    }
    assert_eq!(asked, 2);
    assert!(matches!(step, Step::Accounts(_)));
}

#[test]
fn a_tan_can_be_wanted_in_the_middle() {
    let mut model = model();
    let spec = JobSpec {
        server_tan: TanRule::Required,
        hipins_needs_tan: true,
        ..JobSpec::new(&[5, 6, 7])
    };
    model.jobs.insert("HKKAZ", spec);
    let wire = wire(model);
    let (mut visit, step) = start(&wire, "test-pin-1", None).unwrap();
    let step = visit.read(&[first(&step)], since()).unwrap();
    let Step::Approve(challenge) = &step else {
        panic!("{step:?}");
    };
    assert_eq!(challenge.words, "Bitte geben Sie die TAN ein");
    assert_eq!(challenge.proof, Proof::Tan { picture: None });
    assert!(!challenge.again);
    let Ok(Step::Approve(challenge)) = visit.tan("000000") else {
        panic!();
    };
    assert!(challenge.again);
    let Ok(Step::Read(read)) = visit.tan(" 123456 ") else {
        panic!();
    };
    assert_eq!(read[0].transactions.len(), 2);
    assert_eq!(visit.tan("123456"), Err(Error::OutOfTurn));
    wire.0.assert_clean();
}

#[test]
fn a_refused_pin_is_sent_once() {
    let wire = wire(model());
    let refused = start(&wire, "wrong", None).unwrap_err();
    assert_eq!(refused, Error::PinRefused);
    assert!(!refused.may_repeat());
    assert_eq!(wire.1.load(Ordering::Relaxed), 1);
}

#[test]
fn no_secret_is_in_what_gets_printed() {
    let wire = wire(model());
    let (visit, _) = start(&wire, "test-pin-1", None).unwrap();
    let printed = format!(
        "{:?} {:?} {visit:?}",
        access("test-pin-1"),
        start(&wire, "geheim", None)
    );
    for secret in ["test-pin-1", "geheim", "testuser1"] {
        assert!(!printed.contains(secret), "{printed}");
    }
}

struct Nobody;

impl Line for Nobody {
    fn send(&self, _: &str, _: &[u8]) -> Result<Vec<u8>, NoAnswer> {
        Err(NoAnswer::Unreachable)
    }
}

#[test]
fn without_a_line_it_may_be_tried_again() {
    let config = || BankConfig::new("Testbank", "12345678", "TESTDEFFXXX", "test:");
    let lost = Visit::at(config(), &access("x"), None, "T", Arc::new(Nobody)).unwrap_err();
    assert_eq!(lost, Error::Unreachable);
    assert!(lost.may_repeat());
    // Never without encryption, whatever the address says.
    let mut plain = config();
    plain.url = fints_client::FinTSUrl::new("http://127.0.0.1:9/");
    let line = Arc::new(Https::default());
    assert!(Visit::at(plain, &access("x"), None, "T", line).is_err());
}

/// The library can order transfers. Even when asked to, none gets out.
#[test]
fn a_transfer_does_not_get_out() {
    let wire = wire(model());
    let line = ReadOnly(wire.clone());
    let inside = "HNSHK:2:4+1'HKCCS:3:1+DE1:X+urn+@3@xml'HNSHA:4:2+1'";
    let message = format!(
        "HNHBK:1:3+0+300+0+1'HNVSD:999:1+@{}@{inside}'HNHBS:5:1+1'",
        inside.len()
    );
    let sent = now(fints_client::transport::Transport::send(
        &line,
        "test:",
        message.as_bytes(),
    ));
    assert!(sent.is_err());
    assert_eq!(wire.1.load(Ordering::Relaxed), 0);
}

#[test]
fn tags_of_the_bank_become_lines() {
    assert_eq!(
        plain("Bitte <b>prüfen</b>:<br>Laden<br/><ul><li>1</li></ul>"),
        "Bitte prüfen:\nLaden\n1"
    );
    assert_eq!(plain("3 < 4"), "3 < 4");
}
