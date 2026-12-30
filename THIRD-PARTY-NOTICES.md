# Third-party notices

easy-bizz's own code is licensed under Apache-2.0 OR MIT. This repository also
contains files from others. They stay under their own licences, listed here.

## Embedded in the app

### Validation artefacts (`crates/pack-de/artefacts`)

Official data files, passed on as published, but for one change that the same page
names. Exact sources,
versions and checksums: [`crates/pack-de/artefacts/README.md`](crates/pack-de/artefacts/README.md).

| What | Publisher | Licence |
|---|---|---|
| EN 16931 validation artefacts 1.3.16 (compiled Schematron for UBL and CII) | CEN, published by the European Commission: <https://github.com/ConnectingEurope/eInvoicing-EN16931> | [EUPL-1.2](crates/pack-de/artefacts/LICENSES/EUPL-1.2.txt) |
| XRechnung Schematron 2.6.0 and validator configuration 2026-08-31 | KoSIT: <https://github.com/itplr-kosit> | [Apache-2.0](crates/pack-de/artefacts/LICENSES/Apache-2.0.txt) |
| UBL 2.1 XML schemas | OASIS Open: <https://docs.oasis-open.org/ubl/os-UBL-2.1/> | [OASIS copyright notice](crates/pack-de/artefacts/LICENSES/LicenseRef-OASIS-Copyright-Notice.txt) |
| Cross Industry Invoice D16B XML schemas | UN/CEFACT: <https://unece.org/trade/uncefact/xml-schemas> | [UN/CEFACT copyright notice](crates/pack-de/artefacts/LICENSES/LicenseRef-UN-CEFACT-Copyright-Notice.txt) |
| XAdES schemas 1.3.2 and 1.4.1 (part of the UBL schemas) | ETSI: <https://forge.etsi.org/rep/esi/x19_13201_xades> | [BSD-3-Clause, Copyright 2024 ETSI](crates/pack-de/artefacts/LICENSES/BSD-3-Clause-ETSI.txt); see [the note](crates/pack-de/artefacts/README.md#the-xades-schemas) |
| XML Signature schema (part of the UBL schemas) | W3C: <https://www.w3.org/TR/xmldsig-core/> | [W3C-19980720](crates/pack-de/artefacts/LICENSES/W3C-19980720.txt) |

The crates `einvoice-validator` and `einvoice-xsd` carry artefacts of the same
publishers under the same licences.

### Reading PDFs (`crates/docread`)

| What | Publisher | Licence |
|---|---|---|
| Text recognition models PP-OCRv5_mobile_det and latin_PP-OCRv5_mobile_rec with its character list, passed on unchanged | PaddlePaddle, PaddleOCR: <https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx>, <https://huggingface.co/PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx> | [Apache-2.0](LICENSE-APACHE) |
| Fonts for PDFs that do not bring their own, inside the crate `hayro-font` | PDFium authors, Foxit Software Inc.: <https://pdfium.googlesource.com/pdfium/> | [BSD-3-Clause](crates/docread/licences/PDFium-fonts.txt) |
| CMap resources, inside the crate `hayro-cmap` | Adobe: <https://github.com/adobe-type-tools/cmap-resources> | [BSD-3-Clause](crates/docread/licences/Adobe-cmap-resources.txt) |

### Fonts and icons (`crates/desktop/assets`)

| What | Source | Licence |
|---|---|---|
| Inter | <https://github.com/rsms/inter> | [SIL OFL 1.1](crates/desktop/assets/fonts/Inter-OFL.txt) |
| JetBrains Mono | <https://github.com/JetBrains/JetBrainsMono> | [SIL OFL 1.1](crates/desktop/assets/fonts/JetBrainsMono-OFL.txt) |
| `icons/concepts.json`, from the Exponential UI icon registry | <https://github.com/Niach/exponential> | [Apache-2.0](LICENSE-APACHE) |
| Lucide icons, through the crate `gpui-kit-assets` | <https://lucide.dev> | [ISC, parts MIT](crates/desktop/assets/icons/Lucide-LICENSE.txt) |

### Rust crates

Each package we build contains `THIRD-PARTY-NOTICES.txt`: this overview, the
full licence text of every crate linked into the program, and the texts named
above. `packaging/licences/notices.sh` writes it from the crates' sources.
`deny.toml` lists the licences a crate may have; CI refuses any other.

## Test data only, not part of the app

| What | Sources and licences |
|---|---|
| `crates/pack-de/fixtures`: KoSIT test suites (Apache-2.0), CEN rule tests and examples ([EUPL-1.2](crates/pack-de/artefacts/LICENSES/EUPL-1.2.txt)) | [`SOURCES.md`](crates/pack-de/fixtures/SOURCES.md) |
| `crates/einvoice/tests/fixtures`: KoSIT and mustangproject samples (Apache-2.0) | [`README.md`](crates/einvoice/tests/fixtures/README.md) |
