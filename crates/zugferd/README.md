# zugferd

Reads and writes ZUGFeRD / Factur-X invoices: PDFs with the invoice as XML
inside.

- `extract(pdf)` gives the embedded invoice XML (`factur-x.xml`,
  `xrechnung.xml`, `zugferd-invoice.xml`), `None` if there is none, and an
  error for encrypted or damaged files. It has its own small PDF reader
  (`src/reader.rs`), because the input is untrusted: work, depth and decoded
  size are bounded.
- `create(invoice, options)` writes a PDF/A-3b: the German invoice page
  (DIN 5008 form B address window) and the CII XML in the profile EN 16931 or
  XRECHNUNG. Page and XML come from the same `einvoice::Invoice`, and neither
  computes anything.

The page covers the EN 16931 terms a reader needs. Not on it: the routing
addresses BT-34 and BT-49, the business process BT-23, the scheme and subject
codes of identifiers and notes, and the contents of embedded supporting
documents (BT-125, listed by name).

`assets/fonts` holds Inter (SIL Open Font License 1.1, `Inter-OFL.txt`,
<https://github.com/rsms/inter>); only the glyphs in use are embedded. The
sRGB colour profile is computed from the published numbers.

## Checks outside CI

These need tools and files that are not part of this repository.

**Official samples.** The ZUGFeRD 2.5 sample PDFs, as redistributed by
mustangproject:

```sh
git clone https://github.com/ZUGFeRD/mustangproject /tmp/mustang
git -C /tmp/mustang checkout 0abf1abf24934d327ffa0366f4ec334a0a84883b
EASY_BIZZ_ZUGFERD_SAMPLES=/tmp/mustang/library/src/test/resources \
  cargo test -p zugferd --test samples -- --ignored --nocapture
```

Each `…_fx.pdf` must give the same invoice as the XML file next to it (for one
sample, named in the test, the two files differ upstream).

**Written PDFs.** Write one PDF per fixture and profile, then validate them:

```sh
export EASY_BIZZ_ZUGFERD_OUT=/tmp/zugferd-out
cargo test -p zugferd --test create -- --ignored
docker run --rm -v $EASY_BIZZ_ZUGFERD_OUT:/data:ro verapdf/cli -f 3b --format text -r /data
java -jar Mustang-CLI-2.27.0.jar --action validate --no-notices \
  --source $EASY_BIZZ_ZUGFERD_OUT/en16931/demo.pdf
```

`demo.pdf`, `demo-long.pdf` and `demo-logo.pdf` must be valid in both
profiles, and every file must pass veraPDF. The other files carry the rule
violations of their fixture, and those of claiming a profile it was not written
for (a MINIMUM sample as EN 16931, an invoice without BT-10 as XRECHNUNG).
