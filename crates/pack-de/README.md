# pack-de — the Germany country pack

Data first. `pack.toml` is the pack:

- **pack**: id `de`, version, country, validity, default profile, `syntax = "none"`
  (UBL and CII from the core codec).
- **rules**: legal data, no code — `retention_years = 8`, numbering, issue
  deadline, language, the e-invoice mandates (receive 2025, issue 2027/2028).
- **profile `xrechnung-3.0.2`**: the official KoSIT validator configuration for
  XRechnung 3.0.2 (2026-08-31), embedded unmodified (`artefacts/`, sources,
  versions and licences in `artefacts/README.md`): CEN EN 16931 1.3.16 + XRechnung
  Schematron 2.6.0 (CIUS, Extension, CVD) + the UBL 2.1 / CII D16B schemas. The
  rule-set manifests `profiles/xrechnung-3.0.2/{ubl,cii}.toml` carry the KoSIT
  scenarios and `customLevel`s.
- **profiles `factur-x-1.10.0-{basic,en16931,extended}`**: ZUGFeRD 2.6 / Factur-X
  1.10 (effective 2027-01-04, backward compatible with the earlier 2.x), each with
  its own official XML schema and Schematron.
- **excluded**: ZUGFeRD MINIMUM and BASIC WL: booking aids, never an e-invoice.
- **fixtures**: the conformance suites replayed against the KoSIT validator's
  verdicts (`fixtures/SOURCES.md`).

`build.rs` embeds every file under `artefacts/` and `profiles/`; a new profile is
files plus a `[[profile]]` table, no code.

```rust
let validator = pack_de::pack().auto_validator(); // keep it: profiles are built once
let report = validator.validate(&xml_bytes);
```

## Which profile

`auto_validator()` reads the specification identifier (BT-24) and takes the profile
that names it (`specification_identifiers` in `pack.toml`); `validator(Some(id))`
forces one.

| BT-24 | Syntax | Result |
|---|---|---|
| `…#compliant#urn:factur-x.eu:1p0:basic` (or `urn:zugferd.de:2p0:basic`) | CII | `factur-x-1.10.0-basic` |
| `urn:cen.eu:en16931:2017` | CII | `factur-x-1.10.0-en16931` |
| `…#conformant#urn:factur-x.eu:1p0:extended` (or `urn:zugferd.de:2p0:extended`) | CII | `factur-x-1.10.0-extended` |
| `urn:factur-x.eu:1p0:minimum`, `…:basicwl` (or `urn:zugferd.de:2p0:…`) | CII | `not-an-e-invoice`, format error `excluded-profile` |
| XRechnung 3.0, its extension and CVD (so also ZUGFeRD's XRECHNUNG); plain EN 16931 in UBL | CII, UBL | `xrechnung-3.0.2` |
| anything else, such as Peppol BIS | | `xrechnung-3.0.2`, which answers `not-covered` |

A document that breaks the XML schema of the ZUGFeRD profile it claims (BASIC with an
element only EN16931 has) is a format error, as the official schema is the profile's
format.

Peppol BIS Billing is not included: OpenPeppol publishes the Schematron without a
licence, and its specification may not be redistributed without consent.

## Cost

`cargo run --release -p pack-de --example timing` (x86-64 desktop, busy with other
builds):

| profile | embedded | build, once | median per invoice | slowest |
|---|---:|---:|---:|---:|
| xrechnung-3.0.2 | 3.2 MB | 174 ms | 4.0 ms | 11.8 ms |
| factur-x-1.10.0-basic | 0.7 MB | 16 ms | 2.0 ms | 2.7 ms |
| factur-x-1.10.0-en16931 | 0.9 MB | 51 ms | 3.0 ms | 12.7 ms |
| factur-x-1.10.0-extended | 2.3 MB | 72 ms | 4.6 ms | 8.9 ms |

A profile is built when its first invoice comes.

## Parity with the KoSIT validator

`cargo test -p pack-de --test parity -- --nocapture` (no Java: it reads the
committed golden files). Reference: KoSIT validator 1.6.3 with
`xrechnung-3.0.2-validator-configuration-2026-08-31`, and for ZUGFeRD, which KoSIT
publishes no configuration for, the same validator with the official Factur-X 1.10.0
schemas and Schematron (mode `auto`, see `fixtures/SOURCES.md`).

| suite | mode | files | distinct rules fired | verdict | format layer | fired rule ids | fatal rule ids | ids + flags |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| kosit-testsuite | de | 86 | 9 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| xrechnung-schematron | de | 354 | 78 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-examples | de | 34 | 0 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-examples | en16931-rules | 34 | 0 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-unit | en16931-rules | 1140 | 234 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| format-negative | de | 26 | 6 | 84.6 % | 80.8 % | 84.6 % | 100.0 % | 84.6 % |
| **XRechnung and EN 16931** | | 1674 | 286 | 99.8 % | 99.7 % | 99.8 % | 100.0 % | 99.8 % |
| zugferd | auto | 24 | 1 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| zugferd-negative | auto | 739 | 412 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-examples | auto | 34 | 4 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| kosit-testsuite | auto | 86 | 9 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| format-negative | auto | 26 | 6 | 84.6 % | 80.8 % | 84.6 % | 100.0 % | 84.6 % |
| zugferd-negative | factur-x-basic-rules | 739 | 316 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| xrechnung-schematron-cii | factur-x-basic-rules | 128 | 28 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-unit-cii | factur-x-basic-rules | 9 | 32 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| zugferd-negative | factur-x-en16931-rules | 739 | 350 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| xrechnung-schematron-cii | factur-x-en16931-rules | 128 | 30 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-unit-cii | factur-x-en16931-rules | 9 | 32 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| zugferd-negative | factur-x-extended-rules | 739 | 482 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| xrechnung-schematron-cii | factur-x-extended-rules | 128 | 31 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| en16931-unit-cii | factur-x-extended-rules | 9 | 34 | 100.0 % | 100.0 % | 100.0 % | 100.0 % | 100.0 % |
| **all** | | 5211 | 781 | 99.8 % | 99.8 % | 99.8 % | 100.0 % | 99.8 % |

Columns: *verdict* = same accept/reject; *format layer* = same well-formed and
schema-valid answers wherever KoSIT gives one; *fired rule ids* = same set of rule
ids (failed asserts + successful reports, all severities); *fatal rule ids* = same
set of rejecting ids; *ids + flags* = same ids with the same Schematron flags.

Every file agrees but six of `format-negative/`, each written to show a known
deviation of the format layer. They are listed with the reason in
`fixtures/known-mismatches.json` (and in `crates/einvoice-validate/README.md`); a
mismatch that is not listed fails the test, and so does a listed one that is gone.

Regenerating the golden files (Java, network):

```sh
tools/kosit-parity/regenerate.sh            # or:
cargo test -p pack-de --test regenerate -- --ignored
```

## Licences

The Rust code is Apache-2.0 OR MIT. The embedded artefacts keep their licences
(`artefacts/LICENSES/`): CEN EN 16931 artefacts and CEN fixtures EUPL-1.2; KoSIT
configuration, XRechnung Schematron and test suite Apache-2.0; OASIS UBL 2.1 and
UN/CEFACT CII D16B schemas under their copyright notices; the XML Signature
schema W3C. A program that ships the pack must ship those notices.
