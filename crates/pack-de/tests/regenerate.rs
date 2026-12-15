//! Opt-in: regenerate the golden reference verdicts and the encoding tables with the
//! real KoSIT validator (needs Java, curl and network) and check they did not change.
//!
//! `cargo test -p pack-de --test regenerate -- --ignored`

use std::path::PathBuf;
use std::process::Command;

#[test]
#[ignore = "runs the KoSIT validator (Java, network); see tools/kosit-parity"]
fn golden_files_match_kosit() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = crate_dir.join("../..");
    let status = Command::new("bash")
        .arg(root.join("tools/kosit-parity/regenerate.sh"))
        .status()
        .expect("run regenerate.sh");
    assert!(status.success(), "regenerate.sh failed");
    let diff = Command::new("git")
        .args(["diff", "--exit-code", "--stat", "--"])
        .arg(crate_dir.join("fixtures/golden"))
        .arg(root.join("crates/einvoice-validate/src/charsets.rs"))
        .status()
        .expect("git diff");
    assert!(
        diff.success(),
        "the KoSIT validator now says something else: review and commit the diff"
    );
}
