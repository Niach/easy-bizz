# Accounting fixtures

| File | What |
|---|---|
| `z-bons-2026-11.json` | A **synthetic** month of Z-Bons (`CashClosing`), November 2026, one register `KASSE-01`, Mon–Sat, Z 413–436. No real shop data: amounts come from a fixed pseudo-random sequence. Deliberate gaps: no closing on Sat 14 Nov (a missing cash day); a stored-value card payment on 20 Nov (review); Geldtransit of 500.00 on Saturdays, a Privatentnahme of 50.00 on 11 Nov. |
| `golden/invoice-incoming-01.01a.json` | The proposal for `crates/pack-de/fixtures/kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml` (CII, 7 %) as an **incoming** invoice with a supplier rule: Kreditor 70000 an Wareneingang 7 % (3300, AV, no BU key). |
| `golden/invoice-outgoing-01.05a.json` | The proposal for `…/01.05a-INVOICE_ubl.xml` (UBL, 19 %) as an **outgoing** invoice: Debitor 10000 an Erlöse 19 % (8400, AM, no BU key). |
| `golden/invoice-incoming-03.01a-review.json` | `…/03.01a-INVOICE_uncefact.xml` (CII, 19 % + 7 %, prepayments) as an incoming invoice without a supplier rule: review (unknown supplier, prepaid amount) with a two-line draft, one per VAT rate. |
| `golden/z-bons-2026-11.json` | The outcomes for every closing of the month. |

Vault GUIDs are UUID v5 of the fixture name (`tests/common/mod.rs`). Regenerate
the golden files with `UPDATE_GOLDEN=1 cargo test -p accounting` and review the
diff.
