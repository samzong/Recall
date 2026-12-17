use std::fs;

use super::install_probe;
use crate::extension::{
    package_binary_path,
    source::{self, Source},
};

#[test]
fn catalog_consent_requires_the_original_local_record_and_binary() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    install_probe(root, "0.1.0").unwrap();
    let binary = package_binary_path(root, "probe", "0.1.0");
    let path = binary.with_file_name("manifest.json");
    let source = || source::recorded(root, "probe", "0.1.0");
    assert_eq!(source(), Some(Source::Catalog));

    let manifest = crate::extension::read_manifest(&binary).unwrap();
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(source(), None);
    install_probe(root, "0.1.0").unwrap();
    assert_eq!(source(), Some(Source::Catalog));

    fs::write(&binary, b"replacement").unwrap();
    assert_eq!(source(), None);
    assert!(install_probe(root, "0.1.0").is_err());
    assert_eq!(fs::read(&binary).unwrap(), b"replacement");
}
