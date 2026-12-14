# DATEV format specifications

What easy-bizz needs to know to write and check files for DATEV, as data. The
files hold facts only (column numbers and names, types, lengths, what is
required) and our own patterns; DATEV's documentation itself is not copied
here. easy-bizz is not affiliated with DATEV eG.

| File | What |
|---|---|
| `header-v700.json` | The 31 header fields of the DATEV-Format (header version 700), with two sample header lines for the tests |
| `buchungsstapel-v13.json` | Buchungsstapel, category 21, format version 13: 125 columns |
| `debitoren-kreditoren-v5.json` | Debitoren/Kreditoren, category 16, format version 5: 254 columns |
| `kontenbeschriftungen-v3.json` | Kontenbeschriftungen, category 20, format version 3: 4 columns |
| `document-v060.json` | `document.xml` 6.0 of the DATEV XML-Schnittstelle online: namespace, limits, file types |

Per column: `number`, `column` (the name in the column line), `aliases`
(other names the column goes by), `quoted`, `type`, `length`, `decimals`,
`required`, `nonzero` (a value of zeros only is refused), and `pattern`: what
the validator accepts, written for the value without its quotes. An empty
`pattern` means that only the length is checked.

The files are maintained by hand. When DATEV publishes a new format version,
compare them with the sources below.

## Sources (read 2026-12-07)

- DATEV-Format on the DATEV developer portal:
  <https://developer.datev.de/datev/platform/en/schnittstellenvorgaben/dtvf>.
  The portal renders in the browser; its content API serves the same pages
  as JSON: <https://developer.datev.de/mediator/strapi/file-formats/edabeecu20kg6dhcbgxyews5>.
- DATEV XML-Schnittstelle online:
  <https://developer.datev.de/datev/platform/en/schnittstellenvorgaben/dxso>
  (content API: <https://developer.datev.de/mediator/strapi/file-formats/fjtc1k4juxxd4dlsw5suiyhe>),
  and its XSD files <https://developer.datev.de/assets/XSD_3c866dbe96.zip>.
- Prüfprogramm DATEV-Format 2.2.3.0, DATEV's own check program (types,
  lengths, required fields):
  <https://developer.datev.de/assets/Datev_Format_Pruefprogramm_2_2_3_0_76439824cb.zip>.
- Musterdaten DATEV-Format, DATEV's sample files (column names):
  <https://developer.datev.de/assets/Musterdaten_DATEV_Format_0_7f9322b9cc.zip>.
  They are DATEV's material and not part of this repository. After
  downloading them yourself, `DATEV_SAMPLES=<dir> cargo test -p datev` runs
  the validator on them.

DATEV's help center was not used: it renders only in a browser.

## How easy-bizz reads the format

- **Beleglink** (field 20) holds `BEDI "<GUID>"`. The file doubles the inner
  quotes, as in every text field.
- **Generalumkehr** is field 118, a text field with `0` or `1`. The BU key
  stays the tax key; the old two-digit keys with a leading 2 are not used.
- **BU keys** have no leading zeros.
- **Belegdatum** is day and month. The year comes from header field 13
  (WJ-Beginn), so a file holds one fiscal year.
- **Encoding** is Windows-1252. DATEV also reads Unicode with a byte order
  mark, but not on every import path.

## Unverified or contradictory

- DATEV's sample files do not always follow the documented forms: amounts
  without decimals, other numbers of decimals, values in empty fields, a
  Leistungsdatum without Datum Zuord. Steuerperiode. The validator reports
  these as warnings, not errors.
- One of the sample files is UTF-8 without a byte order mark.
- Belegfeld 2: 36 or 12 characters, depending on the source.
- Field 118: one source also mentions the letter `G`.
- Header field 5: the documented form leaves out version 3, which
  Kontenbeschriftungen use. Header fields 9 and 10 have to allow spaces, and
  field 17 is documented ambiguously; a hyphen is accepted.
- Kontenbeschriftungen: the sources disagree on the code for English and on
  the spelling of two column names. easy-bizz writes German labels only, with
  the names of the sample file.
- Herkunft (header field 8): easy-bizz writes `RE`. Whether DATEV expects a
  code of its own per program is not documented.
- Debitoren/Kreditoren: Postleitzahl takes digits only, so foreign post codes
  with letters are left out, with a warning.
- Whether Rechnungswesen resolves Beleglinks to documents uploaded with the
  archive-only `document.xml` (no ledger file, `processID="2"`) has not been
  tried: the pilot import with a tax adviser is still open.
