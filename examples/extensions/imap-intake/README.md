# E-Mail-Postfach (IMAP)

`easybizz.intake.imap` fetches invoices from the attachments of a mailbox:
every XML and PDF attachment of a new mail becomes an `eingangsrechnung`.
It is **optional**: not bundled, not active until a person installs it and
enters their mail server.

## What it does

- Every 30 minutes it asks one folder of one mailbox for messages newer than
  its cursor. The first run looks back 90 days.
- XML invoices are validated like any other intake. Valid ones for a known
  business are filed; the rest waits in the inbox. XML that is not an
  invoice (a mail server's report, for example) is not stored, only logged.
- PDFs are stored unchanged. One without readable invoice data waits in the
  inbox for a person to complete.
- **The mailbox is never changed.** The folder is opened read only
  (`EXAMINE`) and read with `BODY.PEEK`: mails stay unread, nothing is moved
  or deleted. The text of the mails and other attachments are not downloaded.
- `source_ref` is `<account>/<UIDVALIDITY>/<UID>/<SHA-256 of the attachment,
  32 digits>`; the account part stands for server, folder and user. A mail is
  imported once, however often a run repeats.
- What cannot be imported (too large, damaged, not what its name says) is
  logged as a warning with the mail's subject and date.

## Set up (for the person)

- **Mail server and folder** (`invoices`): the IMAP server of the mail
  provider, e.g. `imap.example.org`, and the folder, e.g. `INBOX`. A folder
  only for invoices is best: every PDF in it is imported. Only IMAP over TLS
  (usually port 993) works.
- **User name** (`username`): usually the mail address.
- **Password** (`password`): many providers require an app password, which
  the person creates in their mail account.

**Not supported: signing in with OAuth.** Microsoft 365 and Outlook.com
accept nothing else. Google accepts an app password if the account has
two-step verification and its administrator allows it. Whoever cannot use an
app password can forward invoices to another mailbox, or save them into a hot
folder.

## What the app does to install it

1. Show the manifest (name, description, what it reads, its slots) and ask.
   An extension that declares both a mailbox and `network.origins` can send
   what it reads, and its credentials, to those origins: show the two
   together. This one declares no origin.
   `Package::load` reads the directory; `conformance::test` and
   `package::install` install it as for every extension.
2. `Intake::install(manifest, space)`.
3. Ask for the two credentials (`Intake::set_credential`) and the mailbox:
   `MailboxGrant::new(server, folder)` takes what the person typed and says
   what is wrong with it; `Intake::set_mailbox(id, "invoices", grant)` stores
   it. Keep the grant with the app's settings and set it again at start (it
   is checked again). `Intake::clear_mailbox` takes it back.
4. Run with `HostSide::new(…).with_mail(&mut NetMail::default())`. Without
   `with_mail` no extension reaches a mail server.
5. Show `missing_mailbox`, `missing_credential` and `imap` errors next to the
   extension; their messages are meant for the person. One run right after
   setup serves as the connection test.

## Why an extension cannot widen its access

The script names a slot, never a server or a folder: `imap_fetch` refuses any
other key. The grant is one exact server and one folder, it lives on the
host's side, and no host function reaches `set_mailbox`. If a manifest names
a server (`mailboxes[].origin`), that only limits what the person can grant;
an update that names another server loses the grant until the person decides
again. The password is a handle, and only a handle of a `password` slot is
accepted.

## Test

```sh
easy-bizz-ext test examples/extensions/imap-intake
crates/ext-runtime/tests/dovecot.sh    # optional: the client against a real Dovecot (docker);
                                      # --app: also the desktop app, from setting up to fetching again
```

The fixtures are **synthetic**. `rechnung-2026-101.xml` and
`rechnung-2026-102.xml` are derived from `01.01a-INVOICE_uncefact.xml` of the
[XRechnung test suite](https://github.com/itplr-kosit/xrechnung-testsuite)
(KoSIT, Apache-2.0) with another number, buyer, seller and contact address;
the PDF was written for this test.

## Known limits

- One folder of one mailbox. Copy the extension under another id for a second
  one.
- If the server renumbers the folder (a new UIDVALIDITY, e.g. after a move to
  another provider) or a mail is moved out and back, its attachments arrive
  again. An invoice whose file is already in the vault then waits in the
  inbox instead of being booked twice.
- Limits per mail: 40 MiB, 50 attachments, 16 MiB per attachment.
- Encrypted mails, ZIP attachments and links to a download are not read.

## Sources

[RFC 3501](https://www.rfc-editor.org/rfc/rfc3501) (IMAP4rev1),
[RFC 8314](https://www.rfc-editor.org/rfc/rfc8314) (implicit TLS for mail
access), [RFC 4616](https://www.rfc-editor.org/rfc/rfc4616) (SASL PLAIN).
