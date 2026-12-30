//! How the program lies on this computer, and how another version takes its
//! place. In every case the old one is kept in [`Files::other`] until the new
//! one works, and what lies in place is always a whole program.
//!
//! [`Files::other`]: crate::Files

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Trouble, Version};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    /// The folder our setup installed into.
    Windows(PathBuf),
    /// The `.app`.
    Mac(PathBuf),
    /// The one file of an AppImage.
    AppImage(PathBuf),
    /// Nothing we may write to: a package of the system, a mounted disk
    /// image. The person installs updates.
    ByHand,
}

const EXE: &str = "easy-bizz.exe";
const APP: &str = "easy-bizz.app";
const APPIMAGE: &str = "easy-bizz.AppImage";
const IN_APP: &str = "Contents/MacOS/easy-bizz";

/// Whether something can be put into this folder.
fn writable(folder: &Path) -> bool {
    let probe = folder.join(format!(".easy-bizz-{}", std::process::id()));
    let done = fs::File::create_new(&probe).is_ok();
    let _ = fs::remove_file(&probe);
    done
}

impl Place {
    /// Where the running program lies.
    pub fn here() -> Self {
        let Ok(exe) = env::current_exe() else {
            return Place::ByHand;
        };
        let image = env::var_os("APPIMAGE").map(PathBuf::from);
        let mounted = env::var_os("APPDIR").map(PathBuf::from);
        Self::of(&exe, image.as_deref(), mounted.as_deref())
    }

    fn of(exe: &Path, image: Option<&Path>, mounted: Option<&Path>) -> Self {
        let found = if cfg!(windows) {
            Self::windows(exe)
        } else if cfg!(target_os = "macos") {
            Self::mac(exe)
        } else {
            Self::appimage(exe, image, mounted)
        };
        found.unwrap_or(Place::ByHand)
    }

    fn windows(exe: &Path) -> Option<Self> {
        let folder = exe.parent()?;
        let ours = exe.file_name()?.eq_ignore_ascii_case(EXE)
            && folder.join("uninstall.exe").is_file()
            && writable(folder);
        ours.then(|| Place::Windows(folder.into()))
    }

    fn mac(exe: &Path) -> Option<Self> {
        let app = exe.ancestors().nth(3)?;
        // A download that was never moved runs from a copy of the system's.
        let moved = !exe
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation");
        let ours = app.join(IN_APP) == exe
            && app.extension() == Some(OsStr::new("app"))
            && moved
            && writable(app.parent()?);
        ours.then(|| Place::Mac(app.into()))
    }

    /// `mounted` is where the image shows its files: the variables may have
    /// come from another AppImage that started this program.
    fn appimage(exe: &Path, image: Option<&Path>, mounted: Option<&Path>) -> Option<Self> {
        let (image, mounted) = (image?, mounted?);
        let ours = exe.starts_with(mounted) && image.is_file() && writable(image.parent()?);
        ours.then(|| Place::AppImage(image.into()))
    }

    /// The file of a release that updates it.
    pub fn file(&self, version: Version) -> Option<String> {
        match self {
            Place::Windows(_) => Some(format!("easy-bizz-{version}-x86_64-setup.exe")),
            Place::Mac(_) => Some(format!("easy-bizz-{version}-universal.dmg")),
            Place::AppImage(_) => Some(format!("easy-bizz-{version}-x86_64.AppImage")),
            Place::ByHand => None,
        }
    }

    /// The installed program.
    pub fn program(&self) -> Option<PathBuf> {
        match self {
            Place::Windows(folder) => Some(folder.join(EXE)),
            Place::Mac(app) => Some(app.join(IN_APP)),
            Place::AppImage(file) => Some(file.clone()),
            Place::ByHand => None,
        }
    }

    /// Keeps the installed program in `other`, and says which one installs
    /// the update: it must not be the one that is replaced.
    pub(crate) fn keep(&self, other: &Path) -> io::Result<Option<PathBuf>> {
        let copy = |from: &Path, name: &str| {
            fs::create_dir_all(other)?;
            let to = other.join(name);
            let new = other.join("new");
            fs::copy(from, &new)?;
            fs::rename(&new, &to)?;
            Ok(Some(to))
        };
        match self {
            Place::Windows(folder) => copy(&folder.join(EXE), EXE),
            Place::AppImage(file) => copy(file, APPIMAGE),
            // Both change places, and a Mac does not mind that one runs.
            Place::Mac(_) => Ok(self.program()),
            Place::ByHand => Ok(None),
        }
    }

