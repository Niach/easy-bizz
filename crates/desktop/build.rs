//! The Windows `.exe`: icon (resource 1, which gpui also uses for the window)
//! and version details. Nothing on other systems.

use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The target's system, not the host's: this also runs in a cross build.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let var = |name: &str| env::var(name).unwrap_or_else(|e| panic!("{name}: {e}"));
    let icon = Path::new(&var("CARGO_MANIFEST_DIR")).join("../../packaging/icons/easy-bizz.ico");
    println!("cargo:rerun-if-changed={}", icon.display());

    let version = var("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"]
        .map(|part| var(&format!("CARGO_PKG_VERSION_{part}")))
        .join(",");
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040704B0"
    BEGIN
      VALUE "FileDescription", "easy-bizz"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "easy-bizz"
      VALUE "LegalCopyright", "Apache-2.0 OR MIT"
      VALUE "OriginalFilename", "easy-bizz.exe"
      VALUE "ProductName", "easy-bizz"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x407, 0x4B0
  END
END
"#,
        icon = icon.display().to_string().replace('\\', "/"),
    );
    let file = Path::new(&var("OUT_DIR")).join("easy-bizz.rc");
    fs::write(&file, rc).expect("write the resource script");
    embed_resource::compile(&file, embed_resource::NONE)
        .manifest_optional()
        .expect("compile the Windows resources");
}
