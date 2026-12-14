//! The port implementations on their own.

use std::collections::BTreeSet;

use vault::hotfolder::{FsHotfolder, Hotfolder};
use vault::keys::{AeadKeyWrap, ContentKey, KeyWrap};
use vault::model::BlobId;
use vault::ocr::{OcrModel, StubOcr};
use vault::search::{MemoryIndex, SearchIndex};
use vault::store::{BlobStore, FsBlobStore, MemoryBlobStore};
use vault::{Guid, Sha256, SpaceId};

fn store_roundtrip(store: &mut dyn BlobStore) {
    let a = store.put(b"hello").unwrap();
    assert_eq!(a, BlobId(Sha256::of(b"hello")));
    assert_eq!(store.put(b"hello").unwrap(), a, "content-addressed");
    assert_eq!(store.get(&a).unwrap(), b"hello");
    assert!(store.contains(&a));
    store.remove(&a).unwrap();
    assert!(!store.contains(&a));
    assert!(store.get(&a).is_err());
    store.remove(&a).unwrap();
}

#[test]
fn memory_store() {
    store_roundtrip(&mut MemoryBlobStore::default());
}

#[test]
fn fs_store_detects_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = FsBlobStore::open(dir.path()).unwrap();
    store_roundtrip(&mut store);

    let id = store.put(b"original").unwrap();
    let hex = id.0.hex();
    let path = dir.path().join(&hex[..2]).join(&hex[2..]);
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    std::fs::write(&path, b"changed").unwrap();
    assert!(store.get(&id).is_err());
}

#[test]
fn key_wrap_is_bound_to_holder_and_space() {
    let owner = AeadKeyWrap::generate("owner");
    let other = AeadKeyWrap::generate("other");
    let key = ContentKey::generate();
    let space = SpaceId::new();
    let wrapped = owner.wrap(&key, space).unwrap();
    assert_eq!(owner.unwrap(&wrapped, space).unwrap(), key);
    assert!(other.unwrap(&wrapped, space).is_err());
    assert!(owner.unwrap(&wrapped, SpaceId::new()).is_err());

    let sealed = key.seal(b"data", b"aad");
    assert_ne!(&sealed[13..], b"data");
    assert_eq!(key.open(&sealed, b"aad").unwrap(), b"data");
    assert!(key.open(&sealed, b"other aad").is_err());
    assert!(ContentKey::generate().open(&sealed, b"aad").is_err());
    // Two seals of the same data differ (random nonce).
    assert_ne!(key.seal(b"data", b"aad"), sealed);
    assert_eq!(format!("{key:?}"), "ContentKey(…)");
}

#[test]
fn search_index_prefix_and_space_filter() {
    let mut idx = MemoryIndex::default();
    let (s1, s2) = (SpaceId::new(), SpaceId::new());
    let (a, b) = (Guid::new(), Guid::new());
    idx.index(a, s1, "Rechnung Muster GmbH 119,00 EUR");
    idx.index(b, s2, "Rechnung Beispiel AG");
    let both: BTreeSet<_> = [s1, s2].into();
    assert_eq!(idx.search("rechnung", &both).len(), 2);
    assert_eq!(idx.search("Mus", &both), vec![a]);
    assert_eq!(idx.search("rechnung beispiel", &both), vec![b]);
    assert!(idx.search("rechnung", &[s1].into()).iter().all(|g| *g == a));
    idx.remove(a);
    assert!(idx.search("muster", &both).is_empty());
    assert!(idx.search("", &both).is_empty());
}

#[test]
fn stub_ocr_reads_text_only() {
    assert_eq!(
        StubOcr.recognise(b"Hallo", "text/plain").unwrap().text,
        "Hallo"
    );
    assert!(StubOcr.recognise(b"%PDF", "application/pdf").is_none());
}

#[test]
fn hotfolder_skips_partial_and_hidden_files() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["b.xml", "a.xml", ".hidden", "c.xml.part", "d.tmp", "e~"] {
        std::fs::write(dir.path().join(name), name).unwrap();
    }
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let items = FsHotfolder::new(dir.path()).scan().unwrap();
    let names: BTreeSet<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["a.xml", "b.xml"].into());
    assert_eq!(items[0].read().unwrap(), items[0].name.as_bytes());
}
