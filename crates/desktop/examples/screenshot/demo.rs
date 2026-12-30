//! Made-up data behind the screens, for screenshots and tests only: it is
//! not part of the app. The app core is the real one, over a folder that
//! goes away with the [`Demo`].

#[path = "releases.rs"]
pub mod releases;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use easy_bizz_app::mail::{
    MailAttachment, MailBatch, MailError, MailMessage, MailRequest, MailTransport, Skipped,
};
use easy_bizz_app::{Error, FixedKeyStore, Line, NoAnswer, Outbox, Reader, Runner};
use easy_bizz_desktop::app::{App, Places};
use easy_bizz_desktop::backend::{
    Backend, Booking, ChartId, Company, Customer, Draft, DraftLine, Filter, InvoiceId, MailAccount,
    PaymentRow, SmtpAccount,
};
pub use fints_client_testbank::TanMethod;
use fints_client_testbank::{Account, BankHandle, BankModel, Booking as Entry, LoginSca, TestBank};
use rust_decimal::{Decimal, RoundingStrategy};
use tempfile::TempDir;
use uuid::Uuid;

pub struct Demo {
    pub app: Arc<App>,
    /// The bank it can sign in at.
    pub bank: Arc<DemoBank>,
    /// For files the demo takes in and gives out.
    pub folder: TempDir,
}

fn decimal(text: &str) -> Decimal {
    text.parse().expect("a number")
}

pub fn company() -> Company {
    Company {
        name: "Blumen Beispiel".into(),
        street: "Musterweg 1".into(),
        post_code: "10115".into(),
        city: "Berlin".into(),
        vat_id: "DE123456789".into(),
        iban: "DE02120300000000202051".into(),
        contact_name: "Laden".into(),
        phone: "030 1234567".into(),
        email: "laden@example.org".into(),
        ..Company::default()
    }
}

fn line(name: &str, quantity: &str, unit: &str, price: &str, rate: u32) -> DraftLine {
    DraftLine {
        name: name.into(),
        quantity: decimal(quantity),
        unit: unit.into(),
        price: decimal(price),
        vat_rate: rate.into(),
        ..DraftLine::default()
    }
}

/// An invoice of a supplier, as XRechnung.
pub struct Received<'a> {
    pub seller: &'a str,
    pub number: &'a str,
    pub date: &'a str,
    pub due: &'a str,
    pub rate: u32,
    /// What, how many, the price of one.
    pub lines: &'a [(&'a str, &'a str, &'a str)],
}

