//! Reading accounts over FinTS, against a made-up bank in the same process:
//! no network, no real data.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use easy_bizz_app::{
    BankProblem, BankStep, BankVisit, Error, FixedKeyStore, Line, NoAnswer, Workspace,
};
use fints_client_testbank::{
    Account, BankHandle, BankModel, Booking, LoginSca, TanMethod, TestBank, date,
};

/// The made-up bank, and how many messages reached it.
struct Wire(BankHandle, AtomicUsize);

impl Line for Wire {
    fn send(&self, _: &str, message: &[u8]) -> Result<Vec<u8>, NoAnswer> {
        self.1.fetch_add(1, Ordering::Relaxed);
        let answer = self.0.exchange(message);
        answer.map_err(|_| NoAnswer::Status(500))
    }
}

const BANK: &str = "10050000";
const PIN: &str = "test-pin-1";

fn model() -> BankModel {
    let recent = |days: i64| {
        let day = chrono::Local::now().date_naive() - chrono::Days::new(days.unsigned_abs());
        use chrono::Datelike;
        date(
            day.year().try_into().unwrap(),
            day.month().try_into().unwrap(),
            day.day().try_into().unwrap(),
        )
    };
    let bookings = vec![
        Booking::new(recent(9), "-214.20", "SVWZ+Rechnung R-2841").counterparty("Nordpapier Test"),
        Booking::new(recent(5), "860.00", "SVWZ+A-1072").counterparty("Werkstatt Test"),
    ];
    BankModel {
        blz: BANK.into(),
        accounts: vec![
            Account::giro(BANK, "0001234567", "Testladen")
                .with_bookings("500.00".parse().unwrap(), bookings),
            Account::giro(BANK, "0001234568", "Testladen"),
        ],
        ..BankModel::default()
    }
}

fn wire(model: BankModel) -> Arc<Wire> {
    Arc::new(Wire(TestBank::new(model).handle(), AtomicUsize::new(0)))
}

fn count(wire: &Arc<Wire>) -> usize {
    wire.1.load(Ordering::Relaxed)
}

fn keys() -> FixedKeyStore {
    FixedKeyStore::new([7; 32])
}

fn start(visit: &mut BankVisit, wire: &Arc<Wire>) -> Result<BankStep, BankProblem> {
    visit.start("TEST-123", wire.clone())
}

/// Signs in for the first time and takes the first account.
fn sign_in(ws: &mut Workspace, wire: &Arc<Wire>) -> usize {
    let mut visit = ws.new_bank_visit(BANK, "testuser1", PIN).unwrap();
    let Ok(BankStep::Choose(offered)) = start(&mut visit, wire) else {
        panic!("it asks for the accounts");
    };
    assert_eq!(offered.len(), 2);
    assert!(ws.bank_logins().is_empty(), "nothing is kept yet");
    let step = visit.choose(vec![offered[0].iban.clone()]);
    assert_eq!(step, Ok(BankStep::Done));
    ws.bank_visited(visit).unwrap().new
}

fn has(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|f| {
        let path = f.path();
        match path.is_dir() {
            true => has(&path, text),
            false => {
                let bytes = std::fs::read(path).unwrap();
                bytes.windows(text.len()).any(|w| w == text.as_bytes())
            }
        }
    })
}

#[test]
fn an_account_is_read_and_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    let wire = wire(model());
    assert_eq!(sign_in(&mut ws, &wire), 2);
    assert_eq!(ws.payments().len(), 2);
    let [login] = &ws.bank_logins()[..] else {
        panic!("one access");
    };
    assert_eq!(login.bank, "Berliner Sparkasse");
    assert!(login.daily && login.fetched.is_some() && login.problem.is_none());
    assert_eq!(login.accounts, [ws.bank_accounts()[0].iban.clone()]);
    // Read today already.
    assert!(ws.banks_due().is_empty());
    let id = login.id;
    drop(ws);
    assert!(!has(dir.path(), PIN) && !has(dir.path(), "testuser1"));

    // After a restart with what is stored, and nothing comes twice.
    let mut ws = Workspace::open(dir.path(), &keys()).unwrap();
    let mut visit = ws.bank_visit(id, None).unwrap();
    assert!(!format!("{visit:?}").contains(PIN));
    assert_eq!(start(&mut visit, &wire), Ok(BankStep::Done));
    let done = ws.bank_visited(visit).unwrap();
    assert_eq!((done.new, done.known), (0, 2));
    wire.0.assert_clean();

    // The account goes, and the access with it.
    let iban = ws.bank_accounts()[0].iban.clone();
    ws.remove_account(&iban).unwrap();
    assert!(ws.bank_logins().is_empty());
    assert!(ws.bank_visit(id, None).is_err());
}

