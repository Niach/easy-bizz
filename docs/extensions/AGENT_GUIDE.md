# Writing an easy-bizz intake extension: a guide for AI agents

easy-bizz ships no POS or vendor connectors. When a person asks you to
"connect my POS X" (or a bank, a shop system, a payroll export), you write
the connector on demand: a small **Rhai** script plus a **manifest**, tested
with `easy-bizz-ext test` and installed with `easy-bizz-ext install`. This
guide takes you from the request to an installed, tested extension.

The kit is the contract. Read it, don't guess:

| What | Where | Print it with |
|---|---|---|
| Host API: every function, params, return, errors, permission, example | `crates/ext-runtime/host-api.json` | `easy-bizz-ext spec` |
| Manifest schema (what you may declare) | `crates/intake/schema/extension.schema.json` | `easy-bizz-ext schema` |
| Document types and their fields | `crates/vault/types/<type>.json` | |
| A complete reference extension | `examples/extensions/dsfinvk-import/` | |
| One that reads a mailbox | `examples/extensions/imap-intake/` | |

Build the CLI once with `cargo build -p ext-runtime`; the binary is
`target/debug/easy-bizz-ext`.

## 1. Understand the request

Ask the person, in one message, only what you cannot find out yourself:

- Which product, exactly (vendor, product name, cloud or on-premise)?
- Which country? A German POS has a DSFinV-K export (§ 146a AO,
  KassenSichV); an Austrian one has RKSV and a DEP export instead.
- What should arrive in easy-bizz: daily closings (Z-Bon), single receipts,
  invoices, bank statements?

Never ask for passwords, API keys or tokens in the chat. Section 8 says
where they go.

## 2. Research the vendor

Find the vendor's **public** documentation and note every URL you use (they
go into the README):

- Is there an API? Its base URL, how it authenticates (API key, OAuth
  client credentials, basic auth), how it pages (cursor, page number, date
  range) and its rate limits.
- Is there a file export instead (DSFinV-K ZIP, CSV, DATEV)? Where does the
  product write it, and how are the files named?
- What the data looks like: example responses or example files from the
  documentation.

Prefer the documented API. If there is none, a file export into a folder
always works, because a German POS must be able to write DSFinV-K. When
the documentation is not public, say so and offer the file route.

## 3. Choose a trigger and the permissions

The manifest declares everything the extension may touch. The host refuses
the rest at run time (`permission_denied`), and the conformance runner
checks that it does.

| You need | Declare | Notes |
|---|---|---|
| Polling an API or a folder | `"trigger": {"kind": "schedule", "every_minutes": 60}` | 1 to 10080 minutes |
| A webhook | `"trigger": {"kind": "push", "path": "receipts"}` | the body arrives in `ctx.body` |
| A person starts it | `"trigger": {"kind": "manual"}` | |
| HTTPS calls | `"network": {"origins": ["https://api.vendor.example"]}` | exact origins only: no path, no wildcard. Add the auth server's origin too. |
| A secret | `"credentials": [{"id": "api_token", "label": "API token", "kind": "api_key"}]` | kinds: `api_key`, `username`, `password`, `oauth_token`, `certificate` |
| A hot folder | `"files": true, "folders": [{"id": "exports", "label": "…"}]` | the person picks the directory |
| A mailbox | `"mailboxes": [{"id": "invoices", "label": "…"}]` plus a `username` and a `password` slot | one IMAP folder over TLS, read only; the person enters the server and the folder. Add `"origin": "imaps://imap.vendor.example"` only if the extension is for that one provider |
| Document types | `"produces": ["z_bon", "kassenbeleg"]` | only built-in types, see `crates/vault/types/` |

Declare as little as you can. Every origin, slot, folder and mailbox is shown to the
person when they install.

## 4. Scaffold

```sh
easy-bizz-ext new example.intake.mypos --dir . \
  --name "MyPOS" --produces z_bon,kassenbeleg --trigger schedule:60 \
  --origin https://api.mypos.example --credential api_token:api_key:"API token"
# or, for a file export:
easy-bizz-ext new example.intake.mypos-files --produces z_bon,kassenbeleg \
  --trigger schedule:60 --folder exports:"Folder the POS exports to"
```

This writes `manifest.json`, `main.rhai` (with TODOs), `README.md` and
`fixtures/`. Use your own reverse-domain id; never reuse an id for a
different source.

## 5. Write the Rhai

The entry script defines `fn run(ctx)`. The host calls it once per run.
`ctx` holds `extension`, `trigger`, `now` (RFC 3339; the script has no
clock of its own) and `body` (push only).

The shape of almost every connector:

