//! An extension package on disk:
//!
//! ```text
//! <dir>/manifest.json        the manifest (crates/intake/schema/extension.schema.json)
//! <dir>/<sandbox.entry>      the Rhai script, e.g. main.rhai
//! <dir>/README.md            for the person: what it imports, what to set up
//! <dir>/fixtures/            recorded, synthetic test data (conformance)
//! ```

use std::path::{Component, Path, PathBuf};

use intake::manifest::{Manifest, Runtime};
use vault::TypeRegistry;

/// The manifest's file name.
pub const MANIFEST: &str = "manifest.json";

/// A loaded package.
#[derive(Debug, Clone)]
pub struct Package {
    /// Its directory.
    pub dir: PathBuf,
    /// The manifest.
    pub manifest: Manifest,
    /// The entry script's path relative to `dir`.
    pub entry: String,
    /// The entry script's source.
    pub script: String,
}

impl Package {
    /// Loads and checks a package: the manifest against the contract and
    /// the built-in document types, a Rhai entry inside the directory.
    pub fn load(dir: &Path, types: &TypeRegistry) -> Result<Self, String> {
        let path = dir.join(MANIFEST);
        let json =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let manifest = Manifest::parse(&json, types).map_err(|e| e.to_string())?;
        if manifest.bundled {
            return Err(format!(
                "{}: bundled is for easy-bizz's own extensions",
                manifest.id
            ));
        }
        if manifest.sandbox.runtime != Runtime::Rhai {
            return Err(format!(
                "{}: this kit runs sandbox.runtime rhai (QuickJS is not built yet)",
                manifest.id
            ));
        }
        let entry = manifest.sandbox.entry.clone().unwrap_or_default();
        let inside = Path::new(&entry)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        if !inside || !entry.ends_with(".rhai") {
            return Err(format!(
                "{}: sandbox.entry must be a .rhai file inside the package",
                manifest.id
            ));
        }
        let script = std::fs::read_to_string(dir.join(&entry))
            .map_err(|e| format!("{}: {entry}: {e}", manifest.id))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            manifest,
            entry,
            script,
        })
    }

    /// `<dir>/fixtures`.
    #[must_use]
    pub fn fixtures(&self) -> PathBuf {
        self.dir.join("fixtures")
    }
}

/// What `install` writes next to the installed files: `installed.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Installed {
    /// The extension id.
    pub id: String,
    /// Its version.
    pub version: String,
    /// SHA-256 of every installed file, by name.
    pub files: std::collections::BTreeMap<String, String>,
    /// When, RFC 3339.
    pub installed_at: String,
    /// The conformance report's verdict per check.
    pub conformance: std::collections::BTreeMap<String, String>,
}

/// The default extensions directory: `$EASY_BIZZ_EXTENSIONS_DIR`, else the
/// platform's data directory + `easy-bizz/extensions`.
#[must_use]
pub fn default_extensions_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("EASY_BIZZ_EXTENSIONS_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let data = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map_or(home, PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from)
    };
    data.join("easy-bizz").join("extensions")
}

/// Installs a tested package: copies the manifest, the entry script and the
/// README (not the fixtures) to `<into>/<id>/` and writes `installed.json`.
/// A previous install of the same id is replaced.
pub fn install(
    pkg: &Package,
    into: &Path,
    report: &crate::conformance::Report,
) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    if !report.ok {
        return Err(format!(
            "{} does not pass easy-bizz-ext test",
            pkg.manifest.id
        ));
    }
    let target = into.join(&pkg.manifest.id);
    let staging = into.join(format!(".{}.installing", pkg.manifest.id));
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let _ = std::fs::remove_dir_all(&staging);
    let mut files = std::collections::BTreeMap::new();
    let mut names = vec![MANIFEST.to_string(), pkg.entry.clone()];
    if pkg.dir.join("README.md").is_file() {
        names.push("README.md".into());
    }
    for name in names {
        let from = pkg.dir.join(&name);
        let to = staging.join(&name);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
        }
        let bytes = std::fs::read(&from).map_err(|e| io(&from, e))?;
        std::fs::write(&to, &bytes).map_err(|e| io(&to, e))?;
        let hex: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        files.insert(name, hex);
    }
    let installed = Installed {
        id: pkg.manifest.id.clone(),
        version: pkg.manifest.version.clone(),
        files,
        installed_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        conformance: report
            .checks
            .iter()
            .map(|c| (c.name.clone(), format!("{:?}", c.status).to_lowercase()))
            .collect(),
    };
    let meta = staging.join("installed.json");
    std::fs::write(
        &meta,
        serde_json::to_string_pretty(&installed).unwrap_or_default() + "\n",
    )
    .map_err(|e| io(&meta, e))?;
    if target.exists() {
        std::fs::remove_dir_all(&target).map_err(|e| io(&target, e))?;
    }
    std::fs::rename(&staging, &target).map_err(|e| io(&target, e))?;
    Ok(target)
}
