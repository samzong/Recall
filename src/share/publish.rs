mod provider;
pub(super) use provider::deploy_pages;
use provider::*;

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};

use crate::config::{AppConfig, ShareConfig};
use crate::types::{Message, Session, SessionEventRecord, SessionUsageEventRecord};

use super::assets::{HEADERS, ROBOTS};
use super::inventory::parse_bundle_sessions_meta;
use super::meta::collect_session_display_meta;
use super::render::{
    BundledSessionInput, ShareRenderOptions, render_bundle_html, render_bundle_html_with_active,
    render_session_preview_html, share_id_for_session,
};

const PROVIDER_CLOUDFLARE_PAGES: &str = "cloudflare-pages";
const PAGES_PROJECT_NAME_FIELD: &str = "Project Name";
const PAGES_PROJECT_DOMAINS_FIELD: &str = "Project Domains";
const MAX_PAGES_ASSET_BYTES: usize = 25 * 1024 * 1024;
const PUBLISH_DIR_MARKER: &str = ".recall-share";
const PUBLISH_DIR_MARKER_CONTENT: &str = "Recall-managed share directory\n";
const LEGACY_HEADERS: &str = "/*\n  X-Robots-Tag: noindex, nofollow\n  X-Frame-Options: DENY\n  X-Content-Type-Options: nosniff\n  Referrer-Policy: no-referrer\n";
const SHARE_HTML_PREFIX: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex,nofollow\">";
const SHARE_HTML_SIGNATURES: [&str; 3] = [
    "body{margin:0;background:#f6f7f9;color:#17181c;font:15px/1.6",
    "--page-bg: #F5F5F7;\n  --content-bg: #FFFFFF;",
    "--page-bg:#FAF9F6;--surface:#FFFFFF;--user-surface:#FFFFFF;",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BundleDiff {
    pub(crate) added: Vec<String>,
    pub(crate) removed: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PublishBundleResult {
    pub(crate) url: String,
    pub(crate) session_count: usize,
    pub(crate) bundle_diff: Option<BundleDiff>,
}

#[derive(Debug, Clone)]
pub(crate) struct SharePreview {
    pub(crate) secret_warnings: Vec<super::secrets::SecretWarning>,
    pub(crate) provider: String,
    pub(crate) project_name: String,
    pub(crate) project_domain: String,
    pub(crate) publish_dir: PathBuf,
    pub(crate) file_path: PathBuf,
    pub(crate) share_id: String,
    pub(crate) url: String,
    pub(crate) html_bytes: usize,
    pub(crate) bundle_diff: Option<BundleDiff>,
}

pub(crate) fn default_project_name() -> String {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("recall-share-{}", &suffix[..6])
}

pub(crate) fn default_publish_dir() -> Result<PathBuf> {
    if let Some(dir) = crate::dirs::data_local_dir().or_else(crate::dirs::data_dir) {
        return Ok(dir.join("recall").join("share-pages"));
    }
    let home = crate::dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    Ok(home.join(".local").join("share").join("recall").join("share-pages"))
}

pub(crate) fn expand_path(path: &str) -> PathBuf {
    if path == "~" {
        return crate::dirs::home_dir().unwrap_or_else(|| PathBuf::from(path));
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = crate::dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

pub(crate) fn preflight_cloudflare_pages() -> Result<()> {
    ensure_wrangler_available()?;
    ensure_wrangler_login()?;
    list_pages_projects()?;
    Ok(())
}

pub(crate) fn init_cloudflare_pages(
    config: &mut AppConfig,
    project_name: String,
    publish_dir: &Path,
) -> Result<()> {
    validate_project_name(&project_name)?;
    ensure_wrangler_available()?;
    ensure_wrangler_login()?;
    ensure_pages_project(&project_name)?;
    let project_domain = resolve_pages_project_domain(&project_name)?;
    init_publish_dir(publish_dir)?;
    config.share = Some(ShareConfig {
        provider: PROVIDER_CLOUDFLARE_PAGES.to_string(),
        project_name,
        project_domain,
        publish_dir: publish_dir.to_string_lossy().to_string(),
    });
    config.save()
}

pub(crate) fn create_session_preview(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
    usage_events: &[SessionUsageEventRecord],
) -> Result<tempfile::NamedTempFile> {
    let display_meta = collect_session_display_meta(session, usage_events);
    let html = render_session_preview_html(session, messages, events, &display_meta);
    write_temp_preview_html(&html)
}

pub(crate) fn create_bundle_preview(
    sessions: &[BundledSessionInput],
) -> Result<tempfile::NamedTempFile> {
    create_bundle_preview_for(sessions, None)
}

pub(crate) fn create_bundle_preview_for(
    sessions: &[BundledSessionInput],
    active_session_id: Option<&str>,
) -> Result<tempfile::NamedTempFile> {
    let html = render_bundle_html_with_active(sessions, None, false, active_session_id)?;
    write_temp_preview_html(&html)
}

fn write_temp_preview_html(html: &str) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix("recall-preview-")
        .suffix(".html")
        .tempfile()
        .context("failed to create temporary preview")?;
    file.write_all(html.as_bytes()).context("failed to write temporary preview")?;
    file.flush().context("failed to flush temporary preview")?;
    Ok(file)
}

pub(crate) fn open_preview_file(path: &Path) -> Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    let path_arg = path.as_os_str();
    let status = if cfg!(target_os = "macos") {
        Command::new("open")
            .arg(path_arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    } else if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    } else {
        Command::new("xdg-open")
            .arg(path_arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    }
    .map_err(|e| anyhow!("failed to open browser for {}: {e}", path.display()))?;
    if status.success() {
        Ok(())
    } else {
        bail!("failed to open browser for {}", path.display());
    }
}

pub(crate) fn preview_bundle_with_options(
    config: &AppConfig,
    sessions: &[BundledSessionInput],
    options: &ShareRenderOptions,
) -> Result<SharePreview> {
    let (preview, _) = build_bundle_publish_preview(config, sessions, options)?;
    Ok(preview)
}

pub(crate) fn dry_run_bundle_to_output(
    config: &AppConfig,
    sessions: &[BundledSessionInput],
    options: &ShareRenderOptions,
    output: &Path,
) -> Result<SharePreview> {
    let tldr = options.tldr_markdown.as_deref().map(str::trim).filter(|tldr| !tldr.is_empty());
    let html = render_bundle_html(sessions, tldr, true)?;
    let secret_warnings = check_bundle_secrets(sessions, options, &html)?;
    if html.len() > MAX_PAGES_ASSET_BYTES {
        bail!(
            "session page is {} bytes ({} sessions), which exceeds Cloudflare Pages' {} byte (25 MiB) asset limit",
            html.len(),
            sessions.len(),
            MAX_PAGES_ASSET_BYTES
        );
    }
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    super::write_asset(output, html.as_bytes())
        .with_context(|| format!("failed to write {}", output.display()))?;

    let primary = &sessions[0].session;
    let share_id = share_id_for_session(primary);
    if let Some(share) = config.share.as_ref()
        && share.provider == PROVIDER_CLOUDFLARE_PAGES
        && validate_project_name(&share.project_name).is_ok()
    {
        let project_domain = configured_project_domain(share).unwrap_or_default();
        let publish_dir = expand_path(&share.publish_dir);
        let existing_file = publish_dir.join(format!("{share_id}.html"));
        let bundle_diff = compute_bundle_diff(&existing_file, primary, sessions);
        let url = if project_domain.is_empty() {
            String::new()
        } else {
            share_page_url(&project_domain, &share_id)
        };
        return Ok(SharePreview {
            secret_warnings,
            provider: share.provider.clone(),
            project_name: share.project_name.clone(),
            project_domain,
            publish_dir,
            file_path: output.to_path_buf(),
            share_id,
            url,
            html_bytes: html.len(),
            bundle_diff,
        });
    }

    Ok(SharePreview {
        secret_warnings,
        provider: PROVIDER_CLOUDFLARE_PAGES.to_string(),
        project_name: String::new(),
        project_domain: String::new(),
        publish_dir: PathBuf::new(),
        file_path: output.to_path_buf(),
        share_id,
        url: String::new(),
        html_bytes: html.len(),
        bundle_diff: None,
    })
}

pub(crate) struct PreparedBundlePublish {
    pub(crate) preview: SharePreview,
    html: String,
}

pub(crate) fn prepare_bundle_publish(
    config: &AppConfig,
    sessions: &[BundledSessionInput],
    options: &ShareRenderOptions,
) -> Result<PreparedBundlePublish> {
    let (preview, html) = build_bundle_publish_preview(config, sessions, options)?;
    Ok(PreparedBundlePublish { preview, html })
}

pub(super) fn lock_deployment(project: &str) -> Result<fs::File> {
    validate_project_name(project)?;
    let path = wrangler_work_dir()?.join(format!("deploy-{project}.lock"));
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    lock.lock().with_context(|| format!("cannot lock {}", path.display()))?;
    Ok(lock)
}

pub(crate) fn publish_prepared_bundle(
    prepared: PreparedBundlePublish,
    session_count: usize,
) -> Result<PublishBundleResult> {
    let PreparedBundlePublish { preview, html } = prepared;
    let _lock = lock_deployment(&preview.project_name)?;
    init_publish_dir(&preview.publish_dir)?;
    super::write_asset(&preview.file_path, html)
        .with_context(|| format!("failed to write {}", preview.file_path.display()))?;
    deploy_pages(&preview.publish_dir, &preview.project_name)?;
    Ok(PublishBundleResult { url: preview.url, session_count, bundle_diff: preview.bundle_diff })
}

pub(crate) fn publish_bundle_with_options(
    config: &AppConfig,
    sessions: &[BundledSessionInput],
    options: &ShareRenderOptions,
) -> Result<PublishBundleResult> {
    publish_prepared_bundle(prepare_bundle_publish(config, sessions, options)?, sessions.len())
}

pub(super) fn require_share_config(config: &AppConfig) -> Result<&ShareConfig> {
    let share = config
        .share
        .as_ref()
        .ok_or_else(|| anyhow!("sharing is not initialized; run `recall share init` first"))?;
    if share.provider != PROVIDER_CLOUDFLARE_PAGES {
        bail!("unsupported share provider '{}'", share.provider);
    }
    validate_project_name(&share.project_name)?;
    Ok(share)
}

pub(super) fn share_page_url(project_domain: &str, share_id: &str) -> String {
    format!("https://{project_domain}/{share_id}")
}

fn html_is_recall_share_page(html: &str) -> bool {
    html.starts_with(SHARE_HTML_PREFIX)
        && SHARE_HTML_SIGNATURES.iter().any(|signature| html.contains(signature))
        && html.ends_with("</body></html>")
}

fn compute_bundle_diff(
    existing_path: &Path,
    primary: &Session,
    sessions: &[BundledSessionInput],
) -> Option<BundleDiff> {
    if !existing_path.is_file() {
        return None;
    }
    let existing_html = fs::read_to_string(existing_path).ok()?;
    if !html_is_recall_share_page(&existing_html) {
        return None;
    }
    let prior_keys: Vec<String> = parse_bundle_sessions_meta(&existing_html)
        .unwrap_or_else(|| vec![format!("{}:{}", primary.source, primary.source_id)]);
    let next_keys: Vec<String> =
        sessions.iter().map(|s| format!("{}:{}", s.session.source, s.session.source_id)).collect();
    let prior_set: HashSet<&str> = prior_keys.iter().map(String::as_str).collect();
    let next_set: HashSet<&str> = next_keys.iter().map(String::as_str).collect();
    let added: Vec<String> =
        next_keys.iter().filter(|k| !prior_set.contains(k.as_str())).cloned().collect();
    let removed: Vec<String> =
        prior_keys.iter().filter(|k| !next_set.contains(k.as_str())).cloned().collect();
    if added.is_empty() && removed.is_empty() { None } else { Some(BundleDiff { added, removed }) }
}

pub(super) fn build_bundle_publish_preview(
    config: &AppConfig,
    sessions: &[BundledSessionInput],
    options: &ShareRenderOptions,
) -> Result<(SharePreview, String)> {
    let tldr = options.tldr_markdown.as_deref().map(str::trim).filter(|tldr| !tldr.is_empty());
    let html = render_bundle_html(sessions, tldr, true)?;
    let secret_warnings = check_bundle_secrets(sessions, options, &html)?;
    let share = require_share_config(config)?;
    let project_domain = configured_project_domain(share)?;
    let publish_dir = expand_path(&share.publish_dir);
    let primary = &sessions[0].session;
    let share_id = share_id_for_session(primary);
    if html.len() > MAX_PAGES_ASSET_BYTES {
        bail!(
            "session page is {} bytes ({} sessions), which exceeds Cloudflare Pages' {} byte (25 MiB) asset limit",
            html.len(),
            sessions.len(),
            MAX_PAGES_ASSET_BYTES
        );
    }
    let file_path = publish_dir.join(format!("{share_id}.html"));
    let bundle_diff = compute_bundle_diff(&file_path, primary, sessions);
    Ok((
        SharePreview {
            secret_warnings,
            provider: share.provider.clone(),
            project_name: share.project_name.clone(),
            project_domain: project_domain.clone(),
            publish_dir,
            file_path,
            share_id: share_id.clone(),
            url: share_page_url(&project_domain, &share_id),
            html_bytes: html.len(),
            bundle_diff,
        },
        html,
    ))
}

pub(super) fn configured_project_domain(share: &ShareConfig) -> Result<String> {
    if share.project_domain.is_empty() {
        resolve_pages_project_domain(&share.project_name).with_context(|| {
            format!(
                "share config is missing project_domain and Cloudflare Pages project '{}' \
                 was not found in the current account; run `recall share init` to \
                 create or select a Pages project",
                share.project_name
            )
        })
    } else {
        Ok(share.project_domain.clone())
    }
}

pub(super) fn ensure_readable_publish_dir(publish_dir: &Path) -> Result<bool> {
    if !publish_dir.exists() {
        return Ok(false);
    }
    if publish_dir_is_unmanaged(publish_dir, publish_dir_has_marker(publish_dir))? {
        bail!("publish directory {} is not managed by Recall", publish_dir.display());
    }
    Ok(true)
}

fn publish_dir_has_marker(publish_dir: &Path) -> bool {
    let marker = publish_dir.join(PUBLISH_DIR_MARKER);
    fs::read_to_string(&marker).is_ok_and(|contents| contents == PUBLISH_DIR_MARKER_CONTENT)
}

pub(super) fn init_publish_dir(publish_dir: &Path) -> Result<()> {
    fs::create_dir_all(publish_dir)
        .with_context(|| format!("failed to create {}", publish_dir.display()))?;
    let managed = publish_dir_has_marker(publish_dir);
    if publish_dir_is_unmanaged(publish_dir, managed)? {
        bail!(
            "publish directory {} is not managed by Recall; choose an empty directory",
            publish_dir.display()
        );
    }
    if !managed {
        super::write_asset(publish_dir.join(PUBLISH_DIR_MARKER), PUBLISH_DIR_MARKER_CONTENT)?;
    }
    super::write_asset(publish_dir.join("_headers"), HEADERS)?;
    super::write_asset(publish_dir.join("robots.txt"), ROBOTS)?;
    Ok(())
}

fn publish_dir_is_unmanaged(publish_dir: &Path, managed: bool) -> Result<bool> {
    let mut has_entries = false;
    let mut has_headers = false;
    let mut has_robots = false;
    for entry in fs::read_dir(publish_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Ok(true);
        }
        has_entries = true;
        match entry.file_name().to_str() {
            Some(PUBLISH_DIR_MARKER) if managed => {}
            Some("_headers") => {
                let contents = fs::read_to_string(entry.path())?;
                if contents != HEADERS && contents != LEGACY_HEADERS {
                    return Ok(true);
                }
                has_headers = true;
            }
            Some("robots.txt") => {
                if fs::read_to_string(entry.path())? != ROBOTS {
                    return Ok(true);
                }
                has_robots = true;
            }
            #[expect(
                clippy::case_sensitive_file_extension_comparisons,
                reason = "Only lowercase .html files qualify for cleanup"
            )]
            Some(name) if name.ends_with(".html") => {
                let html = fs::read_to_string(entry.path())?;
                if !html_is_recall_share_page(&html) {
                    return Ok(true);
                }
            }
            _ => return Ok(true),
        }
    }
    Ok(!managed && has_entries && !(has_headers && has_robots))
}

