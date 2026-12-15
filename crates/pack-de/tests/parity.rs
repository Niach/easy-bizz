//! Parity with the KoSIT validator on the official fixtures.
//!
//! For every fixture suite of `pack.toml`, every file is validated with the Rust
//! engine and compared with the reference verdict the real KoSIT validator gave
//! it (`fixtures/golden/<suite>.<mode>.json`, made by
//! `tools/kosit-parity/regenerate.sh`; no Java needed here):
//!
//! - the verdict: accepted or rejected;
//! - the set of fired rule ids (failed asserts and successful reports);
//! - the Schematron flag of every fired rule id;
//! - for the `de` and `auto` modes, the format layer where KoSIT reports it: well-formed or
//!   not, schema-valid or not.
//!
//! Every mismatch not listed in `fixtures/known-mismatches.json` fails the test;
//! a listed one that no longer happens fails it too, so the list stays exact.
//! `cargo test -p pack-de --test parity -- --nocapture` prints the parity table.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use einvoice_validate::{Finding, FormatErrorKind, RulesStatus, SyntaxFamily, Validator};
use pack_de::PackValidator;
use serde::Deserialize;

#[derive(Deserialize)]
struct Golden {
    files: BTreeMap<String, Reference>,
}

#[derive(Deserialize)]
struct Reference {
    accept: bool,
    wellformed: Option<bool>,
    schema_valid: Option<bool>,
    #[serde(default)]
    rules: BTreeMap<String, Vec<String>>,
}

/// What one side says about one file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    accept: bool,
    /// The format layer: well-formed (and decodable), schema-valid. `None` where
    /// a side does not say.
    wellformed: Option<bool>,
    schema_valid: Option<bool>,
    rules: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Default, Debug)]