    /// The program in `other`, if there is one.
    pub(crate) fn kept(&self, other: &Path) -> Option<PathBuf> {
        let program = match self {
            Place::Windows(_) => other.join(EXE),
            Place::Mac(_) => other.join(APP).join(IN_APP),
            Place::AppImage(_) => other.join(APPIMAGE),
            Place::ByHand => return None,
        };
        program.is_file().then_some(program)
    }

    /// Puts the release in `file` into place. After an error the old program
    /// is still there.
    pub(crate) fn replace(&self, file: &Path, other: &Path) -> crate::Result<()> {
        match self {
            Place::Windows(folder) => {
                let done = setup(file, folder);
                if done.is_err() {
                    let _ = self.back(other, None);
                }
                done
            }
            Place::Mac(app) => {
                unpack(file, other)?;
                exchange(&other.join(APP), app)
            }
            Place::AppImage(target) => Ok(put(file, target)?),
            Place::ByHand => Err(Trouble::Disk("nothing to replace".into())),
        }
    }

    /// Puts the old program back; `version` is what it is.
    pub(crate) fn back(&self, other: &Path, version: Option<Version>) -> crate::Result<()> {
        match self {
            Place::Windows(folder) => {
                put(&other.join(EXE), &folder.join(EXE))?;
                if let Some(version) = version {
                    // Where Windows lists the installed programs.
                    shown(version);
                }
                Ok(())
            }
            Place::Mac(app) => exchange(&other.join(APP), app),
            Place::AppImage(target) => Ok(put(&other.join(APPIMAGE), target)?),
            Place::ByHand => Ok(()),
        }
    }
}

/// `file` in the place of `target`, in one step.
fn put(file: &Path, target: &Path) -> io::Result<()> {
    let folder = target.parent().unwrap_or(Path::new("."));
    let new = folder.join(".easy-bizz-new");
    let done = (|| {
        fs::copy(file, &new)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
        }
        fs::OpenOptions::new().write(true).open(&new)?.sync_all()?;
        rename(&new, target)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

/// On Windows a virus scanner may hold a file for a moment.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut left = if cfg!(windows) { 20 } else { 0 };
    loop {
        match fs::rename(from, to) {
            Err(_) if left > 0 => {
                left -= 1;
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            done => return done,
        }
    }
}

#[cfg(windows)]
fn setup(file: &Path, folder: &Path) -> crate::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::time::Duration;
    // It refuses while something still has the program open: one that reads a
    // PDF needs a moment to end.
    let mut left = 10;
    loop {
        let mut target = std::ffi::OsString::from("/D=");
        target.push(folder);
        let mut setup = std::process::Command::new(file);
        // The last one, and never in quotes: so NSIS wants it.
        setup.arg("/S").raw_arg(target);
        let ended = crate::run::run(&mut setup, Duration::from_secs(600))?;
        match ended {
            Some(status) if status.success() => return Ok(()),
            Some(status) if status.code() == Some(1) && left > 0 => {
                left -= 1;
                std::thread::sleep(Duration::from_secs(1));
            }
            ended => return Err(Trouble::Disk(format!("setup: {ended:?}"))),
        }
    }
}

#[cfg(not(windows))]
fn setup(_: &Path, _: &Path) -> crate::Result<()> {
    Err(Trouble::Disk("a setup for Windows".into()))
}

#[cfg(windows)]
fn shown(version: Version) {
    const KEY: &str =
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.niach.easybizz";
    let mut reg = std::process::Command::new("reg.exe");
    reg.args(["add", KEY, "/v", "DisplayVersion", "/d"]);
    reg.arg(version.to_string()).arg("/f");
    let _ = crate::run::run(&mut reg, std::time::Duration::from_secs(20));
}

#[cfg(not(windows))]
fn shown(_: Version) {}

/// The app in the disk image `file`, as `other/easy-bizz.app`.
#[cfg(target_os = "macos")]
fn unpack(file: &Path, other: &Path) -> crate::Result<()> {
    use std::process::Command;
    use std::time::Duration;
    let run = |command: &mut Command| {
        let what = format!("{:?}", command.get_program());
        match crate::run::run(command, Duration::from_secs(300))? {
            Some(status) if status.success() => Ok(()),
            ended => Err(Trouble::Disk(format!("{what}: {ended:?}"))),
        }
    };
    let app = other.join(APP);
    match fs::remove_dir_all(&app) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => fs::create_dir_all(other)?,
    }
    let disk = other.join("disk");
    fs::create_dir_all(&disk)?;
    let mut attach = Command::new("/usr/bin/hdiutil");
    attach.args([
        "attach",
        "-nobrowse",
        "-readonly",
        "-noautoopen",
        "-mountpoint",
    ]);
    run(attach.arg(&disk).arg(file))?;
    let mut copy = Command::new("/usr/bin/ditto");
    let copied = run(copy.arg(disk.join(APP)).arg(&app));
    let mut detach = Command::new("/usr/bin/hdiutil");
    let _ = run(detach.arg("detach").arg(&disk).arg("-force"));
    let _ = fs::remove_dir(&disk);
    copied?;
    // Whole, as it was signed.
    let mut verify = Command::new("/usr/bin/codesign");
    run(verify.args(["--verify", "--strict", "--deep"]).arg(&app))
}