#[cfg(test)]
mod tests;

fn check_bundle_secrets(
    sessions: &[BundledSessionInput],
    options: &ShareRenderOptions,
    html: &str,
) -> Result<Vec<super::secrets::SecretWarning>> {
    anyhow::ensure!(!sessions.is_empty(), "cannot share an empty session bundle");
    let mut warnings = sessions
        .iter()
        .enumerate()
        .flat_map(|(index, item)| {
            let mut warnings = super::secrets::scan_session(
                &item.session,
                &item.messages,
                &item.events,
                if index == 0 { options.tldr_markdown.as_deref() } else { None },
            );
            for text in [
                Some(item.session.source.as_str()),
                Some(item.session.source_id.as_str()),
                Some(item.display_title.as_str()),
                item.role_label.as_deref(),
            ]
            .into_iter()
            .flatten()
            .chain(item.display_meta.models.iter().map(String::as_str))
            .chain(item.display_meta.thinking_depths.iter().map(String::as_str))
            {
                for warning in super::secrets::scan_output(&item.session.id, text) {
                    if let Some(existing) =
                        warnings.iter_mut().find(|existing| existing.rule_id == warning.rule_id)
                    {
                        existing.count += warning.count;
                    } else {
                        warnings.push(warning);
                    }
                }
            }
            warnings
        })
        .collect::<Vec<_>>();
    let artifact_warnings = super::secrets::scan_rendered_output(&sessions[0].session.id, html);
    for warning in artifact_warnings {
        if !warnings.iter().any(|existing| existing.rule_id == warning.rule_id) {
            warnings.push(warning);
        }
    }
    if !options.allow_secrets {
        super::secrets::refuse(&warnings, Some("--allow-secrets"))?;
    } else if !warnings.is_empty() {
        eprintln!(
            "Warning: allowing credentials in shared content: {}",
            serde_json::to_string(&warnings)?
        );
    }
    Ok(warnings)
}
