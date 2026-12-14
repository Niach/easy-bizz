# DSFinV-K export import (reference extension)

`example.intake.dsfinvk` imports the DSFinV-K export ZIPs a German POS writes
into a folder. It is a **reference, not bundled with easy-bizz**. It was
written only against the extension kit (`easy-bizz-ext spec`,
`docs/extensions/AGENT_GUIDE.md`), to show that an agent can write such a
connector on demand.

## What it imports

From every `*.zip` in the folder slot `exports`, oldest first:

| DSFinV-K table (file) | Becomes |
|---|---|
| `Stamm_Abschluss` (`cashpointclosing.csv`), one row per daily closing | a **`z_bon`**, `source_ref` = `<Z_KASSE_ID>/<Z_NR>`. Fields: closing number and date, register, gross takings, cash and card totals, DSFinV-K version. |
| `Z_GV_Typ` (`businesscases.csv`) and `Z_Zahlart` (`payment.csv`) of that closing | the z_bon's **posting payload** in accounting's `CashClosing` shape: `sales_by_vat_rate` (GV_TYP `Umsatz` by UST_SCHLUESSEL), `payments_by_type` (ZAHLART_TYP, ZAHLART_NAME), `other_business_cases` (Privatentnahme, Geldtransit, …). Accounting adds `source_document`. |
| `Bonkopf` (`transactions.csv`) with `Bonkopf_Zahlarten` (`datapayment.csv`) and `TSE_Transaktionen` (`transactions_tse.csv`) | a **`kassenbeleg`** per receipt of BON_TYP `Beleg`, `source_ref` = `<Z_KASSE_ID>/<Z_NR>/<BON_ID>`, with its TSE transaction number and signature, and a posting payload `{register_id, z_number}` naming its closing. Other BON_TYPs (AVTraining, AVBelegabbruch, …) are skipped and logged. |

Each document's original is the export's own rows for that closing or
receipt, as JSON, plus the export's file name and SHA-256.

The version comes from the closing table's header: 3.0 has `W_IDNR` and has
dropped `Z_START_ID`/`Z_ENDE_ID`. Everything else is 2.3; 2.4 has the same
content as 2.3. Amounts use the decimal comma (`DecimalSymbol ,`,
`DigitGroupingSymbol .`). Payment types match case-insensitively.

The cursor is `<modified>|<file name>` of the last export done. A crash
mid-export replays that export, and the replay is a no-op because every put
is idempotent on its `source_ref`.

## Set up (for the person)

- **Folder** "Folder your POS writes its DSFinV-K exports (ZIP) to"
  (`exports`): pick it in easy-bizz, Settings → Extensions → DSFinV-K export
  (hot folder). Then set the POS to export DSFinV-K into it (daily or
  monthly; any file name).
- No credentials, no network.

## Test

```sh
easy-bizz-ext test examples/extensions/dsfinvk-import
python3 -I examples/extensions/dsfinvk-import/make_fixtures.py   # rebuilds the fixture ZIPs
```

The fixtures are **synthetic**: a fictional "Muster Moden GmbH", register
`KASSE-01`, closings Z 413–415 (2–4 Nov 2026), eight receipts and one
training receipt. One export is in 2.3 layout, one in 3.0 layout. They
contain only the tables the import reads, plus `vat.csv` and `index.xml`.
A real export has all of the tables, and from 3.0 on it must ship the
GDPdU DTD. `make_fixtures.py` writes them deterministically.

## Known limits

- `Z_NR` is a string everywhere (`z_bon.closing_number`,
  `CashClosing.z_number`): DSFinV-K 3.0 makes it alphanumeric.
- Receipts are archived as single records. Accounting books the day from
  the Z-Bon's `CashClosing`. A receipt (booking `cash_receipt`) gets no
  postings of its own: accounting links it `part_of` its closing and
  `booked_as` the closing's postings.
- The export ZIP itself is not stored; each document keeps its rows and the
  ZIP's SHA-256.
- Storno, Bonpos (line items) and the Stammdaten tables beyond the closing
  are not read.

## Sources

The public DSFinV-K specification of the Bundeszentralamt für Steuern
(BZSt): table and column names and order, the CSV format, and the values of
GV_TYP, ZAHLART_TYP, BON_TYP and UST_SCHLUESSEL.

- BZSt, *Digitale Schnittstelle der Finanzverwaltung für Kassensysteme
  (DSFinV-K)*:
  <https://www.bzst.de/DE/Unternehmen/Aussenpruefungen/DigitaleSchnittstelleFinV/digitaleschnittstellefinv_node.html>.
  BZSt states that 2.4 changes 2.3 only editorially.
- DSFinV-K 2.4 package, with `index.xml`, the specification (Anhang B–E,
  Tz. 4.1: only `Beleg` is aggregated into the closing) and Anlage 2 (VAT
  keys):
  <https://www.bzst.de/SharedDocs/Downloads/DE/Aussenpruefung/dsfinv_k_v_2_4.zip?__blob=publicationFile&v=19>
- DSFinV-K 3.0 package, with `index.xml`, Anlage 1 (changes against 2.x:
  `Z_NR` alphanumeric, `W_IDNR`, `ABRECHNUNGSKREIS`, `KUNDE_W_IDNR`, removed
  `Z_START_ID`/`Z_ENDE_ID`) and the sample workbook (`TAXONOMIE_VERSION`
  `3.0.0`):
  <https://www.bzst.de/SharedDocs/Downloads/DE/Aussenpruefung/dsfinv_k_3_0.zip?__blob=publicationFile&v=1>
- DSFinV-K 2.3, English translation (not binding):
  <https://www.bzst.de/SharedDocs/Downloads/DE/Aussenpruefung/dsfinv_k_v_2_3_eng_version.zip?__blob=publicationFile&v=3>

Not verified: the exact `TAXONOMIE_VERSION` that 2.x exporters write. The
fixture uses `2.3`, and the import does not depend on it.