#[cfg(not(target_os = "macos"))]
fn unpack(_: &Path, _: &Path) -> crate::Result<()> {
    Err(Trouble::Disk("an app for a Mac".into()))
}

/// Two apps change places, in one step.
#[cfg(target_os = "macos")]
fn exchange(one: &Path, two: &Path) -> crate::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, one, CWD, two, RenameFlags::EXCHANGE)
        .map_err(|e| Trouble::Disk(format!("{} cannot be replaced: {e}", two.display())))
}

#[cfg(not(target_os = "macos"))]
fn exchange(_: &Path, _: &Path) -> crate::Result<()> {
    Err(Trouble::Disk("an app for a Mac".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mac_app_is_found_around_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Meine Programme/easy-bizz.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        assert_eq!(Place::mac(&app.join(IN_APP)), Some(Place::Mac(app.clone())));
        // Built with cargo, or from a translocated copy.
        assert_eq!(Place::mac(Path::new("/x/target/debug/easy-bizz")), None);
        let moved = dir.path().join("AppTranslocation/1/d/easy-bizz.app");
        fs::create_dir_all(moved.join("Contents/MacOS")).unwrap();
        assert_eq!(Place::mac(&moved.join(IN_APP)), None);
    }

    #[test]
    fn an_appimage_is_its_own_only() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("easy-bizz-0.1.6-x86_64.AppImage");
        fs::write(&image, "").unwrap();
        let mounted = Path::new("/tmp/.mount_easyXY");
        let exe = mounted.join("usr/bin/easy-bizz");
        let of = |exe: &Path| Place::appimage(exe, Some(&image), Some(mounted));
        assert_eq!(of(&exe), Some(Place::AppImage(image.clone())));
        // The .deb, started by a program that is an AppImage.
        assert_eq!(of(Path::new("/usr/bin/easy-bizz")), None);
        assert_eq!(Place::appimage(&exe, None, None), None);
    }

    #[test]
    fn on_windows_only_what_our_setup_installed() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(EXE);
        assert_eq!(Place::windows(&exe), None);
        fs::write(dir.path().join("uninstall.exe"), "").unwrap();
        assert_eq!(
            Place::windows(&exe),
            Some(Place::Windows(dir.path().into()))
        );
        assert_eq!(Place::windows(&dir.path().join("other.exe")), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn two_apps_change_places() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.app"), dir.path().join("b.app"));
        for app in [&a, &b] {
            fs::create_dir(app).unwrap();
            fs::write(app.join("name"), app.to_str().unwrap()).unwrap();
        }
        exchange(&a, &b).unwrap();
        assert_eq!(
            fs::read_to_string(a.join("name")).unwrap(),
            b.to_str().unwrap()
        );
        assert_eq!(
            fs::read_to_string(b.join("name")).unwrap(),
            a.to_str().unwrap()
        );
        assert!(exchange(&dir.path().join("none"), &a).is_err());
        assert!(a.exists());
    }
}
