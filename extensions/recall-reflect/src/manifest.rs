use serde_json::{Value, json};

pub fn manifest_json() -> Value {
    json!({
        "name": "reflect",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": 2,
        "min_recall": "1.0.0-rc.1"
    })
}

#[cfg(test)]
mod tests {
    use super::manifest_json;

    #[test]
    fn manifest_matches_extension_contract() {
        let manifest = manifest_json();
        assert_eq!(manifest["name"], "reflect");
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(manifest["protocol"], 2);
        assert_eq!(manifest["min_recall"], "1.0.0-rc.1");
    }
}
