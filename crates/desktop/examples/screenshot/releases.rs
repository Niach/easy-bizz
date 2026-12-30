//! A release page on this computer, for the pictures and tests of updates.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use minisign::{KeyAlgorithm, KeyPair};
use updater::feed::{Feed, SIGNATURE, SUMS};
use updater::{Place, Updater, Version, trust};

static KEYS: LazyLock<KeyPair> = LazyLock::new(|| {
    KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).expect("a key for the tests")
});

/// Path → body.
static PAGES: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

/// One for all; everyone has a folder on it.
static HOST: LazyLock<String> = LazyLock::new(|| {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let host = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = answer(stream);
        }
    });
    host
});

fn answer(mut stream: std::net::TcpStream) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let first = lines.next().unwrap_or(Ok(String::new()))?;
    while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
    let path = first.split(' ').nth(1).unwrap_or("");
    let page = PAGES.lock().expect("the pages");
    let page = page.as_ref().and_then(|p| p.get(path).cloned());
    let status = if page.is_some() {
        "200 OK"
    } else {
        "404 Not Found"
    };
    let page = page.unwrap_or_default();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        page.len()
    )?;
    stream.write_all(&page)
}

fn put(path: String, body: impl Into<Vec<u8>>) {
    let mut pages = PAGES.lock().expect("the pages");
    pages.get_or_insert_default().insert(path, body.into());
}

/// Where the program of this demo lies.
fn program(folder: &Path) -> std::path::PathBuf {
    folder.join("easy-bizz.AppImage")
}

fn list(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    format!("/{name}/list")
}

/// The updater of a demo in this folder. There is no newer version yet.
pub fn updater(folder: &Path, files: updater::Files) -> Updater {
    std::fs::write(program(folder), "#!/bin/sh\necho \"$*\" >> \"$0.log\"\n").expect("a program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let all = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(program(folder), all).expect("it may run");
    }
    put(list(folder), "[]");
    let feed = Feed::at(&format!("{}{}", *HOST, list(folder)));
    let place = Place::AppImage(program(folder));
    let own = Version(0, 1, 6);
    Updater::new(files, place, own, feed, vec![KEYS.pk.to_base64()])
}

/// Now there is one.
#[allow(dead_code)]
pub fn release(folder: &Path, version: Version) {
    let base = list(folder).replace("/list", &format!("/{version}"));
    let name = format!("easy-bizz-{version}-x86_64.AppImage");
    let file = program(folder);
    let sums = format!("{}  {name}\n", trust::sum(&file).expect("a sum"));
    let signature = minisign::sign(Some(&KEYS.pk), &KEYS.sk, sums.as_bytes(), None, None);
    let signature = signature.expect("a signature").into_string();
    let files: [(&str, Vec<u8>); 3] = [
        (&name, std::fs::read(&file).expect("the program")),
        (SUMS, sums.into()),
        (SIGNATURE, signature.into()),
    ];
    let mut assets = Vec::new();
    for (name, body) in files {
        let path = format!("{base}/{name}");
        let url = format!("{}{path}", *HOST);
        assets.push(serde_json::json!({"name": name, "browser_download_url": url}));
        put(path, body);
    }
    let release = serde_json::json!([{
        "tag_name": format!("v{version}"), "prerelease": true, "assets": assets,
    }]);
    put(list(folder), release.to_string());
}
