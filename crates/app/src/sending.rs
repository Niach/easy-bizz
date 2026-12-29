//! Sending issued invoices by mail, from the owner's own account.
//!
//! Off until the owner enters an SMTP account; its password lies sealed in
//! the vault. The connection is always encrypted: TLS from the first byte
//! (port 465), or STARTTLS as a must on port 587.
//!
//! A mail server takes its time, so sending does not hold the workspace:
//! [`Workspace::send_job`] takes what it needs, [`SendJob::run`] sends, and
//! [`Workspace::sent`] notes it.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
use lettre::{Address, Message, SmtpTransport, Transport};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, FieldProblem, Result};
use crate::settings::is_email;
use crate::view::{Direction, InvoiceId};
use crate::workspace::{Workspace, direction};

/// Where the password lies in the vault.
const PASSWORD: &str = "easybizz.send.smtp/password";
/// TLS from the first byte.
const TLS_PORT: u16 = 465;
/// Plain at first, then STARTTLS.
const STARTTLS_PORT: u16 = 587;
/// For one step of the conversation.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The account invoices are sent from, without its password.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmtpAccount {
    /// `smtp.example.org`, with a port only if it is not 465.
    pub server: String,
    /// Usually the mail address.
    pub username: String,
}

impl SmtpAccount {
    fn host_port(&self) -> Option<(&str, u16)> {
        let (host, port) = match self.server.split_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (self.server.as_str(), TLS_PORT),
        };
        let known = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'.';
        let good = !host.is_empty()
            && host.bytes().all(known)
            && host.split('.').all(|label| !label.is_empty());
        // Port 25 is for servers among themselves.
        (good && port != 0 && port != 25).then_some((host, port))
    }
}

/// What the owner writes around an invoice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Letter {
    /// The address, or several separated by commas.
    pub to: String,
    /// The subject.
    pub subject: String,
    /// The text.
    pub text: String,
}

/// An invoice went out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// When the server took it.
    pub at: DateTime<Utc>,
    /// The addresses.
    pub to: String,
}

/// The way to a mail server.
pub trait Outbox: Send + Sync {
    /// Signs in and sends nothing.
    fn check(&self, account: &SmtpAccount, password: &str) -> Result<()>;
    /// Hands a mail to the server.
    fn send(&self, account: &SmtpAccount, password: &str, mail: &Message) -> Result<()>;
}

/// SMTP over TLS, against the Mozilla root store.
#[derive(Debug, Default, Clone)]
pub struct NetOutbox {
    root: Option<Certificate>,
}

impl NetOutbox {
    /// Trusts one more certificate authority (PEM), for a server of one's
    /// own.
    pub fn with_root(pem: &[u8]) -> Result<Self> {
        let root = Certificate::from_pem(pem).map_err(|e| Error::Refused(e.to_string()))?;
        Ok(Self { root: Some(root) })
    }

    fn transport(&self, account: &SmtpAccount, password: &str) -> Result<SmtpTransport> {
        let (host, port) = account.host_port().ok_or_else(no_account)?;
        let mut tls = TlsParameters::builder(host.to_owned());
        if let Some(root) = &self.root {
            tls = tls.add_root_certificate(root.clone());
        }
        let tls = tls.build().map_err(|e| failed(&e, false))?;
        // Never `Tls::Opportunistic`: it would go on without encryption.
        let tls = if port == STARTTLS_PORT {
            Tls::Required(tls)
        } else {
            Tls::Wrapper(tls)
        };
        let login = Credentials::new(account.username.clone(), password.to_owned());
        // "dangerous" is the builder without TLS; it is set right here.
        Ok(SmtpTransport::builder_dangerous(host)
            .port(port)
            .tls(tls)
            .credentials(login)
            .timeout(Some(TIMEOUT))
            .build())
    }
}

