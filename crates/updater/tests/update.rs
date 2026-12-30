//! From a list of releases to the new program and back, with a release page
//! on this computer and programs that are shell scripts.
#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use minisign::{KeyAlgorithm, KeyPair};
use updater::feed::{Feed, SIGNATURE, SUMS};
use updater::{
    Files, Found, Helper, Mode, News, Patience, Place, StartUp, Trouble, Updater, Version, Why,
};

/// Path → body. A body may be cut short of its promised length.
type Pages = Arc<Mutex<HashMap<String, (Vec<u8>, usize)>>>;

/// How a made-up program behaves.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Good,
    /// It ends at once, whatever it is asked.
    Dead,
    /// It cannot open the data.
    Blind,
    /// No room for the copy.
    Full,
    /// Everything works but the window.
    Dark,
    /// Its window never comes.
    Stuck,
}

struct Shop {
    dir: tempfile::TempDir,
    url: String,
    pages: Pages,
    asked: Arc<Mutex<Vec<String>>>,
    keys: KeyPair,
    list: Mutex<Vec<String>>,
}

const OWN: Version = Version(0, 1, 6);
const NEW: Version = Version(0, 1, 7);

fn asset(version: Version) -> String {
    format!("easy-bizz-{version}-x86_64.AppImage")
}

impl Shop {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let pages = Pages::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (served, heard) = (pages.clone(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let head: Vec<String> = lines
                    .by_ref()
                    .map_while(Result::ok)
                    .take_while(|l| !l.is_empty())
                    .collect();
                let path = head[0].split(' ').nth(1).unwrap().to_string();
                heard.lock().unwrap().push(head.join("\n"));
                let page = served.lock().unwrap().get(&path).cloned();
                let (status, (body, promised)) = match page {
                    Some(page) => ("200 OK", page),
                    None => ("404 Not Found", (Vec::new(), 0)),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {promised}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(&body);
            }
        });
        let shop = Shop {
            dir: tempfile::tempdir().unwrap(),
            url,
            pages,
            asked,
            keys: KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap(),
            list: Mutex::default(),
        };
        fs::create_dir(shop.at("programs")).unwrap();
        shop.install(OWN, Kind::Good);
        shop.publish();
        shop
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn files(&self) -> Files {
        Files {
            folder: self.at("updates"),
            settings: self.at("config/updates.json"),
        }
    }

    fn script(&self, version: Version, kind: Kind) -> String {
        let dir = self.dir.path().display();
        let (dead, data, window) = match kind {
            Kind::Good => ("", 0, "confirm"),
            Kind::Dead => ("exit 3", 0, ""),
            Kind::Blind => ("", 20, ""),
            Kind::Full => ("", 22, ""),
            Kind::Dark => ("", 0, "exit 101"),
            Kind::Stuck => ("", 0, "sleep 60"),
        };
        format!(
            r#"#!/bin/sh
echo "{version} $*" >> "{dir}/log"
{dead}
confirm() {{
  j="{dir}/updates/journal.json"
  [ -f "$j" ] || return 0
  sed 's/"Trying"/"Done"/' "$j" > "$j.new" && mv "$j.new" "$j"
}}
case "$1 $2" in
  "update-probe version") [ "$3" = "{version}" ] || exit 1 ;;
  "update-probe data")
    [ -f "{dir}/changed" ] && [ {version} = {OWN} ] && exit 20
    [ {data} = 20 ] && touch "{dir}/changed"
    exit {data} ;;
  "update-probe restore") rm "{dir}/changed" ;;
  "started ") {window} ;;
