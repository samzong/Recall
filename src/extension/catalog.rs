use anyhow::{Context, Result, anyhow, bail};

use super::{Catalog, CatalogExtension, SelectedExtension, semver_key, target_triple, transport};

const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/samzong/Recall/main/extensions/catalog.json";

pub(super) fn fetch_catalog() -> Result<Catalog> {
    let mut response =
        ureq::get(CATALOG_URL).call().with_context(|| format!("failed to fetch {CATALOG_URL}"))?;
    let body = response.body_mut().read_to_string().context("failed to read catalog")?;
    let catalog: Catalog = serde_json::from_str(&body).context("invalid extension catalog JSON")?;
    if catalog.schema != 1 {
        bail!("unsupported extension catalog schema {}", catalog.schema);
    }
    Ok(catalog)
}

pub(super) fn select_latest(name: &str, catalog: &Catalog) -> Result<SelectedExtension> {
    let extension = catalog
        .extensions
        .get(name)
        .ok_or_else(|| anyhow!("unknown official extension: {name}"))?;
    select_latest_from_extension(name, extension)
}

pub(super) fn select_latest_from_extension(
    name: &str,
    extension: &CatalogExtension,
) -> Result<SelectedExtension> {
    let target_triple = target_triple()?;
    let current_recall = semver_key(env!("CARGO_PKG_VERSION"))?;
    let mut selected: Option<(semver::Version, SelectedExtension)> = None;

    for (version, info) in &extension.versions {
        if info.protocol > crate::PROTOCOL_VERSION
            || info.transport_version.is_some_and(|version| version != transport::VERSION)
        {
            continue;
        }
        let Ok(min_recall) = semver_key(&info.min_recall) else {
            continue;
        };
        if min_recall > current_recall {
            continue;
        }
        let Some(target) = info.targets.get(&target_triple) else {
            continue;
        };
        let key = semver_key(version)?;
        let candidate = SelectedExtension {
            version: version.clone(),
            description: extension.description.clone(),
            protocol: info.protocol,
            min_recall: info.min_recall.clone(),
            transport_version: info.transport_version,
            target: target.clone(),
        };
        if selected.as_ref().is_none_or(|(selected_key, _)| key > *selected_key) {
            selected = Some((key, candidate));
        }
    }

    selected
        .map(|(_, selected)| selected)
        .ok_or_else(|| anyhow!("no compatible release for extension {name} on {target_triple}"))
}