impl Outbox for NetOutbox {
    fn check(&self, account: &SmtpAccount, password: &str) -> Result<()> {
        match self.transport(account, password)?.test_connection() {
            Ok(true) => Ok(()),
            Ok(false) => Err(Error::Refused("Der Server ist nicht bereit.".into())),
            Err(e) => Err(failed(&e, false)),
        }
    }

    fn send(&self, account: &SmtpAccount, password: &str, mail: &Message) -> Result<()> {
        let sent = self.transport(account, password)?.send(mail);
        sent.map(|_| ()).map_err(|e| failed(&e, true))
    }
}

/// A refusal of the server in German, with its own words.
fn failed(e: &lettre::transport::smtp::Error, sending: bool) -> Error {
    let code = e.status().map(|c| c.to_string());
    let text = match code.as_deref() {
        Some("530" | "534" | "535" | "538") => {
            "Die Anmeldung wurde abgelehnt. Bitte Benutzername und Passwort prüfen. Viele Anbieter verlangen ein App-Passwort."
        }
        Some("550" | "551" | "553") => {
            "Der Server hat die Adresse abgelehnt. Bitte die E-Mail-Adresse prüfen."
        }
        Some("552") => "Die E-Mail ist dem Server zu groß.",
        Some(c) if c.starts_with('4') => {
            "Der Server nimmt die E-Mail gerade nicht an. Bitte später noch einmal versuchen."
        }
        Some(_) => "Der Server hat die E-Mail abgelehnt.",
        None if e.is_tls() => {
            "Die Verbindung lässt sich nicht verschlüsseln. Bitte den Namen des Servers prüfen."
        }
        None if e.is_timeout() && sending => {
            "Der Server antwortet nicht. Vielleicht ist die E-Mail trotzdem angekommen."
        }
        None if e.is_timeout() => "Der Server antwortet nicht. Bitte später noch einmal versuchen.",
        None => {
            "Der Server ist nicht erreichbar. Bitte seinen Namen und die Internetverbindung prüfen."
        }
    };
    Error::Mail {
        text: text.into(),
        original: e.to_string(),
    }
}

fn no_account() -> Error {
    Error::Refused("Der E-Mail-Versand ist noch nicht eingerichtet.".into())
}

fn server_problem(typed: &str) -> &'static str {
    if typed.is_empty() {
        "Der Server fehlt."
    } else if typed.contains('@') {
        "Das ist eine E-Mail-Adresse. Gefragt ist der Server, zum Beispiel smtp.example.org."
    } else if typed.ends_with(":25") {
        "Über Port 25 lässt sich nicht verschlüsselt senden. Bitte Port 465 oder 587 verwenden."
    } else {
        "Bitte den SMTP-Server Ihres Anbieters angeben, zum Beispiel smtp.example.org."
    }
}

/// One mail, ready to go. `Debug` leaves the password out.
pub struct SendJob {
    /// The data folder it belongs to.
    folder: PathBuf,
    invoice: InvoiceId,
    account: SmtpAccount,
    password: String,
    to: String,
    mail: Message,
}

impl fmt::Debug for SendJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendJob")
            .field("invoice", &self.invoice)
            .field("account", &self.account)
            .field("to", &self.to)
            .finish_non_exhaustive()
    }
}

impl SendJob {
    /// Sends it.
    pub fn run(&self, outbox: &dyn Outbox) -> Result<Sent> {
        outbox.send(&self.account, &self.password, &self.mail)?;
        Ok(Sent {
            at: Utc::now(),
            to: self.to.clone(),
        })
    }
}

/// The addresses of a line, or what is wrong with it.
fn addresses(typed: &str) -> std::result::Result<Vec<Address>, &'static str> {
    let all: Vec<&str> = typed
        .split([',', ';'])
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .collect();
    if all.is_empty() {
        return Err("Die E-Mail-Adresse fehlt.");
    }
    all.iter()
        .map(|a| a.parse().ok().filter(|_| is_email(a)))
        .collect::<Option<_>>()
        .ok_or("Die E-Mail-Adresse ist nicht richtig.")
}