esac
exit 0
"#
        )
    }

    fn installed(&self) -> PathBuf {
        self.at("programs/easy-bizz.AppImage")
    }

    fn install(&self, version: Version, kind: Kind) {
        fs::write(self.installed(), self.script(version, kind)).unwrap();
        fs::set_permissions(self.installed(), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn sign(&self, data: &str, keys: &KeyPair) -> String {
        minisign::sign(Some(&keys.pk), &keys.sk, data.as_bytes(), None, None)
            .unwrap()
            .into_string()
    }

    fn page(&self, path: &str, body: impl Into<Vec<u8>>) {
        let body = body.into();
        let promised = body.len();
        self.pages
            .lock()
            .unwrap()
            .insert(path.into(), (body, promised));
    }

    /// A release as the release page has it.
    fn release(&self, version: Version, kind: Kind, keys: &KeyPair) {
        let (name, script) = (asset(version), self.script(version, kind));
        let file = self.at("one");
        fs::write(&file, &script).unwrap();
        let sums = format!("{}  {name}\n", updater::trust::sum(&file).unwrap());
        self.page(&format!("/{version}/{SIGNATURE}"), self.sign(&sums, keys));
        self.page(&format!("/{version}/{SUMS}"), sums);
        self.page(&format!("/{version}/{name}"), script);
        let assets: Vec<String> = [name.as_str(), SUMS, SIGNATURE]
            .iter()
            .map(|n| {
                format!(
                    r#"{{"name":"{n}","browser_download_url":"{}/{version}/{n}"}}"#,
                    self.url
                )
            })
            .collect();
        self.list.lock().unwrap().push(format!(
            r#"{{"tag_name":"v{version}","draft":false,"prerelease":true,"assets":[{}]}}"#,
            assets.join(",")
        ));
        self.publish();
    }

    fn publish(&self) {
        self.page(
            "/list",
            format!("[{}]", self.list.lock().unwrap().join(",")),
        );
    }

    fn app(&self, version: Version) -> Updater {
        self.app_at(version, Place::AppImage(self.installed()))
    }

    fn app_at(&self, version: Version, place: Place) -> Updater {
        let feed = Feed::at(&format!("{}/list", self.url));
        Updater::new(
            self.files(),
            place,
            version,
            feed,
            vec![self.keys.pk.to_base64()],
        )
    }

    /// What the helper does that the app started.
    fn helper(&self, mode: Mode) {
        let patience = Patience {
            leave: Duration::from_millis(300),
            answer: Duration::from_secs(20),
            data: Duration::from_secs(20),
            window: Duration::from_secs(2),
        };
        let keys = vec![self.keys.pk.to_base64()];
        Helper::new(self.files(), OWN, keys)
            .unwrap()
            .with_patience(patience)
            .run(mode);
    }

    /// Downloads it, closes the app, and lets the helper work.
    fn update(&self, mode: Mode) {
        let app = self.app(OWN);
        assert_eq!(app.look(), Ok(Found::Ready(NEW)));
        app.hand_over(mode).unwrap();
        self.said_in_the_end(&format!("{OWN} update {}", mode.word()));
        self.helper(mode);
    }

    fn log(&self) -> Vec<String> {
        let log = fs::read_to_string(self.at("log")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }

    /// A program that was started writes a moment later.
    fn said_in_the_end(&self, line: &str) {
        for _ in 0..200 {
            if self.log().iter().any(|l| l.trim() == line) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("never said {line}: {:?}", self.log());
    }

    fn installed_version(&self) -> Version {
        let script = fs::read_to_string(self.installed()).unwrap();
        let line = script.lines().nth(1).unwrap();
        let version = line.strip_prefix("echo \"").unwrap().split(' ').next();
        version.unwrap().parse().unwrap()
    }
}

fn opens(start: &StartUp) -> bool {
    matches!(start, StartUp::Open(Some(_)))
}

fn empty(folder: &Path) -> bool {
    fs::read_dir(folder).map_or(true, |mut e| e.next().is_none())
}

#[test]
fn the_newest_release_is_installed_and_said_once() {
    let shop = Shop::new();
    shop.release(Version(0, 1, 5), Kind::Good, &shop.keys);
    shop.release(NEW, Kind::Good, &shop.keys);
    shop.update(Mode::Show);
    assert_eq!(shop.installed_version(), NEW);

    let app = shop.app(NEW);
    assert_eq!(app.news(), Some(News::Updated(NEW)));
    assert_eq!(app.news(), None);
    assert_eq!(app.look(), Ok(Found::Nothing));
    assert_eq!(app.status().ready, None);
    app.tidy();
    assert!(empty(&shop.at("updates/other")));

    // Nobody is told more than that somebody asks.
    for request in shop.asked.lock().unwrap().iter() {
        let agent = request
            .lines()
            .find(|l| l.to_lowercase().starts_with("user-agent"));
        assert_eq!(agent.unwrap().split(": ").nth(1), Some("easy-bizz"));
        assert!(!request.contains("0.1.6"), "{request}");
        assert!(request.starts_with("GET "), "{request}");
    }
}

#[test]
fn closing_installs_without_opening_and_the_next_start_is_watched() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    shop.update(Mode::Quiet);
    assert_eq!(shop.installed_version(), NEW);
    assert!(
        !shop.log().iter().any(|l| l.contains("started")),
        "{:?}",
        shop.log()
    );

    // The person opens it: the old program watches the new one.
    let app = shop.app(NEW);
    assert!(matches!(app.at_start(false), StartUp::Leave));
    shop.said_in_the_end(&format!("{OWN} update first"));
    shop.helper(Mode::First);
    shop.said_in_the_end(&format!("{NEW} started"));
    assert_eq!(app.news(), Some(News::Updated(NEW)));
    assert!(opens(&app.at_start(false)));
}

#[test]
fn an_open_app_is_left_alone() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    let app = shop.app(OWN);
    let open = app.at_start(false);
    assert!(opens(&open));
    shop.update(Mode::Quiet);
    assert_eq!(shop.installed_version(), OWN);
    assert_eq!(app.status().ready, Some(NEW));

    // Left over, it is installed at the next start; not when the helper
    // opened the app.
    drop(open);
    assert!(opens(&app.at_start(true)));
    assert!(matches!(app.at_start(false), StartUp::Leave));
    shop.said_in_the_end(&format!("{OWN} update show"));
}

#[test]
fn whoever_opens_it_during_the_update_gets_the_new_one() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    let app = shop.app(OWN);
    assert_eq!(app.look(), Ok(Found::Ready(NEW)));
    app.hand_over(Mode::Quiet).unwrap();
    // As the helper holds it.
    let lock = fs::File::options()
        .create(true)
        .append(true)
        .open(shop.at("updates/running.lock"))
        .unwrap();
    lock.lock().unwrap();
    assert!(matches!(app.at_start(false), StartUp::Leave));
    drop(lock);
    shop.helper(Mode::Quiet);
    shop.said_in_the_end(&format!("{NEW} started"));
}

