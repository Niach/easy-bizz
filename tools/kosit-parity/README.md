# kosit-parity

Reference verdicts of the real KoSIT validator for the fixtures of
`crates/pack-de`. This is the only place easy-bizz runs Java; the default
`cargo test` only reads the committed golden files.

| File | What |
|---|---|
| `pins.env` | pinned URLs and SHA-256 of the KoSIT validator, its XRechnung configuration and the fixture sources |
| `fixtures.py WORK FIXTURES` | rebuilds the fixture suites from the pinned sources (needs `lxml`); `format-negative/` is hand-written and left alone |
| `regenerate.sh [WORK]` | downloads the pinned validator and configuration, checks the vendored artefacts are byte-identical, runs KoSIT on every suite and writes `crates/pack-de/fixtures/golden/<suite>.<mode>.json` |
| `factur_x.py REPO OFFICIAL` | adds a scenario per ZUGFeRD profile, with the official Factur-X files, to a copy of the KoSIT configuration |
| `mutate.py` | derives the invalid ZUGFeRD fixtures from the FeRD samples and selects the subset to commit |
| `golden.py` | turns KoSIT reports (VARL report + serialised report input with the raw SVRL) into a golden file |

```sh
python3 -I tools/kosit-parity/fixtures.py ~/.cache/easy-bizz-kosit-parity crates/pack-de/fixtures
tools/kosit-parity/regenerate.sh
cargo test -p pack-de --test parity -- --nocapture
```

The invalid ZUGFeRD fixtures (`zugferd-negative/`):

```sh
python3 -I tools/kosit-parity/mutate.py generate crates/einvoice/tests/fixtures/ferd-zugferd-2.5 /tmp/candidates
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
`scenarios.xml`), rebuild fixtures, regenerate, review the golden diff.