impl Received<'_> {
    pub fn xml(&self) -> String {
        let cents = |d: Decimal| {
            let mut d = d.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
            d.rescale(2);
            d
        };
        let own = company();
        let mut net = Decimal::ZERO;
        let mut lines = String::new();
        for (i, (name, quantity, price)) in self.lines.iter().enumerate() {
            let total = cents(decimal(quantity) * decimal(price));
            net += total;
            lines += &format!(
                r#"<cac:InvoiceLine><cbc:ID>{id}</cbc:ID><cbc:InvoicedQuantity unitCode="C62">{quantity}</cbc:InvoicedQuantity><cbc:LineExtensionAmount currencyID="EUR">{total}</cbc:LineExtensionAmount><cac:Item><cbc:Name>{name}</cbc:Name><cac:ClassifiedTaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>{rate}</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:ClassifiedTaxCategory></cac:Item><cac:Price><cbc:PriceAmount currencyID="EUR">{price}</cbc:PriceAmount></cac:Price></cac:InvoiceLine>"#,
                id = i + 1,
                rate = self.rate,
            );
        }
        let vat = cents(net * Decimal::from(self.rate) / Decimal::from(100));
        let gross = net + vat;
        let Received {
            seller,
            number,
            date,
            due,
            rate,
            ..
        } = self;
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
<cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
<cbc:ProfileID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</cbc:ProfileID>
<cbc:ID>{number}</cbc:ID><cbc:IssueDate>{date}</cbc:IssueDate><cbc:DueDate>{due}</cbc:DueDate>
<cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode><cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode><cbc:BuyerReference>Laden</cbc:BuyerReference>
<cac:AccountingSupplierParty><cac:Party><cbc:EndpointID schemeID="EM">rechnung@example.com</cbc:EndpointID>
<cac:PostalAddress><cbc:StreetName>Beispielallee 20</cbc:StreetName><cbc:CityName>Musterstadt</cbc:CityName><cbc:PostalZone>12345</cbc:PostalZone><cac:Country><cbc:IdentificationCode>DE</cbc:IdentificationCode></cac:Country></cac:PostalAddress>
<cac:PartyTaxScheme><cbc:CompanyID>DE111111125</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
<cac:PartyLegalEntity><cbc:RegistrationName>{seller}</cbc:RegistrationName></cac:PartyLegalEntity>
<cac:Contact><cbc:Name>Kundendienst</cbc:Name><cbc:Telephone>0800 1234567</cbc:Telephone><cbc:ElectronicMail>rechnung@example.com</cbc:ElectronicMail></cac:Contact></cac:Party></cac:AccountingSupplierParty>
<cac:AccountingCustomerParty><cac:Party><cbc:EndpointID schemeID="EM">{own_email}</cbc:EndpointID>
<cac:PostalAddress><cbc:StreetName>{own_street}</cbc:StreetName><cbc:CityName>{own_city}</cbc:CityName><cbc:PostalZone>{own_post_code}</cbc:PostalZone><cac:Country><cbc:IdentificationCode>DE</cbc:IdentificationCode></cac:Country></cac:PostalAddress>
<cac:PartyTaxScheme><cbc:CompanyID>{own_vat_id}</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
<cac:PartyLegalEntity><cbc:RegistrationName>{own_name}</cbc:RegistrationName></cac:PartyLegalEntity></cac:Party></cac:AccountingCustomerParty>
<cac:Delivery><cbc:ActualDeliveryDate>{date}</cbc:ActualDeliveryDate></cac:Delivery>
<cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode><cac:PayeeFinancialAccount><cbc:ID>DE75512108001245126199</cbc:ID></cac:PayeeFinancialAccount></cac:PaymentMeans>
<cac:TaxTotal><cbc:TaxAmount currencyID="EUR">{vat}</cbc:TaxAmount><cac:TaxSubtotal><cbc:TaxableAmount currencyID="EUR">{net}</cbc:TaxableAmount><cbc:TaxAmount currencyID="EUR">{vat}</cbc:TaxAmount><cac:TaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>{rate}</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal></cac:TaxTotal>
<cac:LegalMonetaryTotal><cbc:LineExtensionAmount currencyID="EUR">{net}</cbc:LineExtensionAmount><cbc:TaxExclusiveAmount currencyID="EUR">{net}</cbc:TaxExclusiveAmount><cbc:TaxInclusiveAmount currencyID="EUR">{gross}</cbc:TaxInclusiveAmount><cbc:PayableAmount currencyID="EUR">{gross}</cbc:PayableAmount></cac:LegalMonetaryTotal>
{lines}
</Invoice>"#,
            own_name = own.name,
            own_street = own.street,
            own_city = own.city,
            own_post_code = own.post_code,
            own_vat_id = own.vat_id,
            own_email = own.email,
        )
    }
}

/// The same goods as a credit note: UBL has its own document for it.
#[allow(dead_code)]
pub fn credit_note(invoice: &str) -> String {
    let due = invoice.find("<cbc:DueDate>").expect("a due date");
    let end = invoice.find("</cbc:DueDate>").expect("its end");
    let date = &invoice[due + "<cbc:DueDate>".len()..end];
    let means = "</cbc:PaymentMeansCode>";
    invoice
        .replace(&invoice[due..end + "</cbc:DueDate>".len()], "")
        .replace(
            means,
            &format!("{means}<cbc:PaymentDueDate>{date}</cbc:PaymentDueDate>"),
        )
        .replace("schema:xsd:Invoice-2", "schema:xsd:CreditNote-2")
        .replace("<Invoice ", "<CreditNote ")
        .replace("</Invoice>", "</CreditNote>")
        .replace(
            "<cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>",
            "<cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>",
        )
        .replace("cac:InvoiceLine", "cac:CreditNoteLine")
        .replace("cbc:InvoicedQuantity", "cbc:CreditedQuantity")
}

/// A PDF without an invoice inside: an empty page.
pub fn plain_pdf() -> Vec<u8> {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>",
    ];
    let mut pdf = String::from("%PDF-1.7\n");
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let start = pdf.len();
    pdf += "xref\n0 4\n0000000000 65535 f \n";
    for offset in offsets {
        pdf += &format!("{offset:010} 00000 n \n");
    }
    pdf += &format!("trailer\n<</Size 4/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
    pdf.into_bytes()
}

