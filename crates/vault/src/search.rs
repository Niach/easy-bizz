//! The `search.index` port: full-text search over document fields and text.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Guid, SpaceId};

/// A full-text index.
pub trait SearchIndex: Send {
    /// (Re)indexes a document's text.
    fn index(&mut self, guid: Guid, space: SpaceId, text: &str);
    /// Drops a document.
    fn remove(&mut self, guid: Guid);
    /// Documents containing every term of `query` (prefix match per term),
    /// limited to `spaces`.
    fn search(&self, query: &str, spaces: &BTreeSet<SpaceId>) -> Vec<Guid>;
}

/// Lower-cased alphanumeric words.
pub fn tokens(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// An in-memory inverted index.
#[derive(Debug, Default)]
pub struct MemoryIndex {
    terms: BTreeMap<String, BTreeSet<Guid>>,
    docs: BTreeMap<Guid, (SpaceId, BTreeSet<String>)>,
}

impl SearchIndex for MemoryIndex {
    fn index(&mut self, guid: Guid, space: SpaceId, text: &str) {
        self.remove(guid);
        let words: BTreeSet<String> = tokens(text).collect();
        for w in &words {
            self.terms.entry(w.clone()).or_default().insert(guid);
        }
        self.docs.insert(guid, (space, words));
    }

    fn remove(&mut self, guid: Guid) {
        if let Some((_, words)) = self.docs.remove(&guid) {
            for w in words {
                if let Some(set) = self.terms.get_mut(&w) {
                    set.remove(&guid);
                    if set.is_empty() {
                        self.terms.remove(&w);
                    }
                }
            }
        }
    }

    fn search(&self, query: &str, spaces: &BTreeSet<SpaceId>) -> Vec<Guid> {
        let mut result: Option<BTreeSet<Guid>> = None;
        for q in tokens(query) {
            let hits: BTreeSet<Guid> = self
                .terms
                .range(q.clone()..)
                .take_while(|(t, _)| t.starts_with(&q))
                .flat_map(|(_, g)| g.iter().copied())
                .collect();
            result = Some(match result {
                None => hits,
                Some(r) => r.intersection(&hits).copied().collect(),
            });
        }
        result
            .unwrap_or_default()
            .into_iter()
            .filter(|g| self.docs.get(g).is_some_and(|(s, _)| spaces.contains(s)))
            .collect()
    }
}