#[test]
fn a_version_that_does_not_work_goes_and_does_not_come_back() {
    for (kind, why) in [
        (Kind::Dead, Why::Start),
        (Kind::Blind, Why::Data),
        (Kind::Dark, Why::Start),
        (Kind::Stuck, Why::Start),
    ] {
        let shop = Shop::new();
        shop.release(NEW, kind, &shop.keys);
        shop.update(Mode::Show);
        assert_eq!(shop.installed_version(), OWN);
        shop.said_in_the_end(&format!("{OWN} started"));
        assert!(!shop.at("changed").exists(), "the data is as before");
        let app = shop.app(OWN);
        assert_eq!(app.news(), Some(News::Failed(NEW, why)));
        assert_eq!(app.look(), Ok(Found::Nothing));
        assert!(opens(&app.at_start(false)));

        // The one after it is a new chance.
        shop.release(Version(0, 1, 8), Kind::Good, &shop.keys);
        assert_eq!(app.look(), Ok(Found::Ready(Version(0, 1, 8))));
    }
}

#[test]
fn without_room_for_the_copy_it_is_tried_again() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Full, &shop.keys);
    let app = shop.app(OWN);
    for _ in 0..3 {
        shop.update(Mode::Quiet);
        assert_eq!(shop.installed_version(), OWN);
        assert_eq!(app.news(), Some(News::Failed(NEW, Why::Room)));
    }
    // But not for ever, and never in the way.
    assert_eq!(app.look(), Ok(Found::ByHand(NEW)));
    assert!(opens(&app.at_start(false)));
}

#[test]
fn a_wrong_signature_installs_nothing() {
    let shop = Shop::new();
    let stranger = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
    shop.release(NEW, Kind::Good, &stranger);
    let app = shop.app(OWN);
    assert!(matches!(app.look(), Err(Trouble::Untrusted(_))));
    assert_eq!(app.status().ready, None);
    assert!(app.hand_over(Mode::Show).is_err());
    // It did not even fetch the program.
    let asked = shop.asked.lock().unwrap().join("\n");
    assert!(!asked.contains(&asset(NEW)), "{asked}");
}

#[test]
fn a_change_of_the_key_goes_through_the_release_that_brings_it() {
    let shop = Shop::new();
    let next = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
    shop.release(NEW, Kind::Good, &shop.keys);
    shop.release(Version(0, 1, 8), Kind::Good, &next);
    assert_eq!(shop.app(OWN).look(), Ok(Found::Ready(NEW)));
    // 0.1.7 knows both.
    let feed = Feed::at(&format!("{}/list", shop.url));
    let keys = vec![shop.keys.pk.to_base64(), next.pk.to_base64()];
    let place = Place::AppImage(shop.installed());
    let app = Updater::new(shop.files(), place, NEW, feed, keys);
    assert_eq!(app.look(), Ok(Found::Ready(Version(0, 1, 8))));
}