pub fn customer(name: &str, street: &str, post_code: &str, city: &str) -> Customer {
    Customer {
        name: name.into(),
        street: street.into(),
        post_code: post_code.into(),
        city: city.into(),
        ..Customer::default()
    }
}

fn mailed(number: &str, price: &str) -> String {
    let invoice = Received {
        seller: "Kaffeerösterei Beispiel",
        number,
        date: "2026-11-30",
        due: "2026-12-14",
        rate: 7,
        lines: &[("Röstkaffee, 1 kg", "6", price)],
    };
    invoice.xml()
}

/// A mail server that knows one password and holds three mails.
pub struct Mailbox;

#[allow(dead_code)]
pub const LONG_NUMBER: &str = "2026/NIEDERLASSUNG-NORD/0000000123456789-ABCDEF-KORREKTUR-2";

/// What [`Mailbox`] lets in.
pub const PASSWORD: &str = "geheim";

impl MailTransport for Mailbox {
    fn fetch(&mut self, request: &MailRequest) -> Result<MailBatch, MailError> {
        if request.password != PASSWORD {
            return Err(MailError(format!(
                "{} refused the login: [AUTHENTICATIONFAILED] Invalid credentials",
                request.host
            )));
        }
        let attachment = |filename: &str, content| MailAttachment {
            filename: filename.into(),
            media_type: "application/xml",
            content,
        };
        let invoice = |number: &str, price: &str| {
            let xml = mailed(number, price);
            attachment(&format!("{number}.xml"), Ok(xml.into_bytes()))
        };
        let messages = [
            ("Ihre Rechnung K-2291", invoice("K-2291", "18.90")),
            ("Ihre Rechnung K-2304", invoice("K-2304", "19.40")),
            ("Baupläne", attachment("plaene.pdf", Err(Skipped::TooLarge))),
        ];
        let after = request.after.map_or(0, |p| p.uid);
        let messages: Vec<MailMessage> = (1..)
            .zip(messages)
            .filter(|(uid, _)| *uid > after)
            .map(|(uid, (subject, attachment))| MailMessage {
                uid,
                subject: subject.into(),
                date: Some("2026-11-30T09:12:00+01:00".into()),
                skipped: None,
                attachments: vec![attachment],
            })
            .collect();
        Ok(MailBatch {
            uid_validity: 1,
            last_uid: 3,
            pending: 0,
            messages,
        })
    }
}

/// A mail server that takes every mail of the one account.
struct Post;

impl Outbox for Post {
    fn check(&self, _: &SmtpAccount, password: &str) -> easy_bizz_app::Result<()> {
        if password == PASSWORD {
            return Ok(());
        }
        Err(Error::Mail {
            text: "Die Anmeldung wurde abgelehnt. Bitte Benutzername und Passwort prüfen.".into(),
            original: "535 5.7.8 authentication failed".into(),
        })
    }

    fn send(
        &self,
        account: &SmtpAccount,
        password: &str,
        _: &lettre::Message,
    ) -> easy_bizz_app::Result<()> {
        self.check(account, password)
    }
}

/// The bank's code: signing in needs one that exists. No message leaves the
/// process.
#[allow(dead_code)]
pub const BANK: &str = "10050000";
#[allow(dead_code)]
pub const PIN: &str = "test-pin-1";

/// A made-up bank.
pub struct DemoBank(Mutex<BankHandle>);

impl DemoBank {
    /// Its accounts, with this way to approve every visit; none for no
    /// approval.
    pub fn model(approve: Option<TanMethod>) -> BankModel {
        let today = chrono::Local::now().date_naive();
        let day = |ago: u64| {
            let text = (today - chrono::Days::new(ago)).to_string();
            text.parse().expect("a day")
        };
        let entries = vec![
            Entry::new(day(12), "-269.18", "SVWZ+2026-004812 Kunde 10842")
                .counterparty("Stadtwerke Musterstadt"),
            Entry::new(day(4), "938.56", "SVWZ+RE-2026-0004").counterparty("Hotel am Park GmbH"),
            Entry::new(day(2), "-950.00", "SVWZ+Miete Dezember").counterparty("Hofhaus KG"),
        ];
        let opening = Decimal::new(449_901, 2);
        let mut model = BankModel {
            blz: BANK.into(),
            accounts: vec![
                Account::giro(BANK, "0001234567", "Blumen Beispiel")
                    .with_bookings(opening, entries),
                Account::giro(BANK, "0001234568", "Blumen Beispiel"),
            ],
            ..BankModel::default()
        };
        if let Some(method) = approve {
            model.login_sca = LoginSca::Tan;
            model.hitans_version = 7;
            model.tan_methods = vec![method];
        }
        model
    }

