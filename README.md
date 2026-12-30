# easy-bizz

An open-source, offline desktop app for small and mid-sized businesses to
**read, check, create and archive e-invoices**: XRechnung (CII and UBL) and
ZUGFeRD/Factur-X first, more EU formats later as country packs. Invoices never
leave your computer.

> Status: early development. Nothing here is ready for real invoices yet.

## Why

In Germany every business must be able to receive e-invoices since 2025.
Sending them becomes mandatory from 1 January 2027 for businesses above
€800k turnover and from 1 January 2028 for everyone else. Only formats that
conform to EN 16931 count: XRechnung, or ZUGFeRD 2.x in the profiles BASIC,
EN16931, EXTENDED or XRECHNUNG. easy-bizz aims to be the free, private and
open-source tool for that.

## Layout

| Path | What |
|---|---|
| `crates/einvoice` | the EN 16931 invoice model, CII + UBL codecs |
| `crates/zugferd` | ZUGFeRD/Factur-X PDFs: `extract` (the embedded invoice XML of any PDF, with a bounded reader of its own) and `create` (a German invoice page as PDF/A-3b with the CII XML embedded, profile EN 16931 or XRECHNUNG) |
| `crates/einvoice-validate` | the validator: format layer (XML, syntax, XML schema) apart from business rules (official Schematron), in pure Rust |
| `crates/pack-de` | the Germany country pack: XRechnung 3.0.2 (KoSIT configuration) and ZUGFeRD 2.x BASIC, EN16931, EXTENDED (official Factur-X 1.10 schemas and Schematron), picked by the document's BT-24; legal rules data, official fixtures; 100 % parity with the KoSIT validator |
| `crates/vault` | the vault eApp core (`app.json`): document types as data (`types/*.json`, `schema/doctype.schema.json`), spaces with one content key each wrapped per ekey, documents (original + SHA-256 + stable GUID for the DATEV Beleglink), links, a hash-chained append-only event log, German retention; ports for store, keys, search, OCR (stub) and hot folder |
| `crates/intake` | intake as extensions: the manifest contract (`schema/extension.schema.json`: produced types, trigger, network origins, credential slots, folder slots, mailbox slots, sandbox), the host API one extension sees (`IntakeHost`: put idempotent on `source_ref`, cursor, origins, credentials), the shared pipeline (validate → recognise owner → inbox if unsure → posting hand-off), and the bundled e-invoice `upload` and `hotfolder` extensions |
| `crates/ext-runtime` | the extension runtime and agent authoring kit: one sandboxed Rhai worker process per run (limits on operations, call depth, data size, time, memory), the host functions over intake's `IntakeHost` (`intake_put`, cursor, `http_fetch` only to declared origins, opaque credential handles, declared hot folders, `imap_fetch` read only from the one mailbox folder a person granted, log) plus CSV/XML/JSON/ZIP/decimal/date helpers, the host API spec as data (`host-api.json`), and the `easy-bizz-ext` CLI (`new`, `test` = the conformance runner, `install`) |
| `crates/accounting` | the accounting eApp: SKR03 and SKR04 charts with BU tax keys (`charts/*.json`, cited against DATEV's official documents), postings and Buchungsstapel with period lock (GoBD), Debitoren/Kreditoren, posting proposals from e-invoices and Z-Bons, the posting hand-off behind intake (feature `intake`: Kassenbelege are linked to their Z-Bon's postings, never booked twice), the monthly close checklist, the Exponential Apps manifest (`app.json`) |
| `crates/datev` | the DATEV handover, stage 1: EXTF Buchungsstapel (v13, Beleglinks `BEDI "<GUID>"`, Generalumkehr), Debitoren/Kreditoren and Kontenbeschriftungen, the Beleg-ZIP for the DATEV XML-Schnittstelle online (`document.xml` 6.0), and a validator for DATEV-Format files and document packages; the field specs as data in `spec/`, with sources |
| `crates/docread` | plain PDFs, read on this computer: the text layer, text recognition for scans (PP-OCRv5 models in the program), what kind of document it is, suggestions for the data of an invoice with their place on the page and whether they are certain, and pages as pictures; in a worker process of its own with limits on time and memory, because the files come from strangers |
| `crates/bank` | bank statements (CAMT.053, also as ZIP) as transactions, and which open invoices a payment settles, with the reasons; no connection to a bank and nothing that could transfer money |
| `crates/fints` | accounts, balances and transactions straight from a German bank over FinTS 3, read only: signing in, approval on the phone or with a TAN, the list of banks; every message is checked before it leaves, and anything but reading is refused |
| `crates/app` | the UI-free core the desktop shell drives: a persistent workspace in one folder (vault, settings, books, all sealed; the key in the operating system's key store, plus a recovery key to write down), import of XML and PDF files through intake, invoice list and detail with the check result in plain German, plain PDFs read in the background and confirmed by a person before anything is booked, writing invoices (drafts, number sequence, ZUGFeRD with the owner's logo or XRechnung, cancellation), sending an issued invoice by e-mail through the owner's own SMTP account, postings to confirm and correct, the DATEV export of a month, backup and restore, a copy of the folder before another version changes anything in it (`vor-update/`, the last three), payments from bank statements that settle invoices once a person agrees, daily closings of a till with the questions only the owner can answer, and the optional extensions (a mailbox, a till; added by the owner, fetched on a schedule while the app is open) |
| `crates/desktop` | the gpui desktop app: bundled A2UI surfaces (`surfaces/*.a2ui`) painted through `eui-gpui` in easy-bizz's theme (`theme.json`, light and dark), German formats, navigation, and a typed action router (screen + event → handler → data update, off the UI thread). The screens (first start, invoices, invoice, new invoice, bookkeeping, a daily closing, settings, checking a plain PDF, sorting out, the PDF viewer, payments, matching a payment by hand) call the `Backend` trait (`src/backend.rs`); `src/app.rs` is the one over `crates/app` |
| `crates/updater` | how easy-bizz updates itself: asks this repository's releases and nothing else, accepts only what a release key signed, installs while the app is closed, tries the new version, and goes back to the old one if it does not start or cannot open the data (`packaging/README.md`) |
| `docs/extensions/AGENT_GUIDE.md` | how an AI agent writes, tests and installs an intake extension on demand (easy-bizz ships no vendor connectors); as a Claude Code skill in `integrations/claude/skills/easy-bizz-extension/` |
| `examples/extensions/dsfinvk-import` | reference extension, not bundled: DSFinV-K 2.3/3.0 export ZIPs from a hot folder → Z-Bons with accounting's `CashClosing` + Kassenbelege, on synthetic fixtures |
| `examples/extensions/till-closings` | optional extension, not active by default: daily closings of a till from its DSFinV-K exports, from a folder or a file; no receipts, no customer or staff data |
| `examples/extensions/imap-intake` | optional extension, not active by default: XML and PDF attachments of an IMAP mailbox → Eingangsrechnungen; IMAP over TLS with user name and (app) password, read only |
| `tools/kosit-parity` | regenerates the KoSIT reference verdicts (the only place Java is used) |
| `.exponential/ci.json` | CI: `cargo fmt`, `clippy` and tests on Linux |
| `.github/workflows/update-test.yml` | by hand: installs easy-bizz on all three systems and lets it update itself |
| `.github/workflows/parity.yml` | monthly and by hand: regenerate the KoSIT reference verdicts (Java), look for new upstream releases |

