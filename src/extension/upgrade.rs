use std::cell::OnceCell;
use std::path::Path;

use anyhow::{Result, anyhow, bail};

use super::{
    Catalog, Source, extension_root, fetch_catalog, install_selected, load_installed_state,
    select_latest, semver_key, source, validate_extension_name,
};

pub(crate) fn run_upgrade(name: Option<String>) -> Result<()> {
    let root = extension_root()?;
    let _lock = source::lock(&root)?;
    let state = load_installed_state(&root)?;
    if state.extensions.is_empty() {
        println!("No installed extensions.");
        return Ok(());
    }

    let names = if let Some(name) = name {
        validate_extension_name(&name)?;
        if !state.extensions.contains_key(&name) {
            bail!("extension is not installed: {name}");
        }
        vec![name]
    } else {
        state.extensions.keys().cloned().collect()
    };

    let catalog = OnceCell::new();
    let mut failed = 0;
    for name in names {
        let version = &state.extensions[&name].version;
        let result = upgrade_one(&root, &name, version, &catalog);
        if let Err(error) = result {
            eprintln!("Failed to upgrade {name}: {error:#}");
            failed += 1;
        }
    }
    if failed > 0 {
        bail!("Extension upgrades failed: {failed}");
    }
    Ok(())
}

fn upgrade_one(
    root: &Path,
    name: &str,
    version: &str,
    catalog: &OnceCell<Result<Catalog>>,
) -> Result<()> {
    validate_extension_name(name)?;
    semver_key(version)?;
    match source::recorded(root, name, version) {
        Some(Source::Archive) => {
            println!(
                "Skipped {name}. To update it, run recall ext install {name} --from-archive <PATH>."
            );
        }
        None => {
            println!(
                "Skipped {name}. The installation source is unknown. To use the catalog, run recall ext install {name}."
            );
        }
        Some(Source::Catalog) => {
            let catalog =
                catalog.get_or_init(fetch_catalog).as_ref().map_err(|err| anyhow!("{err:#}"))?;
            let selected = select_latest(name, catalog)?;
            if semver_key(&selected.version)? <= semver_key(version)? {
                println!("{name} {version} is already up to date");
            } else {
                install_selected(root, name, &selected)?;
            }
        }
    }
    Ok(())
}
