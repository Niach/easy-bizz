# Test fixtures

E-invoice samples for the tests in `../`: official ones, vendored unchanged
(only the directory layout differs), and a few of our own. They are test data
only and are not compiled into the crate.

| Directory | Files | Source | Version | Licence |
|---|---|---|---|---|
| `kosit-xrechnung-testsuite/` | 86 (CII 43, UBL 43) | <https://github.com/itplr-kosit/xrechnung-testsuite>, `src/test/business-cases/{standard,extension}` and `src/test/technical-cases/{cius,cvd}` | release 2026-08-31 (XRechnung 3.0), commit `1ce1dafffd035e5ce59a7ab0d3bf44ac14af16c9` | Apache-2.0 (`kosit-xrechnung-testsuite/LICENSE`) |
| `mustang-peppol/` | 7 UBL | mustangproject's own generated Peppol BIS 3.0 invoices, `library/src/test/resources/testout-*.ubl.xml` | mustangproject commit `0abf1abf24934d327ffa0366f4ec334a0a84883b` | Apache-2.0 (`mustang-peppol/LICENSE`) |
| `easy-bizz/peppol-credit-note*.xml` | 2 UBL CreditNote | Written for easy-bizz: Peppol BIS Billing 3.0 credit notes, one with most terms of EN 16931, one with the least it needs | | Apache-2.0 OR MIT, as the code |
| `easy-bizz/zugferd/` | 24 CII | Written for easy-bizz: ZUGFeRD invoices in every profile, one directory each. `en16931/full.xml` and `extended/full.xml` have most terms of EN 16931, `extended/all-terms.xml` every term of `einvoice::extended` | ZUGFeRD 2.6 | Apache-2.0 OR MIT, as the code |

Read from `crates/pack-de/fixtures`, which carries them for the validation
tests (versions there in `SOURCES.md`), not copied here:

| Directory | Files | Source | Licence |
|---|---|---|---|
| `xrechnung-schematron/ubl-cn/` | 93 UBL CreditNote | KoSIT's test instances for its XRechnung Schematron, <https://github.com/itplr-kosit/xrechnung-schematron> | Apache-2.0 |
| `en16931-examples/ubl/ubl-tc434-*` | 11 UBL, one a CreditNote | CEN/TC 434 examples, <https://github.com/ConnectingEurope/eInvoicing-EN16931> | EUPL-1.2 |

## The official ZUGFeRD samples

FeRD's own samples are not in this repository (see "Licences" below). To run the
tests against them locally, get them from FeRD,
<https://www.ferd-net.de/faqs/zugferd-beispielrechnungen>, or from mustangproject,
in the layout the test expects:

```sh
git clone https://github.com/ZUGFeRD/mustangproject /tmp/mustang
git -C /tmp/mustang checkout 0abf1abf24934d327ffa0366f4ec334a0a84883b
EASY_BIZZ_ZUGFERD_SAMPLES=/tmp/mustang/library/src/test/resources \
  cargo test -p einvoice --test coverage -- --ignored
```

`crates/zugferd/README.md` does the same for the PDFs.

## Licences

Checked at the source on 2026-12-14. The rule: a file comes in if whoever holds
the rights gives a licence that allows passing it on. A licence that someone
else puts on it does not count.