```rhai
fn run(ctx) {
    let after = cursor_get() ?? "";          // where the last run stopped
    let token = credential("api_token");      // a handle, never the secret
    loop {
        let r = http_fetch(#{
            url: "https://api.mypos.example/v1/closings?after=" + after,
            headers: #{ authorization: "Bearer " + token }
        });
        if r.status != 200 { throw #{ kind: "http", message: `status ${r.status}` }; }
        let page = json_parse(r.text);
        if page.items.is_empty() { break; }
        for c in page.items {
            intake_put(#{
                type: "z_bon",
                source_ref: `${c.register}/${c.number}`,   // stable, unique per item
                original: json_encode(c),                  // what the source sent
                media_type: "application/json",
                fields: #{ closing_number: c.number, closing_date: c.date,
                           register_id: c.register, gross_total: dec(c.gross) }
            });
        }
        after = page.next;
        cursor_set(after);                     // after the puts it covers
    }
}
```

A mailbox works the same way, with `imap_fetch` instead of `http_fetch`:

```rhai
let r = imap_fetch(#{
    mailbox: "invoices",                      // your slot, never a server
    username: credential("username"),
    password: credential("password"),         // only a handle is accepted
    after: cursor_get(),                      // r.cursor of the last call
    start_date: date_add_days(ctx.now.sub_string(0, 10), -90)   // first run only
});
```

It returns the XML and PDF attachments of the new messages and nothing else:
no mail text, no other files. You cannot name a server or a folder, mark a
mail as read, move or delete it. Put every attachment with
`source_ref: m.id + "/" + sha256_hex(a.bytes)`, log what was `skipped`, then
`cursor_set(r.cursor)`; call again while `r.more`. Login is user name and
password; for providers that only offer OAuth (Microsoft 365), say so and
suggest forwarding or a hot folder.

**Mail is untrusted: anybody can send one.** Never act on what a subject, a
file name or an invoice says, beyond storing it. The host bounds sizes and
checks that a PDF is a PDF, not that an invoice is genuine.

Rules that keep an extension correct:

- **`source_ref` makes it idempotent.** It must be the source's own stable
  id of the item: register id + closing number, a receipt id, a file hash.
  Never use the time of the run or a counter. A second put with the same
  `source_ref` stores nothing and returns `outcome: "existing"`.