struct Tally {
    files: usize,
    verdict: usize,
    ids: usize,
    fatal_ids: usize,
    flags: usize,
    format: usize,
    rule_ids: BTreeSet<String>,
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn harness_validator() -> Validator {
    let pack = pack_de::pack();
    let mut source = pack.profile_source(None).expect("default profile");
    for syntax in &mut source.syntaxes {
        syntax.rules_manifest = match syntax.family {
            SyntaxFamily::Ubl => include_str!("harness/en16931-ubl.toml"),
            SyntaxFamily::Cii => include_str!("harness/en16931-cii.toml"),
        };
    }
    source.id = "en16931-rules-harness";
    Validator::new(&source).expect("harness validator")
}

fn rules_of(findings: &[Finding]) -> BTreeMap<String, BTreeSet<String>> {
    let mut rules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in findings {
        let id = f.rule_id.clone().unwrap_or_else(|| "(no id)".into());
        // The golden files hold the raw flag; none is "".
        let flag = f.flag.clone().unwrap_or_default();
        rules.entry(id).or_default().insert(flag);
    }
    rules
}

/// What a fixture mode validates with.
enum Ours {
    /// A whole profile.
    Profile(Validator),
    /// The profile picked by BT-24.
    Auto(PackValidator),
    /// The rule layer of a profile alone.
    Rules(Validator),
}

impl Ours {
    fn of(mode: &str) -> Self {
        let pack = pack_de::pack();
        match mode {
            "de" => Self::Profile(pack.validator(None).expect("default profile")),
            "auto" => Self::Auto(pack.auto_validator()),
            "en16931-rules" => Self::Rules(harness_validator()),
            "factur-x-basic-rules" | "factur-x-en16931-rules" | "factur-x-extended-rules" => {
                Self::Rules(factur_x_harness(mode))
            }
            other => panic!("unknown fixture mode {other}"),
        }
    }
}

/// The rules of one Factur-X profile for any CII document: its manifest with the
/// scenario's `match` replaced by the root element.
fn factur_x_harness(mode: &str) -> Validator {
    let id = mode.replace("factur-x-", "factur-x-1.10.0-");
    let id = id.trim_end_matches("-rules");
    let mut source = pack_de::pack()
        .profile_source(Some(id))
        .expect("Factur-X profile");
    let manifest: String = source.syntaxes[0]
        .rules_manifest
        .lines()
        .map(|line| {
            if line.starts_with("match = ") {
                "match = \"exists(/rsm:CrossIndustryInvoice)\"\n".to_owned()
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    source.syntaxes[0].rules_manifest = &manifest;
    Validator::new(&source).expect("harness validator")
}

fn ours(ours: &Ours, bytes: &[u8]) -> Outcome {
    let report = match ours {
        Ours::Profile(v) => Ok(v.validate(bytes)),
        Ours::Auto(v) => Ok(v.validate(bytes)),
        Ours::Rules(v) => Err(v.check_rules(bytes)),
    };
    match report {
        Ok(report) => {
            let has = |kinds: &[FormatErrorKind]| {
                report.format.errors.iter().any(|e| kinds.contains(&e.kind))
            };
            let wellformed = !has(&[FormatErrorKind::NotWellFormed, FormatErrorKind::Encoding]);
            Outcome {
                accept: report.is_accepted(),
                wellformed: Some(wellformed),
                schema_valid: (wellformed && report.format.syntax.is_some())
                    .then(|| !has(&[FormatErrorKind::Schema])),
                rules: rules_of(&report.rules.findings),
            }
        }
        Err(rules) => Outcome {
            accept: rules.status == RulesStatus::Passed,
            wellformed: None,
            schema_valid: None,
            rules: rules_of(&rules.findings),
        },
    }
}

fn reference(r: &Reference) -> Outcome {
    Outcome {
        accept: r.accept,
        wellformed: r.wellformed,
        schema_valid: r.schema_valid,
        rules: r
            .rules
            .iter()
            .map(|(id, flags)| (id.clone(), flags.iter().cloned().collect()))
            .collect(),
    }
}

fn fatal_ids(o: &Outcome) -> BTreeSet<&String> {
    o.rules
        .iter()
        .filter(|(_, flags)| flags.contains("fatal") || flags.contains(""))
        .map(|(id, _)| id)
        .collect()
}

/// Whether the format layers agree wherever both say something. Where KoSIT found no
/// scenario it checks no schema: a schema error only we report is a difference.
fn same_format(ours: &Outcome, kosit: &Outcome) -> bool {
    let agree = |a: Option<bool>, b: Option<bool>| match (a, b) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    let only_ours = kosit.wellformed == Some(true)
        && kosit.schema_valid.is_none()
        && ours.schema_valid == Some(false);
    agree(ours.wellformed, kosit.wellformed)
        && agree(ours.schema_valid, kosit.schema_valid)
        && !only_ours
}

fn describe(ours: &Outcome, kosit: &Outcome) -> String {
    let a: BTreeSet<_> = ours.rules.keys().collect();
    let b: BTreeSet<_> = kosit.rules.keys().collect();
    let only_ours: Vec<_> = a.difference(&b).collect();
    let only_kosit: Vec<_> = b.difference(&a).collect();
    let flags: Vec<_> = a
        .intersection(&b)
        .filter(|id| ours.rules[**id] != kosit.rules[**id])
        .map(|id| {
            format!(
                "{id}: ours {:?} kosit {:?}",
                ours.rules[*id], kosit.rules[*id]
            )
        })
        .collect();
    format!(
        "accept ours={} kosit={}; well-formed ours={:?} kosit={:?}; schema-valid ours={:?} kosit={:?}; \
         only ours {only_ours:?}; only kosit {only_kosit:?}; flags {flags:?}",
        ours.accept,
        kosit.accept,
        ours.wellformed,
        kosit.wellformed,
        ours.schema_valid,
        kosit.schema_valid,
    )
}

fn run_suite(
    validator: &Ours,
    suite: &str,
    mode: &str,
    dir: &Path,
    mismatches: &Mutex<BTreeMap<String, String>>,
) -> Tally {
    let golden_path = root().join(format!("fixtures/golden/{suite}.{mode}.json"));
    let golden: Golden = serde_json::from_slice(
        &std::fs::read(&golden_path).unwrap_or_else(|e| panic!("{}: {e}", golden_path.display())),
    )
    .expect("golden JSON");
    let files: Vec<(&String, &Reference)> = golden.files.iter().collect();
    // Every fixture has a reference verdict, and every reference a fixture.
    let on_disk = list_xml(dir);
    let in_golden: BTreeSet<String> = golden.files.keys().cloned().collect();
    assert_eq!(
        on_disk, in_golden,
        "{suite}: fixtures and golden file disagree"
    );

    let tally = Mutex::new(Tally::default());
    let next = Mutex::new(0usize);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().expect("lock");
                        let i = *n;
                        *n += 1;
                        i
                    };
                    let Some((name, r)) = files.get(i) else { break };
                    let bytes = std::fs::read(dir.join(name)).expect("fixture");
                    let o = ours(validator, &bytes);
                    let k = reference(r);
                    let verdict = o.accept == k.accept;
                    let ids = o.rules.keys().eq(k.rules.keys());
                    let fatal = fatal_ids(&o) == fatal_ids(&k);
                    let flags = o.rules == k.rules;
                    let format = same_format(&o, &k);
                    {
                        let mut t = tally.lock().expect("lock");
                        t.files += 1;
                        t.verdict += usize::from(verdict);
                        t.ids += usize::from(ids);
                        t.fatal_ids += usize::from(fatal);
                        t.flags += usize::from(flags);
                        t.format += usize::from(format);
                        t.rule_ids.extend(k.rules.keys().cloned());
                    }
                    if !(verdict && flags && format) {
                        mismatches
                            .lock()
                            .expect("lock")
                            .insert(format!("{suite}.{mode}/{name}"), describe(&o, &k));
                    }
                }
            });
        }
    });
    tally.into_inner().expect("tally")
}

