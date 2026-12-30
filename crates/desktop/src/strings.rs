//! The words the controls bring themselves (a calendar's buttons, a
//! field's "Pflichtfeld"). The controls speak English on their own.

use std::sync::LazyLock;

use indexmap::IndexMap;

use crate::lang::{self, Language};

static GERMAN: LazyLock<IndexMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/strings.de.json")).expect("strings.de.json")
});

/// For the app's language.
pub fn current() -> IndexMap<String, String> {
    match lang::current() {
        Language::German => GERMAN.clone(),
        Language::English => IndexMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use eui_core::generated::catalog::{STRING_DEFAULTS, STRING_IDS};

    use super::*;

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split('{')
            .skip(1)
            .filter_map(|rest| rest.split('}').next())
            .collect()
    }

    #[test]
    fn every_built_in_string_is_translated() {
        for (id, english) in STRING_IDS.iter().zip(STRING_DEFAULTS) {
            let german = GERMAN
                .get(*id)
                .unwrap_or_else(|| panic!("{id} is not translated"));
            assert_eq!(placeholders(german), placeholders(english), "{id}");
        }
        assert_eq!(GERMAN.len(), STRING_IDS.len());
    }
}