    /// From now on it is this one.
    #[allow(dead_code)]
    pub fn becomes(&self, model: BankModel) {
        *self.0.lock().expect("the bank") = TestBank::new(model).handle();
    }
}

impl Line for DemoBank {
    fn send(&self, _: &str, message: &[u8]) -> Result<Vec<u8>, NoAnswer> {
        let answer = self.0.lock().expect("the bank").exchange(message);
        answer.map_err(|_| NoAnswer::Status(500))
    }
}

impl Demo {
    /// Nothing set up yet.
    pub fn fresh() -> Self {
        Demo::over(tempfile::tempdir().expect("a temporary folder"))
    }

    /// The same data after the app was closed and started again.
    #[allow(dead_code)]
    pub fn reopened(self) -> Self {
        drop(self.app);
        Demo::over(self.folder)
    }

    fn over(folder: TempDir) -> Self {
        let places = Places::inside(folder.path());
        let updater = releases::updater(folder.path(), places.update_files());
        let bank = TestBank::new(DemoBank::model(None)).handle();
        let bank = Arc::new(DemoBank(Mutex::new(bank)));
        let app = App::new(places, Box::new(FixedKeyStore::new([7; 32])))
            .with_outside(Runner::InProcess, Box::new(Mailbox))
            .with_outbox(Box::new(Post))
            .with_bank(Some(bank.clone()))
            .with_reader(Reader::Here)
            .with_updater(Some(updater));
        Demo {
            app: Arc::new(app),
            bank,
            folder,
        }
    }

    /// Set up, without any invoice.
    pub fn empty() -> Self {
        let demo = Demo::fresh();
        demo.app.create(&company()).expect("set up");
        demo
    }

