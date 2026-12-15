# Artefacts of the Germany pack

Official validation artefacts, **vendored unmodified**, byte for byte as published,
with one documented exception (the EXTENDED stylesheet, below).
`tools/kosit-parity/regenerate.sh` checks them against the pinned release archives.

## `xrechnung-3.0.2-config-2026-08-31/`

The KoSIT validator configuration for XRechnung 3.0.2, release 2026-08-31
(`xrechnung-3.0.2-validator-configuration-2026-08-31.zip`, SHA-256
`2530cd107c414511c5d0462ec10f886910395abfca820db82e83d70bf01221a8`), from
<https://github.com/itplr-kosit/validator-configuration-xrechnung/releases/tag/v2026-08-31>.
Only the files the validator runs are kept (plus `scenarios.xml`, `README.md` and
`CHANGELOG.md` of the release, for reference):

| File | What | Version | Licence | SHA-256 |
|---|---|---|---|---|
| `scenarios.xml` | KoSIT scenarios (selection, `customLevel`s) | 2026-08-31 | Apache-2.0 | `3e8161a3…` |
| `xsl/EN16931-UBL-validation.xsl` | CEN EN 16931 Schematron, UBL, compiled | 1.3.16 | EUPL-1.2 | `759f2d2e…` |
| `xsl/EN16931-CII-validation.xsl` | CEN EN 16931 Schematron, CII, compiled | 1.3.16 | EUPL-1.2 | `0911e927…` |
| `xsl/XRechnung-UBL-validation.xsl` | XRechnung Schematron (CIUS, Extension, CVD), UBL | 2.6.0 | Apache-2.0 | `e32d8316…` |
| `xsl/XRechnung-CII-validation.xsl` | XRechnung Schematron (CIUS, Extension, CVD), CII | 2.6.0 | Apache-2.0 | `ec54f662…` |
| `xsd/ubl/**` | OASIS UBL 2.1 schemas (runtime `xsdrt` variant, as KoSIT ships them): Invoice, CreditNote and their common modules | 2.1 | LicenseRef-OASIS-Copyright-Notice; its XML Signature schema W3C-19980720, its XAdES schemas BSD-3-Clause (ETSI) | |
| `xsd/cii/**` | UN/CEFACT Cross Industry Invoice D16B (uncoupled) | D16B | LicenseRef-UN-CEFACT-Copyright-Notice | |

Full SHA-256 of the stylesheets are in the rule-set manifests
(`../profiles/xrechnung-3.0.2/*.toml`); the engine refuses a file whose digest
differs.

Sources of the parts the configuration integrates:

- CEN EN 16931 validation artefacts 1.3.16:
  <https://github.com/ConnectingEurope/eInvoicing-EN16931/releases/tag/validation-1.3.16>
  (EUPL-1.2).
- XRechnung Schematron 2.6.0:
  <https://github.com/itplr-kosit/xrechnung-schematron/releases/tag/v2.6.0> (Apache-2.0).
- OASIS UBL 2.1: <https://docs.oasis-open.org/ubl/os-UBL-2.1/>.
- UN/CEFACT CII D16B: <https://unece.org/trade/uncefact/xml-schemas>.

The code lists of EN 16931 (ISO 4217, ISO 3166-1, UNTDID 1001/4461/5189/5305/7143/
7161, UN/ECE Rec 20/21, EAS, ISO 6523 ICD, VATEX, MIME) are part of the compiled
CEN Schematron (rules `BR-CL-*`) and are pinned with it.

### The XAdES schemas

`xsd/ubl/common/UBL-XAdESv132-2.1.xsd` and `UBL-XAdESv141-2.1.xsd` are ETSI's schemas
of TS 101 903 v1.3.2 and v1.4.1, which OASIS ships with UBL 2.1, for the content of
signatures. The files say so in their header, and that only the import of the XML
Signature schema was changed; they carry no ETSI notice. ETSI publishes the same
schemas, same namespaces, in its repository
<https://forge.etsi.org/rep/esi/x19_13201_xades> under BSD-3-Clause, "Copyright 2024
ETSI"; that notice is in `LICENSES/BSD-3-Clause-ETSI.txt`. Checked on 2026-12-14: the
files there are later editions, so the text differs in places from the copies here,
which stay as OASIS published them.

## `factur-x-1.10.0/`

Factur-X 1.10.0 / ZUGFeRD 2.6.0, released 2026-12-08, effective 2027-01-04 (the
release metadata in the stylesheets), by FeRD (AWV e.V.) and FNFE-MPE. Per profile
(`basic/`, `en16931/`, `extended/`) its XML schema (`xsd/`, four files) and its
compiled Schematron with the code lists it reads (`xsl/`). MINIMUM and BASIC WL are
not e-invoices and have no files here.

**Licence: Apache-2.0.** FeRD, "Disclaimer and rights of use ZUGFeRD": "For the use of
the ZUGFeRD Technical Artifacts (Schemata and Schematron) the Apache 2.0 license
conditions apply."
(<https://www.ferd-net.de/en/ueber-uns/ressourcen-1/veroeffentlichungen/disclaimer-and-rights-of-use-zugferd>).
The schemas are based on UN/CEFACT CII, the rules on EN 16931-1, used with the
permission of CEN and DIN.

**Source.** The official package is on <https://www.ferd-net.de/download-zugferd> and
<https://fnfe-mpe.org/factur-x/>, both behind a form that wants a name and an e-mail
address. The files here come from an unmodified copy of its folder `Schema` in the
Paniolo project (`factur-x-1.10.0-zugferd-2.6.0.zip`, SHA-256
`c81158811f8acca138e51377e4fb1a9c6d8f3f48b072b32239855e39559d4957`, URL in
`tools/kosit-parity/pins.env`). Cross-check, 2026-12-14: the schemas, Schematron
sources and code lists are the same as in the Mustang project's release 2.27.0 but
for line ends and the version in schema file names.

**One modification.** `extended/xsl/FACTUR-X_EXTENDED.xslt` is the official file plus
`FACTUR-X_EXTENDED.max.patch`: the rule BR-FXEXT-S-09b calls XPath `max()`, which the
rule engine does not have; the two calls are written as `if (x gt 1) then x else 1`.
The reference verdicts come from the official file, so the parity test covers the
change, with invoices on both sides of the rule's limit
(`fixtures/zugferd-negative/special/`).

## `LICENSES/`

The licence texts of the artefacts: `EUPL-1.2.txt` (CEN), `Apache-2.0.txt` (KoSIT, FeRD /
FNFE-MPE),
`LicenseRef-OASIS-Copyright-Notice.txt`, `LicenseRef-UN-CEFACT-Copyright-Notice.txt`,
`W3C-19980720.txt` (the XML Signature schema in the UBL common modules),
`BSD-3-Clause-ETSI.txt` (the XAdES schemas there). The
easy-bizz code itself is Apache-2.0 OR MIT; these files are data that the pack
embeds, under their own licences.
