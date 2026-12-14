# Test fixtures

Official e-invoice samples, vendored unchanged (only the directory layout
differs) for the round-trip, coverage and cross-syntax tests in `../`.
They are test data only and are not compiled into the crate.

| Directory | Files | Source | Version | Licence |
|---|---|---|---|---|
| `kosit-xrechnung-testsuite/` | 86 (CII 43, UBL 43) | <https://github.com/itplr-kosit/xrechnung-testsuite>, `src/test/business-cases/{standard,extension}` and `src/test/technical-cases/{cius,cvd}` | release 2026-08-31 (XRechnung 3.0), commit `1ce1dafffd035e5ce59a7ab0d3bf44ac14af16c9` | Apache-2.0 (`kosit-xrechnung-testsuite/LICENSE`) |
| `ferd-zugferd-2.5/` | 61 CII | FeRD's ZUGFeRD 2.5 example invoices (profiles MINIMUM, BASIC WL, BASIC, EN 16931, EXTENDED, XRECHNUNG), as redistributed in mustangproject at `library/src/test/resources/ZF252_Beispiele` (<https://github.com/ZUGFeRD/mustangproject>) | mustangproject commit `0abf1abf24934d327ffa0366f4ec334a0a84883b` (2026-12-01) | Redistributed by mustangproject under Apache-2.0 (`ferd-zugferd-2.5/LICENSE-mustangproject`); the samples originate from FeRD (Forum elektronische Rechnung Deutschland), which publishes the ZUGFeRD package free of charge. Only the XML files are vendored (no PDFs). |
| `mustang-peppol/` | 7 UBL | mustangproject's own generated Peppol BIS 3.0 invoices, `library/src/test/resources/testout-*.ubl.xml` | mustangproject commit `0abf1abf24934d327ffa0366f4ec334a0a84883b` | Apache-2.0 (`mustang-peppol/LICENSE`) |

Directory mapping for `ferd-zugferd-2.5/`: `0. MINIMUM` → `minimum`,
`1. BASIC WL` → `basic-wl`, `2. BASIC` → `basic`, `3. EN16931` →
`en16931`, `4. EXTENDED` → `extended`, `5. XRECHNUNG` → `xrechnung`.

Not vendored, and why:

- Peppol BIS Billing 3.0 examples (<https://github.com/OpenPEPPOL/peppol-bis-invoice-3>)
  and the CEN/TC 434 examples (EUPL-1.2): no licence file, or a copyleft
  licence. UBL CreditNote is therefore covered by writing every UBL fixture
  as a CreditNote and reading it back (`ubl_invoices_round_trip_as_credit_notes`).
- ZUGFeRD 1.0 samples: the syntax (`CrossIndustryDocument`) is rejected as
  `FormatError::UnsupportedSyntax`.

## Checking written XML against the XSDs

No pure-Rust XSD validator is mature enough for the default test run, so
the schema check is manual:

```sh
EINVOICE_DUMP_DIR=/tmp/einvoice-out cargo test -p einvoice --test fixtures -- --ignored
```

writes every fixture back (UBL Invoices also as CreditNotes). Validate the
output with any XSD validator (e.g. libxml2): CII against the ZUGFeRD 2.5
schemas (EXTENDED, or MINIMUM / BASIC WL for those profiles), UBL against
the OASIS UBL 2.1 `maindoc` schemas. On 2026-12-02 all 206 written
documents were schema-valid.