impl Workspace {
    /// The account invoices are sent from.
    #[must_use]
    pub fn smtp_account(&self) -> Option<&SmtpAccount> {
        self.desk.smtp.as_ref()
    }

    /// An account as typed, checked and with its password: an empty one means
    /// the stored one, as long as it goes to the same account. Nothing is
    /// stored yet, so the caller can try it first.
    pub fn complete_smtp_account(
        &self,
        typed: &SmtpAccount,
        password: &str,
    ) -> Result<(SmtpAccount, String)> {
        let account = SmtpAccount {
            server: typed.server.trim().to_ascii_lowercase(),
            username: typed.username.trim().to_owned(),
        };
        let mut problems = Vec::new();
        if account.host_port().is_none() {
            problems.push(FieldProblem::new("server", server_problem(&account.server)));
        }
        if account.username.is_empty() {
            problems.push(FieldProblem::new("username", "Der Benutzername fehlt."));
        } else if self.sender(&account).is_none() {
            problems.push(FieldProblem::new(
                "username",
                "Das ist keine E-Mail-Adresse, und bei Ihrer Firma ist keine eingetragen.",
            ));
        }
        let password = match password {
            "" if self.desk.smtp.as_ref() == Some(&account) => self.smtp_password()?,
            typed => Some(typed.to_owned()).filter(|p| !p.is_empty()),
        };
        if password.is_none() {
            problems.push(FieldProblem::new("password", "Das Passwort fehlt."));
        }
        match password {
            Some(password) if problems.is_empty() => Ok((account, password)),
            _ => Err(Error::Invalid(problems)),
        }
    }

    /// Stores an account that works.
    pub fn set_smtp_account(&mut self, account: &SmtpAccount, password: &str) -> Result<()> {
        // Without an account in between: a crash halfway must not leave the
        // old server with the new password.
        self.desk.smtp = None;
        self.save()?;
        let space = self.space;
        self.intake
            .vault_mut()
            .set_secret(space, PASSWORD, password.as_bytes())?;
        self.desk.smtp = Some(account.clone());
        self.save()
    }

    /// Forgets the account and its password.
    pub fn remove_smtp_account(&mut self) -> Result<()> {
        self.desk.smtp = None;
        self.save()?;
        let space = self.space;
        Ok(self.intake.vault_mut().set_secret(space, PASSWORD, b"")?)
    }

    fn smtp_password(&self) -> Result<Option<String>> {
        let secret = self.vault().secret(self.space, PASSWORD)?;
        Ok(secret
            .and_then(|s| String::from_utf8(s).ok())
            .filter(|s| !s.is_empty()))
    }

    /// The address mails come from: the account's own, since servers refuse
    /// others.
    fn sender(&self, account: &SmtpAccount) -> Option<Address> {
        [&account.username, &self.settings.company.email]
            .into_iter()
            .find_map(|a| a.parse().ok().filter(|_| is_email(a)))
    }

    /// The last known address of an invoice's customer.
    pub fn customer_email(&self, id: InvoiceId) -> Result<Option<String>> {
        if let Some(sent) = self.desk.sent.get(&id) {
            return Ok(Some(sent.to.clone()));
        }
        let detail = self.invoice(id)?;
        let on_invoice = detail.content.and_then(|c| c.buyer.email);
        let known = || {
            let name = detail.row.partner.as_deref()?;
            let customer = self.desk.customers.iter().find(|c| c.name == name)?;
            Some(customer.email.clone()).filter(|e| !e.is_empty())
        };
        Ok(on_invoice.or_else(known))
    }

    /// When and to whom an invoice was sent last.
    #[must_use]
    pub fn last_sent(&self, id: InvoiceId) -> Option<&Sent> {
        self.desk.sent.get(&id)
    }