Validation keeps two things apart, as the German Federal Ministry of Finance
does in its letters on e-invoicing: a **format error** means the file is not an
e-invoice at all, while a **business-rule finding** is a warning that does not
by itself invalidate the invoice.

## Building

```sh
cargo test --workspace
```

Requires the Rust toolchain pinned in `rust-toolchain.toml` (the gpui
revision `eui-gpui` builds against needs that exact compiler).

The desktop shell links gpui and needs the X11/Wayland development libraries
on Linux (Debian/Ubuntu: `libxkbcommon-dev libxkbcommon-x11-dev
libwayland-dev libxcb1-dev libvulkan-dev libfontconfig1-dev`). CI checks it in
its own job; the core crates build without them:

```sh
cargo test --workspace --exclude easy-bizz-desktop   # core crates only
cargo run -p easy-bizz-desktop                       # opens the window
```

### Installers

`packaging/` builds the AppImage and the `.deb` for Linux, the installer for
Windows and the `.dmg` for macOS: see [packaging/README.md](packaging/README.md).

### Screenshots

Every screen can be drawn to a PNG with demo data. Nothing opens on your
desktop: the window is drawn off screen, so this also works without a display.
It needs a Vulkan driver (Mesa's software driver is enough) and is tested on
Linux only.

```sh
# all screens, light and dark, into target/screenshots
cargo run -p easy-bizz-desktop --example screenshot

# one view
cargo run -p easy-bizz-desktop --example screenshot -- \
  --view rechnungen-leer --theme dark --size 960x600 --out shots
```

| Option | Values | Default |
|---|---|---|
| `--view` | a screen in one state, such as `rechnungen` or `rechnungen-leer`; `--view liste` names them all | all |
| `--theme` | `light`, `dark` | both |
| `--size` | width x height | `1200x800` |
| `--out` | a folder, or a `.png` file for a single picture | `target/screenshots` |

The demo data lives in `crates/desktop/examples/screenshot/demo.rs` and is not
part of the app.

### Bundled assets

Sources and licences of the fonts and icons in `crates/desktop/assets` are
listed in [its README](crates/desktop/assets/README.md).

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. The repository and the app also contain data under other
licences, above all the official validation artefacts in `crates/pack-de`
(EUPL-1.2 and the OASIS, UN/CEFACT and W3C notices); see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

easy-bizz is not affiliated with DATEV eG. DATEV is a trademark of DATEV eG.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.
