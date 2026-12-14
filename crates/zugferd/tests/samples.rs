//! Reads a directory tree of real PDFs, such as the official ZUGFeRD
//! samples. See README.md for where to get them; they are not vendored.

use std::path::{Path, PathBuf};

fn pdfs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            pdfs(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

/// Samples whose PDF and XML are of different releases upstream.
const DIFFERENT: [&str; 1] = ["E04_01_Betriebskostenabrechnung_NEU_fx.pdf"];

#[test]
#[ignore = "needs EASY_BIZZ_ZUGFERD_SAMPLES, a directory with PDFs"]
fn reads_real_pdfs() {
    let dir = std::env::var("EASY_BIZZ_ZUGFERD_SAMPLES").expect("EASY_BIZZ_ZUGFERD_SAMPLES");
    let mut files = Vec::new();
    pdfs(Path::new(&dir), &mut files);
    files.sort();
    assert!(!files.is_empty());
    let mut wrong = Vec::new();
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy();
        let result = zugferd::extract(&std::fs::read(path).unwrap());
        let found = match &result {
            Ok(Some(e)) => format!(
                "{} ({} bytes, {}), others {:?}: {}",
                e.file_name,
                e.xml.len(),
                e.relationship.as_deref().unwrap_or("-"),
                e.other_files,
                match einvoice::read(&e.xml) {
                    Ok(d) => format!("{:?} {}", d.detected.profile, d.invoice.number),
                    Err(e) => e.to_string(),
                }
            ),
            Ok(None) => "no invoice".to_owned(),
            Err(e) => format!("error: {e}"),
        };
        println!("{name}: {found}");
        // The official samples are `…_fx.pdf` next to their `….xml`.
        let Some(stem) = name.strip_suffix("_fx.pdf") else {
            continue;
        };
        let sibling = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.extension().is_some_and(|e| e == "xml")
                    && p.file_stem()
                        .is_some_and(|s| s.to_string_lossy().trim_end_matches("_fx") == stem)
            });
        let read = |xml: &[u8]| einvoice::read(xml).map(|d| d.invoice);
        match (result, sibling) {
            (Ok(Some(e)), Some(xml)) => {
                let same = read(&e.xml) == read(&std::fs::read(xml).unwrap());
                if !same && !DIFFERENT.contains(&&*name) {
                    wrong.push(format!("{name}: differs from its XML file"));
                }
            }
            (Ok(Some(_)), None) => {}
            _ => wrong.push(format!("{name}: {found}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