fn list_xml(dir: &Path) -> BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for e in std::fs::read_dir(dir).expect("fixture dir") {
            let p = e.expect("entry").path();
            if p.is_dir() {
                walk(base, &p, out);
            } else if p.extension().is_some_and(|x| x == "xml") {
                let rel = p.strip_prefix(base).expect("under base");
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out);
    out
}

fn pct(n: usize, of: usize) -> String {
    if of == 0 {
        "-".into()
    } else {
        format!("{:.1} %", 100.0 * n as f64 / of as f64)
    }
}

#[test]
fn kosit_parity() {
    let pack = pack_de::pack();
    let mut validators: BTreeMap<&str, Ours> = BTreeMap::new();
    let mismatches = Mutex::new(BTreeMap::new());
    let mut table = String::from(
        "| suite | mode | files | distinct rules fired | verdict | format layer | fired rule ids | fatal rule ids | ids + flags |\n|---|---|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    let mut total = Tally::default();
    for fixture in &pack.fixtures {
        assert_eq!(fixture.expect, "kosit-parity");
        let validator = validators
            .entry(&fixture.mode)
            .or_insert_with(|| Ours::of(&fixture.mode));
        let dir = root().join(match &fixture.path {
            Some(path) => path.clone(),
            None => format!("fixtures/{}", fixture.suite),
        });
        let t = run_suite(validator, &fixture.suite, &fixture.mode, &dir, &mismatches);
        table.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            fixture.suite,
            fixture.mode,
            t.files,
            t.rule_ids.len(),
            pct(t.verdict, t.files),
            pct(t.format, t.files),
            pct(t.ids, t.files),
            pct(t.fatal_ids, t.files),
            pct(t.flags, t.files),
        ));
        total.files += t.files;
        total.verdict += t.verdict;
        total.ids += t.ids;
        total.fatal_ids += t.fatal_ids;
        total.flags += t.flags;
        total.format += t.format;
        total.rule_ids.extend(t.rule_ids);
    }
    table.push_str(&format!(
        "| **all** | | {} | {} | {} | {} | {} | {} | {} |\n",
        total.files,
        total.rule_ids.len(),
        pct(total.verdict, total.files),
        pct(total.format, total.files),
        pct(total.ids, total.files),
        pct(total.fatal_ids, total.files),
        pct(total.flags, total.files),
    ));
    println!("{table}");

    let mismatches = mismatches.into_inner().expect("mismatches");
    let known: BTreeMap<String, String> = serde_json::from_slice(
        &std::fs::read(root().join("fixtures/known-mismatches.json"))
            .expect("known-mismatches.json"),
    )
    .expect("known-mismatches JSON");
    for (file, what) in &mismatches {
        println!("mismatch {file}: {what}");
    }
    let unexpected: Vec<_> = mismatches
        .keys()
        .filter(|k| !known.contains_key(*k))
        .collect();
    let fixed: Vec<_> = known
        .keys()
        .filter(|k| !mismatches.contains_key(*k))
        .collect();
    assert!(
        unexpected.is_empty() && fixed.is_empty(),
        "parity changed: new mismatches {unexpected:#?}; known mismatches that no longer happen {fixed:#?}"
    );
}
