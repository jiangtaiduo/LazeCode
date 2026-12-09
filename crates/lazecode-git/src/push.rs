//! Branch push: a local fast-forward guard plus the native `git push`
//! transport.
//!
//! The previous implementation hand-built a pack from every object reachable
//! from the tip, compressed each object independently (no deltas) and uploaded
//! it without knowing what the remote already had. On real repositories that
//! uploads the entire history on every push and is orders of magnitude slower
//! than git's negotiated, delta-compressed transfer — so transfers now go
//! through the `git` binary like pull/merge/tags already do.

use std::path::Path;

use anyhow::{anyhow, bail};
use gix::hash::ObjectId;

use crate::{discover, Result};

pub(crate) fn write_upstream(repo: &gix::Repository, branch: &str, remote: &str) -> Result<()> {
    let path = repo.common_dir().join("config");
    let mut config = if path.exists() {
        gix::config::File::from_path_no_includes(path.clone(), gix::config::Source::Local)?
    } else {
        gix::config::File::default()
    };
    config.set_raw_value_by(
        "branch",
        Some(gix::bstr::BStr::new(branch)),
        "remote",
        remote,
    )?;
    config.set_raw_value_by(
        "branch",
        Some(gix::bstr::BStr::new(branch)),
        "merge",
        format!("refs/heads/{branch}"),
    )?;
    let mut bytes = Vec::new();
    config.write_to(&mut bytes)?;
    lazecode_fs::file::write_atomic(&path, &bytes)?;
    Ok(())
}

/// Keep the remote a plain ref-name-like token so it can never be parsed as a
/// git option or smuggled into a tracking ref path.
fn validate_remote_name(remote: &str) -> Result<()> {
    if remote.is_empty() {
        bail!("remote name is empty");
    }
    if remote.starts_with('-') {
        bail!("invalid remote name '{remote}': must not start with '-'");
    }
    if remote
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "\\:?*[~^".contains(c))
    {
        bail!("invalid remote name '{remote}': contains a forbidden character");
    }
    if remote.starts_with('/')
        || remote.ends_with('/')
        || remote
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == ".." || part.ends_with(".lock"))
    {
        bail!("invalid remote name '{remote}': not a valid ref path");
    }
    Ok(())
}

pub fn push(
    root: &Path,
    remote_name: &str,
    branch: &str,
    set_upstream: bool,
    force: bool,
) -> Result<String> {
    push_to(root, remote_name, branch, branch, set_upstream, force)
}

/// Push `local_branch` to `target_branch` on `remote_name`.
pub fn push_to(
    root: &Path,
    remote_name: &str,
    local_branch: &str,
    target_branch: &str,
    set_upstream: bool,
    force: bool,
) -> Result<String> {
    validate_remote_name(remote_name)?;
    let target = target_branch.trim();
    if target.is_empty() {
        bail!("target branch is empty");
    }
    validate_remote_name(target)?;
    let repo = discover(root)?;
    let new: ObjectId = repo
        .find_reference(format!("refs/heads/{local_branch}").as_str())
        .map_err(|_| anyhow!("branch '{local_branch}' does not exist"))?
        .target()
        .try_id()
        .map(|id| id.to_owned())
        .ok_or_else(|| anyhow!("branch '{local_branch}' has no target"))?;
    let tracking = format!("refs/remotes/{remote_name}/{target}");
    let old = repo
        .find_reference(tracking.as_str())
        .ok()
        .and_then(|reference| reference.target().try_id().map(|id| id.to_owned()));
    if !force {
        if let Some(old) = old {
            if repo.merge_base(old, new)?.map(|id| id.detach()) != Some(old) {
                anyhow::bail!("push rejected: non-fast-forward (fetch or force first)");
            }
        }
    }
    drop(repo);

    // `--force-with-lease` keeps the "expected old oid" semantics the
    // hand-written transport had (it leased the last known tracking ref).
    let mut args: Vec<String> = vec!["push".into()];
    if set_upstream {
        args.push("--set-upstream".into());
    }
    if force {
        args.push("--force-with-lease".into());
    }
    args.push("--".into());
    args.push(remote_name.to_string());
    args.push(format!("refs/heads/{local_branch}:refs/heads/{target}"));
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    crate::sync::run_git(root, &argv)?;
    if target == local_branch {
        Ok(format!("pushed {local_branch} to {remote_name}"))
    } else {
        Ok(format!("pushed {local_branch} to {remote_name}:{target}"))
    }
}
