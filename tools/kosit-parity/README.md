# kosit-parity

Reference verdicts of the real KoSIT validator for the fixtures of
`crates/pack-de`. This is the only place easy-bizz runs Java; the default
`cargo test` only reads the committed golden files.

| File | What |
|---|---|
| `pins.env` | pinned URLs and SHA-256 of the KoSIT validator, its XRechnung configuration and the fixture sources |
| `fixtures.py WORK FIXTURES` | rebuilds the fixture suites from the pinned sources (needs `lxml`); `format-negative/` is hand-written and left alone |
| `regenerate.sh [WORK]` | downloads the pinned validator and configuration, checks the vendored artefacts are byte-identical, runs KoSIT on every suite and writes `crates/pack-de/fixtures/golden/<suite>.<mode>.json` |
| `releases.py` | compares `pins.env` with the releases of the five upstream repositories; `test_releases.py` tests it without network |
| `Charsets.java` | asks the XML parser of KoSIT (the JDK's) which encodings it reads and writes their tables, `crates/einvoice-validate/src/charsets.rs`; run by `regenerate.sh` |
| `factur_x.py REPO OFFICIAL` | adds a scenario per ZUGFeRD profile, with the official Factur-X files, to a copy of the KoSIT configuration |
| `mutate.py` | derives the invalid ZUGFeRD fixtures from our own valid samples and selects the subset to commit |
| `golden.py` | turns KoSIT reports (VARL report + serialised report input with the raw SVRL) into a golden file |

```sh
python3 -I tools/kosit-parity/fixtures.py ~/.cache/easy-bizz-kosit-parity crates/pack-de/fixtures
tools/kosit-parity/regenerate.sh
cargo test -p pack-de --test parity -- --nocapture
```

`regenerate.sh` takes about five minutes; `SUITE=format-negative
tools/kosit-parity/regenerate.sh` writes the golden files of one suite only. Use
Java 21: another JDK may read other encodings.

In CI the default job has no Java. `.github/workflows/parity.yml` runs every month, or
by hand: one job regenerates the golden files and fails on a difference, one fails when
an upstream project has a new release. To silence a release that cannot be taken yet,
name it in `SEEN_RELEASES` of `pins.env`, with the reason.

The invalid ZUGFeRD fixtures (`zugferd-negative/`):

```sh
python3 -I tools/kosit-parity/mutate.py generate crates/einvoice/tests/fixtures/easy-bizz/zugferd /tmp/candidates
CANDIDATES=/tmp/candidates tools/kosit-parity/regenerate.sh
python3 -I tools/kosit-parity/mutate.py select /tmp/candidates crates/pack-de/fixtures/zugferd-negative /tmp/candidates.golden/*.json
tools/kosit-parity/regenerate.sh
```

To check all candidates, not only the subset, copy `/tmp/candidates` to
`fixtures/zugferd-negative` and the golden files to `fixtures/golden` before the
selection and run the parity test.

To move to a new Factur-X release: bump `FACTURX_*` in `pins.env` and the paths in
`regenerate.sh`, replace `crates/pack-de/artefacts/factur-x-*` and the SHA-256 in its
profiles, check whether the engine still needs the `max()` patch, regenerate.

To move to a new KoSIT release: bump `pins.env`, replace
`crates/pack-de/artefacts/xrechnung-*-config-*` and the SHA-256 in
`crates/pack-de/profiles/*/*.toml` (regenerate the scenarios there from
`scenarios.xml`), rebuild fixtures, regenerate, review the golden diff. Remove what is now pinned from
`SEEN_RELEASES`.
