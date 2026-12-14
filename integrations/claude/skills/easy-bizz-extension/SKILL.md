---
name: easy-bizz-extension
description: Write, test and install an easy-bizz intake extension (a Rhai connector) on demand, e.g. when a person says "connect my POS X", "import my cash register's Z-Bons", "pull receipts from <vendor>'s API" or "pick up the DSFinV-K export from a folder". Covers researching the vendor, choosing a trigger, declaring origins, credential slots and folders, writing the Rhai against the host API, recording synthetic fixtures, passing `easy-bizz-ext test`, installing, and telling the person where credentials go (easy-bizz's keys port, never the chat).
---

# easy-bizz extension

easy-bizz ships no vendor connectors; you write them against the extension
kit. The full guide is `docs/extensions/AGENT_GUIDE.md` in the easy-bizz
repository; read it first. This is the checklist.

## Sources of truth (read, don't guess)

- `easy-bizz-ext spec`: the host API (`crates/ext-runtime/host-api.json`):
  every function, params, errors, permission, example.
- `easy-bizz-ext schema`: the manifest schema.
- `crates/vault/types/<type>.json`: the document types and their required
  fields.
- `examples/extensions/dsfinvk-import/`: a complete, passing reference;
  `examples/extensions/imap-intake/`: one that reads a mailbox.

Build the CLI with `cargo build -p ext-runtime` (binary:
`target/debug/easy-bizz-ext`).

## Steps

1. **Clarify** in one message: the exact product, the country (DE means a
   DSFinV-K export exists), what should arrive (closings, receipts,
   invoices). Never ask for secrets in chat.
2. **Research** the vendor's public docs: is there an API (base URL, auth,
   paging, rate limits) or only a file export? Note every source URL. With
   no public API, use the file export through a hot folder.
3. **Declare** the minimum in the manifest: trigger (`schedule`, `push`,
   `manual`), exact `https://` origins (with the auth server), credential
   slots, folder slots (`files: true`), mailbox slots (the person enters the mail
   server), `produces`.
4. **Scaffold**: `easy-bizz-ext new <reverse.domain.id> --produces … --trigger schedule:60 [--origin …] [--credential id:kind:label] [--folder id:label] [--mailbox id:label]`.
5. **Write `fn run(ctx)`** in Rhai:
   - `source_ref` = the source's stable id of the item (never a time or a
     counter); `original` = what the source sent (`json_encode` for data).
   - Fields are plain values; money is `dec(...)`, rounded with
     `dec_round(x, 2)`.
   - Call `cursor_set` after the puts it covers.
   - For closings, add `posting` in accounting's `CashClosing` shape.
   - Rhai traps: `try` is a statement; functions see only their params (no
     globals or consts); `export`/`import`/`private`… are reserved.
6. **Fixtures, synthetic only**, in `fixtures/`: `http/*.json` recordings
   (with `{{credential:<slot>}}` in expected headers), `hotfolder/<slot>/`
   files, `imap/<slot>.json` messages, `credentials.json` test values, `expected.json`. Record the
   requests a resumed run makes too. Never use a real shop's data or real
   tokens; build from the vendor's published examples and cite them.
7. **Test**: `easy-bizz-ext test <dir>` until the summary says PASS
   (manifest, fixtures, dry_run, idempotency, cursor_resume, permissions,
   limits). Each failing `details` line says what to fix.
8. **Install**: `easy-bizz-ext install <dir>`. It re-tests, copies the
   manifest, script and README, and prints the setup.
9. **Tell the person**:
   - enter each credential in easy-bizz under Settings → Extensions →
     *name* (sealed in the vault's keys port; the script only sees a
     handle). Never in chat; if one was pasted, ask them to rotate it.
   - pick each folder there, and point the product's export at it.
   - enter the mail server and folder of each mailbox there (an app password
     where the provider wants one; no OAuth).
   - what the first run imports, and that re-runs never duplicate.

Hand over the extension directory (with a README: what it imports, setup,
sources, limits), the conformance summary and the setup steps.
