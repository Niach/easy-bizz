# Conformance fixtures

Rebuilt from pinned sources by `tools/kosit-parity/fixtures.py` (pins in
`tools/kosit-parity/pins.env`); reference verdicts in `golden/`, made by running
the real KoSIT validator 1.6.3 (`tools/kosit-parity/regenerate.sh`).

| Suite | Files | Source | Version | Licence |
|---|---:|---|---|---|
| `kosit-testsuite/` | 86 | XRechnung test suite, `instances/` (standard, extension, technical cases CIUS + CVD; UBL + CII), <https://github.com/itplr-kosit/xrechnung-testsuite/releases/tag/v2026-08-31> (`xrechnung-3.0.2-testsuite-2026-08-31.zip`, SHA-256 `1e81ef75…`) | 2026-08-31 | Apache-2.0 |
| `xrechnung-schematron/` | 354 | The XRechnung Schematron's own test instances, `test/instances/{cii,ubl-inv,ubl-cn}`, <https://github.com/itplr-kosit/xrechnung-schematron> at tag `v2.6.0` (commit `217c6cbf8ac9a99d780cefb4f044b2c2778d4744`) | 2.6.0 | Apache-2.0 |
| `en16931-unit/` | 1140 | CEN EN 16931 rule unit tests, `test/{Invoice-unit-UBL,CreditNote-unit-UBL,cii}`: each `<test>` of a `testSet` file split into `<dir>/<file>.<n>.xml`; the test's own expectations (`success`/`error`/`warning` rule ids) in `expectations.json`. <https://github.com/ConnectingEurope/eInvoicing-EN16931> at tag `validation-1.3.16` (commit `b6c9e06a59812fb1a83585da40923b3678a649ad`) | 1.3.16 | EUPL-1.2 |
| `en16931-examples/` | 34 | CEN example invoices `cii/examples`, `ubl/examples` and the one of CEN/TC 434 in `test/testfiles`, same commit (file names with spaces or commas made safe). Left out: 29 files that look like samples of the Swedish body SFTI, see [licences](../../einvoice/tests/fixtures/README.md#licences) | 1.3.16 | EUPL-1.2 |
| `format-negative/` | 26 | Written for easy-bizz: format-layer cases (not well-formed, not XML, empty, DTD, invalid UTF-8, unknown root, schema-invalid UBL/CII with and without a matching scenario, a schema-valid CII invoice with rule errors; the encodings ISO-8859-1, ISO-8859-2, windows-1250, IBM850, UTF-16, Shift_JIS, EBCDIC IBM273 and an unknown one; UBL signatures with valid and invalid `XAdES` and XML Signature content, made-up values, no real signature; elements nested 256 and 257 deep), derived from `kosit-testsuite/standard/01.01a-*` | — | Apache-2.0 (derived) |
| `zugferd-negative/` | 739 | Derived from our own invoices below by `tools/kosit-parity/mutate.py`: elements removed, doubled, given wrong values, other VAT categories, also without what a category needs; `special/`: the variants of BT-24 and the limits of rule BR-FXEXT-S-09b. A subset of 3238 generated files that fires every rule the full set fires | ZUGFeRD 2.6 | Apache-2.0 OR MIT, as the code |
| `../../einvoice/tests/fixtures/easy-bizz/zugferd/` (suite `zugferd`) | 24 | Written for easy-bizz: valid invoices of every profile | ZUGFeRD 2.6 | Apache-2.0 OR MIT, as the code |

`xrechnung-schematron-cii` and `en16931-unit-cii` are the `cii/` directories of the
suites above.

## Modes

- `de`: the default profile of the pack, i.e. the official KoSIT configuration for
  XRechnung 3.0.2 as is (both layers, `Validator::validate`).
- `en16931-rules`: a parity harness for the CEN unit tests, which are fragments,
  not schema-valid invoices: the CEN EN 16931 stylesheets of the same
  configuration alone, the scenario chosen by root element. Ours runs the rule
  layer only (`Validator::check_rules`); KoSIT runs `tests/harness/kosit/
  scenarios-en16931.xml` with a permissive schema.
- `auto`: the profile picked by BT-24 (`Pack::auto_validator`). KoSIT runs the
  official XRechnung scenarios plus one per ZUGFeRD profile, with the official
  Factur-X schema and compiled Schematron, unmodified (`tools/kosit-parity/
  factur_x.py`); the plain EN 16931 identifier in CII goes to ZUGFeRD EN16931. It has
  no scenario for MINIMUM and BASIC WL and rejects them; ours says why.
- `factur-x-<profile>-rules`: a parity harness: the Schematron of one ZUGFeRD profile
  alone, for any CII document, whatever the schema says.

All 3238 generated files were checked on 2026-12-15, in the four modes of the suite.
The verdict is the same for every one. Five differ in detail, both sides rejecting:
three without `ExchangedDocumentContext` (KoSIT finds no scenario and checks no schema,
ours reports the schema error as well), and, with the EXTENDED rules alone, two with a
doubled exemption reason, which no ZUGFeRD schema allows (our engine stops at the type
error in the rule, KoSIT's does not need the value).

## Golden files

`golden/<suite>.<mode>.json`, per file: `accept` (KoSIT `rep:accept`),
`scenario`, `wellformed` (`val-xml`), `schema_valid` (`val-xsd`, absent when no
scenario matched) and `rules`: every fired rule id (failed asserts and successful
reports of the raw SVRL) with its Schematron flags.

`known-mismatches.json` lists the accepted differences (file → reason), all in
`format-negative/`; the parity test fails when one is missing or no longer happens. A
schema error that only our side reports, because KoSIT found no scenario and checked
no schema, counts as a difference.
