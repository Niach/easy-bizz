//! PDFs from strangers are opened by the program itself in a process of its
//! own, as it is shipped.

use std::io::Write;
use std::process::{Command, Stdio};

use easy_bizz_app::reader::WORKER;
use easy_bizz_app::{Kind, Known, ReadError, Reader};

const PROGRAM: &str = env!("CARGO_BIN_EXE_easy-bizz");

fn sample(name: &str) -> Vec<u8> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../docread/tests/files");
    std::fs::read(format!("{folder}/{name}.pdf")).unwrap()
}

#[test]
fn the_program_reads_and_draws_in_its_worker() {
    let reader = Reader::Process(PROGRAM.into());
    let known = Known::default();
    let read = reader.suggest(sample("a_normal"), &known).unwrap();
    assert_eq!(read.kind, Kind::Invoice);
    assert_eq!(
        read,
        Reader::Here.suggest(sample("a_normal"), &known).unwrap()
    );
    // A scan: the models are in the program.
    let scan = reader.suggest(sample("s_a_gut"), &known).unwrap();
    assert_eq!(scan.number.unwrap().value, read.number.unwrap().value);
    let (png, shapes) = reader.picture(sample("g_zwei"), 1, 800, 0).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    assert_eq!(shapes.len(), 2);
}

#[test]
fn a_file_that_breaks_the_worker_is_only_not_read() {
    let reader = Reader::Process(PROGRAM.into());
    let mut torn = sample("a_normal");
    torn.truncate(torn.len() / 3);
    for bytes in [Vec::new(), b"%PDF-1.7\nnothing".to_vec(), vec![0xff; 4096]] {
        let read = reader.suggest(bytes.clone(), &Known::default());
        assert!(matches!(read, Err(ReadError::Unreadable)), "{read:?}");
        assert!(reader.picture(bytes, 0, 800, 0).is_err());
    }
    // Whatever comes of it, there is an answer.
    let _ = reader.picture(torn, 0, 800, 0);
}

#[test]
fn a_worker_without_a_job_ends() {
    let mut child = Command::new(PROGRAM)
        .arg(WORKER)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"nonsense\n")
        .unwrap();
    assert!(!child.wait().unwrap().success());
}