#[test]
fn a_damaged_download_installs_nothing() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    let whole = shop.script(NEW, Kind::Good).into_bytes();
    let page = format!("/{NEW}/{}", asset(NEW));

    // The line drops in the middle, every time.
    let half = (whole[..whole.len() / 2].to_vec(), whole.len());
    shop.pages.lock().unwrap().insert(page.clone(), half);
    let app = shop.app(OWN);
    assert!(matches!(app.look(), Err(Trouble::Offline(_))));
    // Something else came.
    shop.page(&page, "#!/bin/sh\n");
    assert!(matches!(app.look(), Err(Trouble::Untrusted(_))));
    assert_eq!(app.status().ready, None);
    assert!(empty(&shop.at("updates/load")));

    // Changed after the download.
    shop.page(&page, whole);
    assert_eq!(app.look(), Ok(Found::Ready(NEW)));
    app.hand_over(Mode::Show).unwrap();
    fs::write(shop.at("updates/ready").join(asset(NEW)), "#!/bin/sh\n").unwrap();
    shop.helper(Mode::Show);
    assert_eq!(shop.installed_version(), OWN);
    shop.said_in_the_end(&format!("{OWN} started"));
}

#[test]
fn without_a_network_nothing_changes() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    assert_eq!(shop.app(OWN).look(), Ok(Found::Ready(NEW)));
    let nowhere = Feed::at("http://127.0.0.1:1/list");
    let keys = vec![shop.keys.pk.to_base64()];
    let place = Place::AppImage(shop.installed());
    let app = Updater::new(shop.files(), place, OWN, nowhere, keys);
    assert!(matches!(app.look(), Err(Trouble::Offline(_))));
    // What is ready stays ready.
    assert_eq!(app.status().ready, Some(NEW));
}

#[test]
fn never_back_and_never_what_was_withdrawn() {
    let shop = Shop::new();
    shop.release(Version(0, 1, 5), Kind::Good, &shop.keys);
    shop.release(OWN, Kind::Good, &shop.keys);
    assert_eq!(shop.app(OWN).look(), Ok(Found::Nothing));

    shop.release(NEW, Kind::Good, &shop.keys);
    let app = shop.app(OWN);
    assert_eq!(app.look(), Ok(Found::Ready(NEW)));
    shop.list.lock().unwrap().pop();
    shop.publish();
    assert_eq!(app.look(), Ok(Found::Nothing));
    assert_eq!(app.status().ready, None);

    // An old file, signed by us, under a new name.
    let list = r#"[{"tag_name":"v0.1.9","assets":[
        {"name":"easy-bizz-0.1.9-x86_64.AppImage","browser_download_url":"URL/0.1.5/easy-bizz-0.1.5-x86_64.AppImage"},
        {"name":"SHA256SUMS.txt","browser_download_url":"URL/0.1.5/SHA256SUMS.txt"},
        {"name":"SHA256SUMS.txt.minisig","browser_download_url":"URL/0.1.5/SHA256SUMS.txt.minisig"}]}]"#;
    shop.page("/list", list.replace("URL", &shop.url));
    assert!(matches!(app.look(), Err(Trouble::Untrusted(_))));
}

#[test]
fn switched_off_it_only_does_what_it_is_told() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    let app = shop.app(OWN);
    assert!(app.status().on);
    app.set_on(false).unwrap();
    assert_eq!(app.look(), Ok(Found::Ready(NEW)));
    app.at_close();
    assert!(opens(&app.at_start(false)));
    assert!(shop.log().is_empty(), "{:?}", shop.log());
    app.hand_over(Mode::Show).unwrap();
    shop.said_in_the_end(&format!("{OWN} update show"));
}

#[test]
fn a_package_of_the_system_is_only_told() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    let app = shop.app_at(OWN, Place::ByHand);
    assert_eq!(app.look(), Ok(Found::ByHand(NEW)));
    assert_eq!(app.status().ready, None);
}

#[test]
fn the_real_feed_takes_files_from_our_releases_only() {
    let shop = Shop::new();
    shop.release(NEW, Kind::Good, &shop.keys);
    // The list of the test names files of this computer.
    let release = &Feed::at(&format!("{}/list", shop.url)).newer(OWN).unwrap()[0];
    let strict = Feed::default().read(release, SUMS);
    assert!(matches!(strict, Err(Trouble::Untrusted(_))), "{strict:?}");
}

#[test]
fn a_computer_that_went_off_goes_on() {
    use updater::journal::{Journal, Phase};
    let shop = Shop::new();
    let write = |phase| {
        let journal = Journal {
            from: OWN,
            to: NEW,
            phase,
        };
        fs::create_dir_all(shop.at("updates")).unwrap();
        fs::write(
            shop.at("updates/journal.json"),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
    };
    // Before the new one was there.
    write(Phase::Replacing);
    assert!(opens(&shop.app(OWN).at_start(false)));
    assert_eq!(shop.files().journal(), None);
    // After it, with nothing to go back to: the app opens all the same.
    write(Phase::Replacing);
    let app = shop.app(NEW);
    assert!(opens(&app.at_start(false)));
    app.confirm();
    assert_eq!(app.news(), Some(News::Updated(NEW)));
}