    /// The mail that carries an issued invoice, its archived file unchanged.
    pub fn send_job(&self, id: InvoiceId, letter: &Letter) -> Result<SendJob> {
        if direction(self.document(id)?) != Some(Direction::Outgoing) {
            return Err(Error::Refused(
                "Nur eigene Rechnungen können gesendet werden.".into(),
            ));
        }
        // It would ask for money nobody owes any more.
        if self.cancelled_by(id).is_some() {
            return Err(Error::Refused(
                "Diese Rechnung ist storniert. Bitte senden Sie die Stornorechnung.".into(),
            ));
        }
        let account = self.desk.smtp.clone().ok_or_else(no_account)?;
        let password = self.smtp_password()?.ok_or_else(no_account)?;
        let from = self.sender(&account).ok_or_else(no_account)?;
        let mut problems = Vec::new();
        let to = addresses(&letter.to).unwrap_or_else(|message| {
            problems.push(FieldProblem::new("to", message));
            Vec::new()
        });
        let subject = letter.subject.trim();
        if subject.is_empty() {
            problems.push(FieldProblem::new("subject", "Der Betreff fehlt."));
        }
        if !problems.is_empty() {
            return Err(Error::Invalid(problems));
        }
        let company = &self.settings.company;
        let named = |address: Address| Mailbox::new(Some(company.name.clone()), address);
        let mut mail = Message::builder()
            .message_id(Some(format!("<{}@{}>", Uuid::new_v4(), from.domain())))
            .from(named(from.clone()))
            .subject(subject);
        // Answers go to the shop's address, if that is another one.
        if let Ok(reply) = company.email.parse::<Address>()
            && reply != from
        {
            mail = mail.reply_to(named(reply));
        }
        for address in &to {
            mail = mail.to(Mailbox::new(None, address.clone()));
        }
        let detail = self.invoice(id)?;
        let refused = |e: &dyn fmt::Display| Error::Mail {
            text: "Die E-Mail lässt sich nicht schreiben.".into(),
            original: e.to_string(),
        };
        let kind = ContentType::parse(&detail.file.media_type).map_err(|e| refused(&e))?;
        let file = Attachment::new(detail.file.name).body(self.original(id)?, kind);
        let text = SinglePart::plain(letter.text.trim().to_owned());
        let mail = mail
            .multipart(MultiPart::mixed().singlepart(text).singlepart(file))
            .map_err(|e| refused(&e))?;
        let to: Vec<String> = to.iter().map(ToString::to_string).collect();
        Ok(SendJob {
            folder: self.dir.clone(),
            invoice: id,
            account,
            password,
            to: to.join(", "),
            mail,
        })
    }

    /// Notes that an invoice went out, unless other data is open by now. A
    /// customer without an address gets this one.
    pub fn sent(&mut self, job: &SendJob, sent: Sent) -> Result<()> {
        if self.dir != job.folder {
            return Ok(());
        }
        let partner = self.invoice(job.invoice)?.row.partner;
        let customer = self.desk.customers.iter_mut();
        if let Some(c) = customer
            .filter(|c| c.email.is_empty())
            .find(|c| Some(&c.name) == partner.as_ref())
            && is_email(&sent.to)
        {
            c.email.clone_from(&sent.to);
        }
        self.desk.sent.insert(job.invoice, sent);
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_read_and_never_unencrypted() {
        let at = |server: &str| SmtpAccount {
            server: server.into(),
            username: String::new(),
        };
        assert_eq!(
            at("smtp.example.org").host_port(),
            Some(("smtp.example.org", 465))
        );
        assert_eq!(at("mail.a.de:587").host_port(), Some(("mail.a.de", 587)));
        for bad in ["", "a.de:25", "a.de:x", "a@b.de", "a..de", "https://a.de"] {
            assert_eq!(at(bad).host_port(), None, "{bad}");
        }
    }

    #[test]
    fn several_addresses_and_wrong_ones() {
        assert_eq!(addresses("a@b.de; c@d.de,").unwrap().len(), 2);
        assert_eq!(addresses(" "), Err("Die E-Mail-Adresse fehlt."));
        assert!(addresses("a@b.de, nur text").is_err());
        assert!(addresses("a@b.de\r\nBcc: c@d.de").is_err());
    }
}
