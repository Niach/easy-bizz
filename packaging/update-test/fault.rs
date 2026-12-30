//! A version of easy-bizz that does not work, for run.py (built with rustc
//! alone). `FAULT` is `dead`: it ends at once; or `blind`: it starts, but
//! leaves the data in a state that no version can read.

use std::process::{Command, ExitCode};
use std::{env, fs, path::Path};

const VERSION: &str = env!("VERSION");
/// A version that works, which makes the copy before the update.
const GOOD: &str = env!("GOOD");
const GOOD_VERSION: &str = env!("GOOD_VERSION");
const DATA: &str = env!("DATA");

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if env!("FAULT") == "dead" {
        return ExitCode::from(3);
    }
    match args[..] {
        ["update-probe", "version", v] if v == VERSION => ExitCode::SUCCESS,
        ["update-probe", "data"] => {
            let data = Path::new(DATA);
            let done = Command::new(GOOD).args(["update-probe", "data"]).status();
            assert!(done.expect("the version that works").success());
            for copy in fs::read_dir(data.join("vor-update")).expect("the copies") {
                let copy = copy.expect("a copy").path();
                let name = copy.file_name().unwrap().to_str().unwrap();
                let ours = name.replace(&format!("-vor-{GOOD_VERSION}."), &format!("-vor-{VERSION}."));
                fs::rename(&copy, copy.with_file_name(ours)).expect("rename the copy");
            }
            fs::write(data.join("state.bin"), "of another world").expect("spoil the data");
            ExitCode::from(20)
        }
        _ => ExitCode::from(20),
    }
}