- **KoSIT** (clean): Apache-2.0 in each repository, on its own files:
  [test suite](https://github.com/itplr-kosit/xrechnung-testsuite/blob/master/LICENSE),
  [Schematron](https://github.com/itplr-kosit/xrechnung-schematron/blob/master/LICENSE).
- **CEN/TC 434 examples** (clean):
  [EUPL-1.2](https://github.com/ConnectingEurope/eInvoicing-EN16931/blob/master/LICENSE.txt).
  EUPL-1.2 is acceptable here for test data: unmodified, with its notice and
  listed in `THIRD-PARTY-NOTICES.md`. It is copyleft, so nothing of it goes
  into the code, and a changed copy stays under the EUPL. The licence gate
  (`deny.toml`, `packaging/licences/check.sh`) is about the crates that the
  program links; it neither covers nor forbids test data.
- **`BIS_Billing_30-*`, the `Min`/`Max_content` files and `issue116.xml`** in the
  same repository (not clean, not used; `tools/kosit-parity/fixtures.py` leaves
  them out): the EUPL header is put on every file by a
  [build plugin](https://github.com/ConnectingEurope/eInvoicing-EN16931/blob/master/pom-license.xml),
  but they look like the samples of SFTI, the Swedish e-procurement body. The one
  compared is, but for dates and identifiers,
  [SFTI's own file](https://extra.skr.se/download/18.9732b6e19afcee6c3e16fb/1765196897223/BIS_Billing_30-Rantefaktura_Samlingsfaktura.xml),
  which names no licence. To use them locally, take `test/testfiles` of that
  repository.
- **Peppol BIS Billing 3.0 examples** (not clean, not used): the
  [repository](https://github.com/OpenPEPPOL/peppol-bis-invoice-3) has no
  licence, and the specification "may not be modified, re-distribute, sold
  or repackaged in any other way without the prior consent of OpenPeppol AISBL"
  ([statement of copyright](https://docs.peppol.eu/poacc/billing/3.0/bis/)).
  KoSIT's
  [validator configuration for Peppol](https://github.com/itplr-kosit/validator-configuration-bis)
  is Apache-2.0, but its test files are copies of these examples.
- **OASIS UBL 2.1 example credit notes** (not used): the
  [OASIS notice](https://docs.oasis-open.org/ubl/os-UBL-2.1/UBL-2.1.html)
  allows unchanged copies that carry it, but the
  [examples](https://docs.oasis-open.org/ubl/os-UBL-2.1/xml/) are not EN 16931
  documents.
- **FeRD's ZUGFeRD examples** (not clean, not used): FeRD puts Apache-2.0 on
  the "Technical Artifacts (Schemata and Schematron)" and does not mention the
  examples ([rights of use](https://www.ferd-net.de/en/ueber-uns/ressourcen-1/veroeffentlichungen/disclaimer-and-rights-of-use-zugferd));
  the [page that offers them](https://www.ferd-net.de/faqs/zugferd-beispielrechnungen)
  names no terms. The notice in each file gives a free right to use the data
  format and to build software with it, but does not name redistribution of the
  examples. mustangproject passes them on under its Apache-2.0, which is not
  FeRD's licence.

Not supported, so without samples: ZUGFeRD 1.0, whose syntax
(`CrossIndustryDocument`) is rejected as `FormatError::UnsupportedSyntax`.

## Checking written XML against the XSDs

`../schema.rs` does it, as part of a normal `cargo test -p einvoice`: no Java,
no network. Every fixture, here and in the two directories of `pack-de` above,
is written as CII, UBL Invoice and UBL CreditNote,
read again and written once more in all three, and every result is checked
against the official XML schema of its syntax and profile: ZUGFeRD / Factur-X
(BASIC, EN 16931, EXTENDED), UN/CEFACT CII D16B, OASIS UBL 2.1. The schemas
are the ones in `crates/pack-de/artefacts`, the engine is the pure-Rust
`einvoice-xsd` behind `crates/einvoice-validate`. A second test breaks valid
documents and expects each schema to refuse them.

- MINIMUM and BASIC WL have no lines and no schema in the pack: they are
  written as CII only and checked against CII D16B. The same schema and UBL
  2.1 serve every profile without a schema of its own.
- Known codec gaps are listed in `KNOWN_GAPS` in the test. Only these errors
  are let through, and an entry whose error no longer occurs fails the test.
- A new fixture in this directory is checked without further work; a new
  writer is one line in `WRITERS`.
- A document that fails is kept; the test prints its path.
