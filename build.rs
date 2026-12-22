use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=RECALL_GIT_COMMIT");
    if let Ok(explicit) = env::var("RECALL_GIT_COMMIT")
        && let Some(short) = normalize_hex_commit(&explicit)
    {
        println!("cargo:rustc-env=RECALL_GIT_COMMIT={short}");
        return;
    }

    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let root = PathBuf::from(manifest_dir);
    if let Some(short) = resolve_git_commit(&root) {
        println!("cargo:rustc-env=RECALL_GIT_COMMIT={short}");
    }
}

fn watch_if_exists(path: &Path) {
    if path.exists() {
        let display = path.display();
        println!("cargo:rerun-if-changed={display}");
    }
}

fn resolve_git_commit(root: &Path) -> Option<String> {
    let dot_git = root.join(".git");
    if !dot_git.exists() {
        return None;
    }

    let (git_dir, common_dir) = if dot_git.is_dir() {
        (dot_git.clone(), dot_git)
    } else {
        watch_if_exists(&dot_git);
        let content = fs::read_to_string(&dot_git).ok()?;
        let raw_dir = content.trim().strip_prefix("gitdir:")?.trim();
        let resolved_git_dir = resolve_path(root, raw_dir);
        let common_file = resolved_git_dir.join("commondir");
        watch_if_exists(&common_file);
        let resolved_common = fs::read_to_string(&common_file).ok().map_or_else(
            || resolved_git_dir.clone(),
            |raw| resolve_path(&resolved_git_dir, raw.trim()),
        );
        (resolved_git_dir, resolved_common)
    };

    let head_path = git_dir.join("HEAD");
    watch_if_exists(&head_path);
    watch_if_exists(&git_dir.join("logs").join("HEAD"));

    let head = fs::read_to_string(&head_path).ok()?;
    let trimmed = head.trim();
    if let Some(ref_name) = trimmed.strip_prefix("ref:") {
        let ref_name = ref_name.trim();
        let local_ref = git_dir.join(ref_name);
        let shared_ref = common_dir.join(ref_name);
        let packed_refs = common_dir.join("packed-refs");
        watch_if_exists(&local_ref);
        if shared_ref != local_ref {
            watch_if_exists(&shared_ref);
        }
        watch_if_exists(&packed_refs);

        return read_ref_sha(&local_ref)
            .or_else(|| read_ref_sha(&shared_ref))
            .or_else(|| read_packed_ref_sha(&packed_refs, ref_name))
            .or_else(|| resolve_git_cli(&git_dir));
    }

    normalize_hex_commit(trimmed).or_else(|| resolve_git_cli(&git_dir))
}

fn resolve_path(base: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() { path.to_path_buf() } else { base.join(path) }
}

fn read_ref_sha(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    normalize_hex_commit(&content)
}

fn read_packed_ref_sha(packed_refs: &Path, target_ref: &str) -> Option<String> {
    let content = fs::read_to_string(packed_refs).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
            continue;
        }
        if let Some((sha, name)) = trimmed.split_once(' ')
            && name.trim() == target_ref
        {
            return normalize_hex_commit(sha);
        }
    }
    None
}

fn resolve_git_cli(git_dir: &Path) -> Option<String> {
    let output = Command::new("git")
        .env("GIT_DIR", git_dir)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    normalize_hex_commit(&stdout)
}

fn normalize_hex_commit(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 7
        || trimmed.len() > 40
        || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(trimmed[..7].to_ascii_lowercase())
}
