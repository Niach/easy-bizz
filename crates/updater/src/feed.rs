//! The release page: which versions there are, and their files.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::trust::hex;
use crate::{Result, Trouble, Version};

/// Our releases. They count whether or not they are marked as early.
const RELEASES: &str = "https://api.github.com/repos/Niach/easy-bizz/releases?per_page=20";
/// Every file of them lies below this.
const FILES: &str = "https://github.com/Niach/easy-bizz/releases/download/";
/// Another list of releases, for tests. What it offers has to be signed too.
pub const FEED: &str = "EASY_BIZZ_UPDATE_FEED";

/// The checksums of a release, and their signature.
pub const SUMS: &str = "SHA256SUMS.txt";
pub const SIGNATURE: &str = "SHA256SUMS.txt.minisig";

/// No list and no signature is larger.
const SMALL: u64 = 4 << 20;
/// No release is.
const LARGE: u64 = 1 << 30;

/// The page where a person downloads a version.
pub fn page(version: Version) -> String {
    format!("https://github.com/Niach/easy-bizz/releases/tag/v{version}")
}

#[derive(Debug, Clone, Deserialize)]
struct Listed {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub version: Version,
    assets: Vec<Asset>,
}

impl Release {
    pub fn has(&self, name: &str) -> bool {
        self.assets.iter().any(|a| a.name == name)
    }
}

pub struct Feed {
    list: String,
    /// Where files may come from; `None` for a list of a test.
    files: Option<&'static str>,
    agent: ureq::Agent,
    /// Between two tries.
    pause: Duration,
}

impl Default for Feed {
    fn default() -> Self {
        Self::new(RELEASES, Some(FILES), Duration::from_secs(5))
    }
}

impl Feed {
    fn new(list: &str, files: Option<&'static str>, pause: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .https_only(files.is_some())
            // Not even the version: nobody needs to know.
            .user_agent("easy-bizz")
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .timeout_global(Some(Duration::from_secs(3600)))
            .build()
            .into();
        Feed {
            list: list.into(),
            files,
            agent,
            pause,
        }
    }

    /// Another list, for tests.
    pub fn at(list: &str) -> Self {
        Self::new(list, None, Duration::from_millis(50))
    }

    /// The releases newer than `own`, the newest first.
    pub fn newer(&self, own: Version) -> Result<Vec<Release>> {
        let list = self.text(&self.list)?;
        let list: Vec<Listed> = serde_json::from_str(&list)
            .map_err(|e| Trouble::Offline(format!("the list of releases: {e}")))?;
        let mut newer: Vec<Release> = list
            .into_iter()
            .filter(|r| !r.draft)
            .filter_map(|r| {
                Some(Release {
                    version: r.tag_name.strip_prefix('v')?.parse().ok()?,
                    assets: r.assets,
                })
            })
            .filter(|r| r.version > own)
            .collect();
        newer.sort_by_key(|r| std::cmp::Reverse(r.version));
        Ok(newer)
    }

    fn url<'a>(&self, release: &'a Release, name: &str) -> Result<&'a str> {
        let asset = release.assets.iter().find(|a| a.name == name);
        let url = asset
            .map(|a| a.browser_download_url.as_str())
            .ok_or_else(|| Trouble::Untrusted(format!("{} has no {name}", release.version)))?;
        match self.files {
            Some(ours) if !url.starts_with(ours) => {
                Err(Trouble::Untrusted(format!("not from our releases: {url}")))
            }
            _ => Ok(url),
        }
    }

    /// A small file of a release.
    pub fn read(&self, release: &Release, name: &str) -> Result<String> {
        self.text(self.url(release, name)?)
    }

    /// Writes a file of a release to `path` and returns its checksum.
    pub fn download(&self, release: &Release, name: &str, path: &Path) -> Result<String> {
        let url = self.url(release, name)?;
        self.again(|| {
            let mut file = File::create(path)?;
            let mut hash = Sha256::new();
            self.get(url, LARGE, |piece| {
                hash.update(piece);
                file.write_all(piece)
            })?;
            file.sync_all()?;
            Ok(hex(&hash.finalize()))
        })
    }

    fn text(&self, url: &str) -> Result<String> {
        let bytes = self.again(|| {
            let mut bytes = Vec::new();
            self.get(url, SMALL, |piece| bytes.write_all(piece))?;
            Ok(bytes)
        })?;
        String::from_utf8(bytes).map_err(|e| Trouble::Untrusted(format!("{url}: {e}")))
    }

    /// Three times: a line drops now and then.
    fn again<T>(&self, get: impl Fn() -> Result<T>) -> Result<T> {
        let mut pause = self.pause;
        for _ in 0..2 {
            match get() {
                Err(Trouble::Offline(_)) => std::thread::sleep(pause),
                done => return done,
            }
            pause *= 4;
        }
        get()
    }

    fn get(
        &self,
        url: &str,
        most: u64,
        mut take: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<()> {
        let offline = |e: &dyn std::fmt::Display| Trouble::Offline(format!("{url}: {e}"));
        let mut answer = self.agent.get(url).call().map_err(|e| offline(&e))?;
        let promised: Option<u64> = answer
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()?.parse().ok());
        let mut body = answer.body_mut().as_reader();
        let mut buffer = vec![0; 1 << 16];
        let mut read = 0;
        loop {
            let n = body.read(&mut buffer).map_err(|e| offline(&e))?;
            if n == 0 {
                break;
            }
            read += n as u64;
            if read > most {
                return Err(Trouble::Untrusted(format!("{url} is too large")));
            }
            take(&buffer[..n])?;
        }
        match promised {
            Some(all) if all != read => Err(offline(&format!("{read} of {all} bytes"))),
            _ => Ok(()),
        }
    }
}