#[test]
fn a_refused_pin_is_not_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    let wire = wire(model());

    // A new access: nothing of it is kept.
    let mut visit = ws.new_bank_visit(BANK, "testuser1", "falsch").unwrap();
    assert_eq!(start(&mut visit, &wire), Err(BankProblem::Pin));
    ws.bank_visit_failed(&visit, &BankProblem::Pin).unwrap();
    assert!(ws.bank_logins().is_empty());

    sign_in(&mut ws, &wire);
    let id = ws.bank_logins()[0].id;
    let mut visit = ws.bank_visit(id, Some("falsch")).unwrap();
    let refused = start(&mut visit, &wire).unwrap_err();
    assert_eq!(refused, BankProblem::Pin);
    ws.bank_visit_failed(&visit, &refused).unwrap();
    drop(ws);

    let asked = count(&wire);
    let mut ws = Workspace::open(dir.path(), &keys()).unwrap();
    assert_eq!(ws.bank_logins()[0].problem, Some(BankProblem::Pin));
    assert!(ws.banks_due().is_empty());
    assert!(matches!(ws.bank_visit(id, None), Err(Error::Invalid(_))));
    assert_eq!(count(&wire), asked);

    // The owner enters the right one.
    let mut visit = ws.bank_visit(id, Some(PIN)).unwrap();
    assert_eq!(start(&mut visit, &wire), Ok(BankStep::Done));
    ws.bank_visited(visit).unwrap();
    assert_eq!(ws.bank_logins()[0].problem, None);
}

#[test]
fn a_visit_the_app_did_not_end_waits_for_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    let wire = wire(model());
    sign_in(&mut ws, &wire);
    let id = ws.bank_logins()[0].id;
    drop(ws.bank_visit(id, None).unwrap());
    drop(ws);
    let ws = Workspace::open(dir.path(), &keys()).unwrap();
    assert_eq!(ws.bank_logins()[0].problem, Some(BankProblem::Approval));
    assert!(ws.banks_due().is_empty());
}

#[test]
fn the_owner_approves_in_the_app_of_the_bank() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    let mut model = model();
    model.login_sca = LoginSca::Tan;
    model.hitans_version = 7;
    model.tan_methods = vec![TanMethod::decoupled(923, "pushTAN 2.0", 2)];
    let wire = wire(model);
    let mut visit = ws.new_bank_visit(BANK, "testuser1", PIN).unwrap();
    let mut step = start(&mut visit, &wire).unwrap();
    let mut asked = 0;
    while matches!(step, BankStep::Approve(_)) {
        step = visit.approved().unwrap();
        asked += 1;
    }
    assert_eq!(asked, 2);
    let BankStep::Choose(offered) = step else {
        panic!("{step:?}");
    };
    let all = offered.iter().map(|a| a.iban.clone()).collect();
    let mut step = visit.choose(all).unwrap();
    while matches!(step, BankStep::Approve(_)) {
        step = visit.approved().unwrap();
    }
    assert_eq!(ws.bank_visited(visit).unwrap().new, 2);
    assert_eq!(ws.bank_accounts().len(), 2);
}

#[test]
fn what_is_missing_is_said_before_the_bank_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::create(dir.path(), &keys()).unwrap();
    let Err(Error::Invalid(problems)) = ws.new_bank_visit("1", " ", "") else {
        panic!();
    };
    let fields: Vec<_> = problems.iter().map(|p| p.field.as_str()).collect();
    assert_eq!(fields, ["bank", "user", "pin"]);
}
