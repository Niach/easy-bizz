# einvoice-validate

Two-layer e-invoice validation for easy-bizz. Works on XML bytes; does not depend
on the invoice model (`crates/einvoice`). The rules and schemas come from a
country pack (`crates/pack-de`), as data.

```rust
let validator = einvoice_validate::Validator::new(&profile_source)?; // once
let report = validator.validate(&xml_bytes);                         // per document
```

## The report

```text
Report {
  verdict:  valid | rule-errors | not-covered | not-an-e-invoice | undetermined
  format:   { ok, syntax: cii | ubl-invoice | ubl-credit-note, errors: [FormatError] }
  rules:    { status: passed | failed | not-run | no-scenario | error,
              scenario, detail, findings: [Finding] }
  profile:  { id, title, version }
  versions: { validator, engine, artefacts: [{ name, version, licence, source }] }
}
FormatError { kind: encoding | not-well-formed | unknown-syntax | unsupported-syntax
                    | schema | excluded-profile | unsupported,
              message, line, column, element, code }
Finding     { rule_id, severity: fatal | error | warning | information  (the Schematron flag),
              flag, level: error | warning | information  (in the profile, after KoSIT customLevel),
              message, location (XPath), test, kind: failed-assert | successful-report,
              artefact (stylesheet) }
```

The layers are kept apart as the BMF letters of 15 October 2025 / 2026 do:

1. **Format** — decodable bytes, well-formed XML without a DTD, a known root
   (UN/CEFACT CII D16B `CrossIndustryInvoice`, UBL 2.1 `Invoice` / `CreditNote`),
   valid against the schema of that syntax. A format error means *not an
   e-invoice*; the rules are then not run (as KoSIT, which skips Schematron on a
   schema-invalid document).
2. **Business rules** — the profile's official compiled Schematron, selected by
   the profile's scenarios as KoSIT selects them (exactly one scenario must
   match the specification identifier BT-24; none = `not-covered`). Every rule
   violation is a finding with id, Schematron severity, profile level, message
   and XPath. Only findings of level `error` reject.

`identify` reads the syntax and the specification identifier of a document, for a
country pack that picks the profile by it (`pack_de::Pack::auto_validator`).

`Validator::check_format` and `Validator::check_rules` run one layer alone
(`check_rules` is for diagnostics and rule unit tests on fragments).

## Engine choice (spike, 2026-12-02)

| Candidate | What | Licence | Verdict |
|---|---|---|---|
| **einvoice-validator 0.4.0** (+ einvoice-xsd, einvoice-xml) | Pure-Rust XSLT 2.0 / XPath 2.0 engine running the *official compiled* Schematron with Saxon-HE behaviour; KoSIT scenario semantics (`match`, `customLevel`); XSD 1.0 subset for UBL 2.1 / CII D16B | MIT (code); the crate package also carries EUPL-1.2 CEN files, not used here (`default-features = false`) | **Chosen.** Runs the KoSIT configuration unmodified; 100 % parity on the official fixtures, and on ZUGFeRD's (see `pack-de`); ~3 ms per invoice in release |
| einvoice-schematron 0.4.0 | Schematron → XSLT compiler (ph-schematron output) | MIT | Not needed: KoSIT ships compiled XSLT |
| schematron 0.18 | ISO Schematron engine with its own XPath 1.0 and XPath 2.0/3.0 *subsets* | MIT OR Apache-2.0 OR … | Rejected: the CEN/XRechnung rules need full XPath 2.0 (regex, decimals, dates, `xsl:function`s of the compiled stylesheets); no parity evidence |
| en16931 / en16931-formats 0.11 | The model with the rules re-implemented as Rust code | MIT OR Apache-2.0 | Rejected for the validator: a re-implementation cannot be pinned to the official artefacts; parity would be per rule, by hand. |
| xee (xee-xpath / xee-xslt-compiler) | General XPath 3.1 / XSLT 3.0 in Rust | MIT | Rejected: XSLT 3 support incomplete, not proven on the CEN stylesheets |
| SaxonC-HE via FFI, bundled JRE | The reference engine | MPL-2.0 / GPL+CE | Rejected: C/Java runtime; Java is used only in the parity tool |

The engine is pinned exactly (`=0.4.0`): the golden parity files are only valid
for one engine version; bump it together with a parity run.

## Encodings

UTF-8, UTF-16, US-ASCII, and every encoding registered with IANA that has one byte
per character, contains ASCII and is read by KoSIT: ISO-8859-1 to -9, -13, -15, -16,
windows-1250 to -1258, the DOS code pages (IBM437, IBM850, ...), KOI8-R, TIS-620, ...
The engine reads the first three, ISO-8859-1, ISO-8859-15 and windows-1252; `decode`
the others, with tables taken from the XML parser of KoSIT (`src/charsets.rs`, written
by `tools/kosit-parity/Charsets.java`).

## Known deviations from KoSIT

None of the official fixtures shows a difference. Each of these has a fixture in
`crates/pack-de/fixtures/format-negative/`, listed in `known-mismatches.json` next to
it, which the parity test checks:

- **Other encodings** are a format error: the East Asian ones (Shift_JIS, GB18030,
  Big5, EUC-KR, ...) and EBCDIC. KoSIT reads them.
- **A byte that is no character of the encoding** (0x81 in windows-1250) is a format
  error. KoSIT reads U+FFFD for it and goes on: the text of the invoice is lost.
- **Elements nested deeper than 256** are not checked by the rules; the verdict is
  `undetermined`, so the document is not accepted. The stack the rules need grows with
  the nesting, and an overflow would end the process. No invoice is nested like
  that. KoSIT has no bound: it reads 10,000 levels, and at 100,000 it reports rule
  errors the document does not have.
- **A schema error in a document no scenario matches** is reported. KoSIT looks for
  the scenario first and then checks no schema. Both reject the document; ours says
  more.

One deviation is not in the format layer: XPath `max()` is not supported (one rule of
ZUGFeRD EXTENDED is rewritten for that, see `crates/pack-de/artefacts/README.md`).

`XAdES` signature content in `ext:UBLExtensions` is validated strictly, as KoSIT does,
if the profile has the `XAdES` schemas the UBL modules import, as `pack-de` does.
Without them it is validated laxly.