    /// Writes a file to import.
    pub fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let file = self.folder.path().join(name);
        std::fs::write(&file, content).expect("write the file");
        file
    }

    /// Fetches invoices from [`Mailbox`].
    #[allow(dead_code)]
    pub fn add_mailbox(&self, password: &str) {
        let id = &self.app.extensions().expect("the extensions")[0].id;
        self.app.add_extension(id).expect("add it");
        let account = MailAccount {
            server: "imap.example.org".into(),
            folder: "INBOX".into(),
            username: "laden@example.org".into(),
        };
        self.app
            .set_mail_account(id, &account, password)
            .expect("set it up");
        self.app.fetch(id).expect("fetch");
    }

    /// A bank statement as a file: day, amount, name, account, reference.
    pub fn statement(&self, name: &str, entries: &[(&str, &str, &str, &str, &str)]) -> PathBuf {
        let entry = |(day, amount, name, iban, text): &(&str, &str, &str, &str, &str)| {
            let (side, role) = match amount.starts_with('-') {
                true => ("DBIT", "Cdtr"),
                false => ("CRDT", "Dbtr"),
            };
            let amount = amount.trim_start_matches('-');
            let account = match *iban {
                "" => String::new(),
                iban => format!("<{role}Acct><Id><IBAN>{iban}</IBAN></Id></{role}Acct>"),
            };
            format!(
                "<Ntry><Amt Ccy=\"EUR\">{amount}</Amt><CdtDbtInd>{side}</CdtDbtInd>\
                 <Sts>BOOK</Sts><BookgDt><Dt>{day}</Dt></BookgDt><NtryDtls><TxDtls><RltdPties>\
                 <{role}><Nm>{name}</Nm></{role}>{account}</RltdPties>\
                 <RmtInf><Ustrd>{text}</Ustrd></RmtInf></TxDtls></NtryDtls></Ntry>"
            )
        };
        let entries: String = entries.iter().map(entry).collect();
        let own = company();
        let xml = format!(
            "<Document><BkToCstmrStmt><Stmt><Acct><Id><IBAN>{}</IBAN></Id>\
             <Ownr><Nm>{}</Nm></Ownr></Acct><Bal><Tp><CdOrPrtry><Cd>CLBD</Cd></CdOrPrtry></Tp>\
             <Amt Ccy=\"EUR\">4218.39</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2026-12-18</Dt></Dt>\
             </Bal>{entries}</Stmt></BkToCstmrStmt></Document>",
            own.iban, own.name
        );
        self.file(name, xml)
    }

    /// The statement of December, on file: two clear payments, one less a
    /// cash discount, and what belongs to no invoice.
    pub fn december(&self) -> PathBuf {
        const POWER: &str = "DE75512108001245126199";
        self.statement(
            "Auszug Dezember.xml",
            &[
                (
                    "2026-12-18",
                    "739.80",
                    "Kartenwerk",
                    "",
                    "Terminal 04 / 17.12.",
                ),
                (
                    "2026-12-15",
                    "938.56",
                    "Hotel am Park GmbH",
                    "",
                    "RE-2026-0004",
                ),
                (
                    "2026-12-11",
                    "-269.18",
                    "Stadtwerke Musterstadt",
                    POWER,
                    "2026-004812 Kunde 10842",
                ),
                (
                    "2026-12-04",
                    "-2107.00",
                    "Malerbetrieb Muster",
                    "",
                    "R-2026-017 abzgl. 2 % Skonto",
                ),
                ("2026-12-01", "-950.00", "Hofhaus KG", "", "Miete Dezember"),
                (
                    "2026-12-01",
                    "-8.50",
                    "Sparkasse Musterhafen",
                    "",
                    "Kontoführung",
                ),
            ],
        )
    }

    /// The own account, with the statement of December.
    #[allow(dead_code)]
    pub fn add_bank(&self) {
        let accept = [company().iban];
        let done = self.app.import_statements(&[self.december()], &accept);
        assert_eq!(done.expect("the statement").new, 6);
    }

    /// The till's December as an export: three closings with a question, days
    /// it was shut, and a closing that is missing.
    pub fn till_export(&self) -> PathBuf {
        const KEY: &str = "Z_KASSE_ID;Z_ERSTELLUNG;Z_NR";
        let mut head = format!("{KEY};Z_BUCHUNGSTAG\r\n");
        let mut cases = format!("{KEY};GV_TYP;UST_SCHLUESSEL;Z_UMS_BRUTTO\r\n");
        let mut paid = format!("{KEY};ZAHLART_TYP;ZAHLART_NAME;Z_ZAHLART_BETRAG\r\n");
        let mut number = 411;
        for day in (1..=18).filter(|d| ![6, 13].contains(d)) {
            number += if day == 9 { 2 } else { 1 };
            let key = format!("1;2026-12-{day:02}T18:40:00+01:00;{number}");
            head += &format!("{key};2026-12-{day:02}\r\n");
            let more = day * 37 % 11 * 10;
            cases += &format!("{key};Umsatz;1;{}.00\r\n", 420 + more);
            cases += &format!("{key};Umsatz;2;160.50\r\n");
            let (mut cash, card) = (280 + more, "ECKarte;girocard");
            match day {
                16 => paid += &format!("{key};ElZahlungsdienstleister;FlexPay;60.00\r\n"),
                17 => {
                    cash -= 50;
                    cases += &format!("{key};Auszahlung;5;-50.00\r\n");
                }
                18 => cash -= 5,
                _ => {}
            }
            let card_total = if day == 16 { "240.50" } else { "300.50" };
            paid += &format!("{key};Bar;Bar;{cash}.00\r\n{key};{card};{card_total}\r\n");
        }
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in [
            ("cashpointclosing.csv", head),
            ("businesscases.csv", cases),
            ("payment.csv", paid),
        ] {
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(name, options).expect("a table");
            std::io::Write::write_all(&mut zip, text.as_bytes()).expect("write it");
        }
        let zip = zip.finish().expect("the export");
        self.file("Kasse Dezember.zip", zip.into_inner())
    }

    /// The till's December, taken in.
    #[allow(dead_code)]
    pub fn add_till(&self) {
        let read = self.app.read_closings(&[self.till_export()]);
        assert_eq!(read.expect("the closings").new, 16);
    }

    /// The closing of this number.
    #[allow(dead_code)]
    pub fn closing(&self, number: &str) -> InvoiceId {
        let all = self.app.closings(None).expect("the closings");
        let found = all.iter().find(|c| c.number == number);
        found.unwrap_or_else(|| panic!("no {number}")).id
    }

    /// The payment with this reference.
    #[allow(dead_code)]
    pub fn payment(&self, reference: &str) -> PaymentRow {
        let all = self.app.payments().expect("the payments");
        let found = all
            .into_iter()
            .find(|p| p.transaction.reference.contains(reference));
        found.unwrap_or_else(|| panic!("no {reference}"))
    }

    /// Lets invoices go out through [`Post`].
    #[allow(dead_code)]
    pub fn add_smtp(&self) {
        let account = SmtpAccount {
            server: "smtp.example.org".into(),
            username: "laden@example.org".into(),
        };
        self.app
            .set_smtp_account(&account, PASSWORD)
            .expect("set it up");
    }

    /// Invoices by mail, and one of them once more in another file. Gives
    /// back the copy.
    #[allow(dead_code)]
    pub fn take_in_twice(&self) -> InvoiceId {
        self.add_mailbox(PASSWORD);
        let again = mailed("K-2291", "18.90") + "\n";
        self.take(self.file("Rechnung K-2291.xml", again));
        let all = self.app.invoices(&Filter::default()).expect("the invoices");
        let copy = all.iter().find(|r| r.duplicate_of.is_some());
        copy.expect("a copy").id
    }

    /// A supplier's credit note for returned plants, as UBL. Gives back its
    /// number.
    #[allow(dead_code)]
    pub fn take_in_credit(&self) -> &'static str {
        let received = Received {
            seller: "Gärtnerei Grün GmbH",
            number: "G-5521",
            date: "2026-12-02",
            due: "2026-12-16",
            rate: 7,
            lines: &[("Zurückgegebene Pflanzen", "10", "5.00")],
        };
        self.take(self.file("G-5521.xml", credit_note(&received.xml())));
        received.number
    }

    /// An invoice with lines made up of others and an amount collected for a
    /// third party. Gives back its number.
    #[allow(dead_code)]
    pub fn take_in_nested(&self) -> &'static str {
        let received = Received {
            seller: "Sanitär Muster GmbH",
            number: "2026-1187",
            date: "2026-12-01",
            due: "2026-12-15",
            rate: 19,
            lines: &[
                ("Sanitär", "1", "818.04"),
                ("Demontage", "1", "335.79"),
                ("Rohrleitung DN 12 bis 25 ausbauen", "149", "1.30"),
                ("Abwasserrohr DN 100 ausbauen", "32.5", "4.372"),
                (
                    "Waschtisch einbauen, mit Befestigung und Anschluss",
                    "3",
                    "160.75",
                ),
                ("Anfahrt", "2", "35"),
            ],
        };
        let mut invoice = einvoice::read(received.xml().as_bytes())
            .expect("an invoice")
            .invoice;
        let mut lines = std::mem::take(&mut invoice.lines).into_iter();
        let mut next = || lines.next().expect("a line");
        let (mut all, mut removal) = (next(), next());
        removal.sub_lines = vec![next(), next()];
        all.sub_lines = vec![removal, next()];
        invoice.lines = vec![all, next()];
        invoice.process.specification_identifier +=
            "#conformant#urn:xeinkauf.de:kosit:extension:xrechnung_3.0";
        let net = decimal("888.04");
        let vat = decimal("168.73");
        let fee = decimal("25.00");
        invoice.third_party_payments = vec![einvoice::model::ThirdPartyPayment {
            payment_type: Some("Entsorgung".into()),
            amount: fee,
            description: Some("Entsorgungsgebühr der Gemeinde".into()),
        }];
        invoice.payment_terms =
            Some("#SKONTO#TAGE=7#PROZENT=2.00#\nOhne Abzug bis 15.12.2026".into());
        invoice.vat_breakdown[0].taxable_amount = net;
        invoice.vat_breakdown[0].tax_amount = vat;
        let totals = &mut invoice.totals;
        totals.line_net_total = Some(net);
        totals.total_without_vat = net;
        totals.vat_total = Some(vat);
        totals.total_with_vat = net + vat;
        totals.amount_due = net + vat + fee;
        let xml = einvoice::write(&invoice, einvoice::Format::UblInvoice);
        self.take(self.file("sanitaer.xml", xml));
        received.number
    }

    /// Plain PDFs of the reader's own tests, read right away.
    #[allow(dead_code)]
    pub fn take_in_pdfs(&self, names: &[&str]) {
        let from = PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docread/tests/files"
        ));
        for name in names {
            self.take(from.join(format!("{name}.pdf")));
        }
        while self.app.read_next().expect("read it") {}
    }

    pub fn issue(&self, draft: Draft) -> InvoiceId {
        let id = self.app.save_draft(&draft).expect("save the draft");
        self.app.issue(id).expect("issue the invoice")
    }

    /// Exports the first month, which closes it; what is open is set aside.
    #[allow(dead_code)]
    pub fn hand_over(&self) {
        let folder = self.folder.path().join("datev");
        std::fs::create_dir_all(&folder).expect("the export folder");
        let months = self.app.months().expect("months");
        let first = months.iter().min_by_key(|m| m.month).expect("a month");
        for row in &first.open {
            self.app.set_aside(row.id).expect("set aside");
        }
        self.app.export_datev(first.month, &folder).expect("export");
    }

    /// The tax adviser works with SKR04.
    #[allow(dead_code)]
    pub fn use_skr04(&self) {
        let mut settings = self.app.settings().expect("settings");
        settings.datev.chart = ChartId::Skr04;
        self.app.save_settings(&settings).expect("save settings");
    }

    /// A shop with a few weeks of business.
    pub fn new() -> Self {
        let demo = Demo::empty();
        let app = &demo.app;
        let mut settings = app.settings().expect("settings");
        settings.datev.consultant = Some(1001);
        settings.datev.client = Some(456);
        app.save_settings(&settings).expect("save settings");

        let cafe = customer("Café Sonnenschein", "Hauptstraße 8", "10117", "Berlin");
        let hotel = customer("Hotel am Park GmbH", "Parkallee 3", "14467", "Potsdam");
        let draft = |customer: &Customer, date: &str, lines: Vec<DraftLine>| Draft {
            customer: customer.clone(),
            date: date.parse().ok(),
            delivery_date: date.parse().ok(),
            payment_days: Some(14),
            lines,
            ..Draft::default()
        };
        demo.issue(draft(
            &cafe,
            "2026-10-12",
            vec![line("Tischgesteck", "12", "C62", "9.50", 7)],
        ));
        demo.take_in(
            "strom-oktober.xml",
            Received {
                seller: "Stadtwerke Musterstadt",
                number: "2026-003977",
                date: "2026-10-28",
                due: "2026-11-11",
                rate: 19,
                lines: &[("Strom Oktober", "1", "198.40")],
            },
        );
        let wrong = demo.issue(draft(
            &hotel,
            "2026-11-06",
            vec![line("Dekoration Empfang", "1", "LS", "480.00", 19)],
        ));
        app.cancel(wrong).expect("cancel it");
        demo.issue(Draft {
            delivery_date: None,
            period_start: "2026-11-02".parse().ok(),
            period_end: "2026-11-06".parse().ok(),
            order_reference: "HP-2026-118".into(),
            ..draft(
                &hotel,
                "2026-11-09",
                vec![
                    DraftLine {
                        description: "Gestecke für zwölf Tische\nWöchentlicher Wechsel".into(),
                        ..line(
                            "Dekoration Empfang und Frühstücksraum",
                            "1",
                            "LS",
                            "520.00",
                            19,
                        )
                    },
                    line("Schnittblumen", "40", "C62", "2.80", 7),
                    line("Aufbau vor Ort", "3.5", "HUR", "48.00", 19),
                ],
            )
        });
        demo.take_in(
            "netz.xml",
            Received {
                seller: "Telefon und Netz AG",
                number: "9000 1234 5678",
                date: "2026-11-16",
                due: "2026-11-30",
                rate: 19,
                lines: &[("Telefon und Internet November", "1", "75.55")],
            },
        );
        demo.take_in(
            "RE-88123.xml",
            Received {
                seller: "Bürobedarf Beispiel KG",
                number: "RE-88123",
                date: "2026-11-19",
                due: "2026-12-03",
                rate: 19,
                lines: &[
                    ("Kopierpapier A4, 2.500 Blatt", "4", "23.90"),
                    ("Kassenrollen 80 mm, 50 Stück", "2", "41.50"),
                    ("Etiketten", "6", "7.25"),
                ],
            },
        );
        // A sum that does not add up: a valid e-invoice with remarks.
        let sloppy = Received {
            seller: "Malerbetrieb Muster",
            number: "R-2026-017",
            date: "2026-11-23",
            due: "2026-12-07",
            rate: 19,
            lines: &[("Anstrich Verkaufsraum", "1", "1806.72")],
        };
        let sloppy = sloppy.xml().replace(
            r#"<cbc:Telephone>0800 1234567</cbc:Telephone>"#,
            r#"<cbc:Telephone>auf Anfrage</cbc:Telephone>"#,
        );
        let sloppy = sloppy.replace("<cbc:BuyerReference>Laden</cbc:BuyerReference>", "");
        demo.take(demo.file("R-2026-017.xml", sloppy));
        demo.take(demo.file("Kassenbon Großmarkt.pdf", plain_pdf()));
        demo.take_in(
            "strom-november.xml",
            Received {
                seller: "Stadtwerke Musterstadt",
                number: "2026-004812",
                date: "2026-11-28",
                due: "2026-12-12",
                rate: 19,
                lines: &[
                    ("Strom November", "1", "211.30"),
                    ("Grundpreis", "1", "14.90"),
                ],
            },
        );
        app.save_draft(&Draft {
            date: None,
            ..draft(
                &cafe,
                "2026-12-01",
                vec![
                    line("Adventskranz", "6", "C62", "34.00", 7),
                    line("Lieferung", "1", "LS", "15.00", 19),
                ],
            )
        })
        .expect("save the draft");
        for (number, day) in [
            ("RE-2026-0001", "2026-10-23"),
            ("2026-003977", "2026-11-10"),
            ("9000 1234 5678", "2026-11-27"),
            ("RE-88123", "2026-12-02"),
        ] {
            demo.pay(number, day);
        }
        demo
    }

    pub fn pay(&self, number: &str, day: &str) {
        let day = day.parse().expect("a day");
        self.app
            .set_paid(self.find(number), Some(day))
            .expect("mark it as paid");
    }

    /// A made-up mark for the head of the invoices, as a file.
    #[allow(dead_code)]
    pub fn logo(&self) -> PathBuf {
        self.file("logo.png", include_bytes!("logo.png"))
    }

    /// A draft that uses every field an invoice can do without.
    #[allow(dead_code)]
    pub fn draft_with_everything(&self) -> Uuid {
        let mut draft = self.app.drafts().expect("the drafts")[0].clone();
        draft.id = Uuid::nil();
        draft.delivery_date = None;
        draft.period_start = "2026-11-30".parse().ok();
        draft.period_end = "2026-12-04".parse().ok();
        draft.order_reference = "CS-2026-044".into();
        draft.lines[0].description =
            "Tanne und Eukalyptus, Durchmesser 40 cm\nmit vier Kerzen in Creme".into();
        self.app.save_draft(&draft).expect("save the draft")
    }

    /// Books an invoice the way the app proposes.
    #[allow(dead_code)]
    pub fn book_proposed(&self, number: &str) {
        let id = self.find(number);
        let proposal = self.app.proposal(id).expect("a proposal");
        let booking = Booking {
            date: Some(proposal.date),
            lines: proposal.lines,
            ..Booking::default()
        };
        self.app.book(id, &booking).expect("book it");
    }

    /// More than fits on the screen, and names longer than usual.
    #[allow(dead_code)]
    pub fn take_in_many(&self) {
        for i in 1..=60 {
            let number = format!("S-{i:03}");
            self.take_in(
                &format!("{number}.xml"),
                Received {
                    seller: "Obst und Gemüse Beispiel",
                    number: &number,
                    date: &format!("2026-11-{:02}", i % 28 + 1),
                    due: "2026-12-31",
                    rate: 7,
                    lines: &[("Ware", "1", "21.45")],
                },
            );
        }
        self.take_in(
            "lang.xml",
            Received {
                seller: "Erste Musterstädter Großhandelsgesellschaft für Floristikbedarf, Gartenbau und Dekoration mbH und Co. KG",
                number: LONG_NUMBER,
                date: "2026-11-29",
                due: "2026-12-29",
                rate: 19,
                lines: &[
                    (
                        "Steckschaum für Frischblumen, Ziegelform, 23 x 11 x 8 cm, Karton mit 20 Stück, Farbe grün, für Gestecke und Kränze in jeder Größe, lebensmittelecht und biologisch abbaubar",
                        "12500",
                        "1234.5678",
                    ),
                    ("Donaudampfschifffahrtsgesellschaftskapitänsmützenhalterung", "1", "0.01"),
                ],
            },
        );
    }

    pub fn take(&self, file: PathBuf) {
        self.app.import(&[file]).expect("import the file");
    }

    fn take_in(&self, name: &str, invoice: Received) {
        self.take(self.file(name, invoice.xml()));
    }

    #[allow(dead_code)]
    pub fn find(&self, number: &str) -> InvoiceId {
        let all = self.app.invoices(&Filter::default()).expect("the invoices");
        let found = all.iter().find(|r| {
            r.number.as_deref() == Some(number) || r.file_name.as_deref() == Some(number)
        });
        found.unwrap_or_else(|| panic!("no {number}")).id
    }
}
