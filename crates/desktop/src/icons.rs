//! Every icon name of the genUI catalog resolves to a drawing.
//!
//! A surface names an icon by concept (`ui-delete`) or by Lucide name
//! (`trash`). `assets/icons/concepts.json` maps the concepts, and the few
//! Lucide names gpui-kit's newer set renamed, to a file of gpui-kit's
//! bundled Lucide set ([`AllAssets`]); the `progress-*` glyphs Lucide does
//! not have are ours. Third-party marks of the catalog (`os-*`, `brand-*`)
//! get a neutral stand-in: the app ships nobody's logo.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use gpui::{AssetSource, Result, SharedString};
use gpui_component_assets::AllAssets;

static CONCEPTS: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/icons/concepts.json")).expect("concepts.json")
});

macro_rules! own_icons {
    ($($name:literal),* $(,)?) => {
        &[$((
            concat!("icons/", $name, ".svg"),
            include_bytes!(concat!("../assets/icons/", $name, ".svg")),
        )),*]
    };
}

const OWN: &[(&str, &[u8])] = own_icons![
    "progress-1-4",
    "progress-2-4",
    "progress-3-4",
    "progress-1-5",
    "progress-2-5",
    "progress-3-5",
    "progress-4-5",
];

/// The asset path of a catalog icon name; `None` = no such icon.
pub fn path(name: &str) -> Option<SharedString> {
    let file = CONCEPTS.get(name).map_or(name, String::as_str);
    let path = format!("icons/{file}.svg");
    let known = OWN.iter().any(|(own, _)| *own == path) || AllAssets::get(&path).is_some();
    known.then(|| path.into())
}

/// The app's asset source: gpui-kit's icons plus our own.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match OWN.iter().find(|(own, _)| *own == path) {
            Some((_, svg)) => Ok(Some(Cow::Borrowed(*svg))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut entries = AllAssets.list(path)?;
        entries.extend(
            OWN.iter()
                .filter(|(own, _)| own.starts_with(path))
                .map(|(own, _)| SharedString::from(*own)),
        );
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use eui_core::generated::catalog::{BUILTIN_ICON_NAMES, ICON_NAMES};

    use super::*;

    #[test]
    fn every_catalog_icon_has_a_drawing() {
        let missing: Vec<&str> = ICON_NAMES
            .iter()
            .chain(BUILTIN_ICON_NAMES)
            .copied()
            .filter(|name| {
                path(name)
                    .is_none_or(|p| !matches!(Assets.load(&p), Ok(Some(svg)) if !svg.is_empty()))
            })
            .collect();
        assert!(missing.is_empty(), "icons without a drawing: {missing:?}");
        assert_eq!(path("no-such-icon"), None);
    }
}