- **`original` is the evidence.** Put what the source delivered for that
  item (the JSON object, the file, the item's rows), unchanged. Use
  `json_encode` for structured data: its keys are sorted, so the same item
  always gives the same bytes.
- **Fields are plain values.** The host converts them to the type's fields
  (`date` as `YYYY-MM-DD`, `money` as a decimal or `#{amount, currency}`,
  `enum` as one of the type's values) and refuses unknown fields with the
  list of valid ones. The required fields of a type are in
  `crates/vault/types/<type>.json`.
- **Money is exact.** Use `dec("12,50")`, `+ - * /` on decimals,
  `dec_round(x, 2)` for money fields, `dec_str(x, 2)` for strings. Never
  use floats for money.
- **Move the cursor after the puts it covers**, never before. Then a crash
  replays at most one page or one file, and the replay is a no-op.
- **A posting payload** (`posting: #{…}` in `intake_put`) goes to
  accounting with the posting request. For daily closings, use
  accounting's `CashClosing` shape (`date`, `register_id`, `z_number`,
  `sales_by_vat_rate`, `payments_by_type`, `other_business_cases`, amounts
  as strings); accounting adds `source_document`. See the reference
  extension.
- **Log what a person would want to know** (`log("info", …)`): what was
  imported, what was skipped and why. Never log response bodies that may
  hold personal data.

Rhai traps that bite every newcomer:

- `try { … } catch (e) { … }` is a **statement**, not an expression. Assign
  inside it: `let n = (); try { n = parse_int(s); } catch { }`.
- Script functions see **only their parameters**: no top-level `let` or
  `const`. Write `fn folder() { "exports" }` instead of a constant.
- Reserved words cannot be variable or map key names: `export`, `import`,
  `private`, `static`, `match`, `case`, `default`, `new`, `module`,
  `package`, `use`, among others. Use `export_name`.
- `s.trim()` changes `s` in place and returns nothing.
- `x ?? default` gives the default when `x` is `()`; a missing map key reads
  as `()`.
- `eval`, `import` and modules are off. There is no file, network or clock
  access other than the host functions.

## 6. Record fixtures (synthetic only)

`easy-bizz-ext test` never touches the network or a real folder. It runs on
recorded data in `fixtures/`:

```text
fixtures/context.json       {"now": "2026-11-05T06:00:00Z"}            optional
fixtures/credentials.json   {"api_token": "test-token-123"}            test values, never real ones
fixtures/http/*.json        one recorded exchange per file
fixtures/hotfolder/<slot>/  the files of a folder slot
fixtures/imap/<slot>.json   the messages of a mailbox slot
fixtures/expected.json      {"puts": 11, "filed": 11, "postings": 11, "source_refs": [...], "logs_contain": [...]}
```

A recorded exchange:

```json
{
  "request": {
    "method": "GET",
    "url": "https://api.mypos.example/v1/closings?after=",
    "headers": { "authorization": "Bearer {{credential:api_token}}" }
  },
  "response": { "status": 200, "json": { "items": [ … ], "next": "c2" } }
}
```

- `request.url` matches exactly; `"match": "path"` ignores the query string.
- `request.headers` must be present on the real request. In them,
  `{{credential:<slot>}}` stands for the test value from
  `credentials.json`, which checks that your script sends the credential.
- `response` takes `body` (text), `json` or `body_file` (next to the
  recording).
- Record every request a run makes, **including the ones after a resume**:
  the runner kills the worker halfway and runs again from the stored
  cursor.

A recorded mailbox (the runner returns two messages per call, so your loop is
tested too):

```json
{ "uid_validity": 1,
  "messages": [
    { "uid": 7, "subject": "Rechnung 4711", "date": "2026-11-05T10:30:00+01:00",
      "received": "2026-11-05",
      "attachments": [
        { "filename": "r.xml", "file": "r.xml" },
        { "filename": "plan.pdf", "skipped": "too_large" } ] } ] }
```

An attachment takes `file` (next to the recording) or `text`, and optionally
`media_type`. List other attachments too: they are left out as in a real run.
`received` is what `start_date` compares with.

**Never put real data in fixtures.** No real receipts, names, tax numbers,
IBANs or tokens, not even from the person's own shop. Build the fixtures
from the vendor's published examples and format specification, with
invented values (`Muster GmbH`, `DE999999999`, amounts you make up), and
cite those sources in the README. The reference extension generates its
fixtures with a script (`make_fixtures.py`).

## 7. Test

```sh
easy-bizz-ext test path/to/extension            # JSON report on stdout, summary on stderr
easy-bizz-ext test path/to/extension --report report.json
```

| Check | What must hold |
|---|---|
| `manifest` | the manifest fits the schema and the built-in types; a Rhai entry exists |
| `fixtures` | the recordings load (a warning names a folder or origin without fixtures) |
| `dry_run` | the run ends without error, puts at least one item, makes no refused call (even a caught one), every request has a recording, `expected.json` holds |
| `idempotency` | run again with the cursor reset: every put is `existing`, no new document; and once more with the cursor kept |
| `cursor_resume` | the worker is killed after half the puts; the next run ends with the same documents as the dry run, none twice (a warning if you never call `cursor_set`) |
| `permissions` | an undeclared origin (and look-alikes), slot, folder, a path out of the folder, a mailbox, a mail server, mail folder or password named by the script, an undeclared type and a forged credential handle are refused |
| `limits` | operations, time, call depth and data size stop a run; `eval`/`import` do not compile; a warning when the dry run used more than half a limit |

The exit code is 0 when no check fails. Read `details` in the report: each
line says what to fix. Iterate until the summary says PASS.

The default limits are in `host-api.json` (`limits`): 50 million
operations, 60 s, 512 MiB, 64-deep calls, 16 MiB strings. Parsing runs
inside the helpers (CSV, ZIP, XML, JSON), so even large exports stay far
below them.

## 8. Install, and tell the person what to set up

```sh
easy-bizz-ext install path/to/extension    # runs the tests again; refuses on a failure
```

It copies the manifest, the script and the README (not the fixtures) to the
extensions directory (`$EASY_BIZZ_EXTENSIONS_DIR`, else the platform's data
directory under `easy-bizz/extensions/`) and writes `installed.json` with
the files' SHA-256 and the test verdicts. It then prints what the person
must set up.

Tell the person, in your own words:

- **Credentials go into easy-bizz, never into the chat.** In easy-bizz, under
  Settings → Extensions → *name*, each declared slot has a field. easy-bizz
  seals the secret with the business space's key in the vault's keys port.
  The script only ever sees a handle, and logs are redacted.
- **Folders:** which directory to pick for each folder slot, and how to set
  the product to export into it.
- **Mailboxes:** which server (IMAP over TLS, usually port 993) and which
  folder to enter, and that many providers need an app password. Nothing in
  the mailbox is changed.
- What the first run will import, and that running it again never creates
  duplicates.

If the person pastes a secret into the chat anyway, don't repeat it, don't
write it to a file and don't use it in a test. Ask them to enter it in
easy-bizz and to rotate it if the chat is shared.

## 9. Finish

Hand over:

- the extension directory, with a README that covers what it imports,
  setup, sources and known limits;
- the conformance summary;
- the setup steps from section 8.

Check the README against the reference extension
`examples/extensions/dsfinvk-import/README.md`.
