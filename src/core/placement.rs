use crate::core::payload::{file_digests, is_payload};
use crate::paths::{get_skill_path, get_state_dir, is_home_scope};
use crate::types::{SkillPlacementState, TargetName};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillPlacementMode {
    Link,
    Copy,
}

pub fn default_placement_mode<P: AsRef<Path>>(project_root: P) -> SkillPlacementMode {
    if is_home_scope(project_root) {
        SkillPlacementMode::Link
    } else {
        SkillPlacementMode::Copy
    }
}

/// How a skill is placed in a target. Fails when a copy cannot be compared with its source.
pub fn inspect_skill_placement(
    project_root: &Path,
    target: TargetName,
    skill_id: &str,
    source: &Path,
) -> anyhow::Result<SkillPlacementState> {
    let skill_path = get_skill_path(project_root, target, skill_id);
    let Ok(meta) = fs::symlink_metadata(&skill_path) else {
        return Ok(SkillPlacementState::Missing);
    };
    if meta.file_type().is_symlink() {
        return Ok(if fs::metadata(&skill_path).is_err() {
            SkillPlacementState::BrokenLink
        } else {
            SkillPlacementState::Linked
        });
    }
    if !meta.is_dir() || !source.is_dir() {
        return Ok(SkillPlacementState::Unlinked);
    }
    Ok(if file_digests(&skill_path)? == file_digests(source)? {
        SkillPlacementState::CopyCurrent
    } else {
        SkillPlacementState::CopyStale
    })
}

/// Prefer `~/.acm/skills` when it resolves to this source, even if the catalog is configured
/// elsewhere: provider links then survive moving the catalog behind that entrance.
pub fn stable_link_target<P: AsRef<Path>>(source_dir: P, skill_id: &str) -> PathBuf {
    let state_target = get_state_dir().join("skills").join(skill_id);
    if state_target
        .canonicalize()
        .ok()
        .zip(source_dir.as_ref().canonicalize().ok())
        .is_some_and(|(a, b)| a == b)
    {
        state_target
    } else {
        source_dir.as_ref().to_path_buf()
    }
}

/// Copy or symlink a skill directory to a target config
pub fn copy_skill_dir_to_config<P: AsRef<Path>, Q: AsRef<Path>>(
    project_root: P,
    target: TargetName,
    skill_id: &str,
    source_dir: Q,
    mode: SkillPlacementMode,
) -> anyhow::Result<PathBuf> {
    copy_skill_dir_to_config_with_options(project_root, target, skill_id, source_dir, mode, false)
}

/// Place a skill while preserving local edits and retaining recoverable previous copies.
pub fn copy_skill_dir_to_config_with_options<P: AsRef<Path>, Q: AsRef<Path>>(
    project_root: P,
    target: TargetName,
    skill_id: &str,
    source_dir: Q,
    mode: SkillPlacementMode,
    force: bool,
) -> anyhow::Result<PathBuf> {
    crate::core::skill::deployment::deploy_skill(
        project_root.as_ref(),
        target,
        skill_id,
        source_dir.as_ref(),
        mode,
        force,
    )
}

pub fn create_dir_link(source: &Path, destination: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, destination)?;
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(source, destination)?;
    Ok(())
}

pub fn remove_path(path: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => fs::remove_dir_all(path)?,
        Ok(_) => fs::remove_file(path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// Prepare the entire payload before replacing an existing directory or link.
pub fn replace_directory(
    destination: &Path,
    prepare: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing destination parent"))?;
    fs::create_dir_all(parent)?;
    let _lock =
        crate::storage::FileLock::acquire(&crate::storage::resource_lock_path(destination))?;
    let staging = tempfile::tempdir_in(parent)?;
    let payload = staging.path().join("payload");
    prepare(&payload)?;
    let backup = staging.path().join("previous");
    let exists = fs::symlink_metadata(destination).is_ok();
    if exists {
        fs::rename(destination, &backup)?;
    }
    if let Err(error) = fs::rename(&payload, destination) {
        if exists {
            fs::rename(&backup, destination)?;
        }
        return Err(error.into());
    }
    Ok(())
}

pub fn copy_dir_recursive<P: AsRef<Path>, Q: AsRef<Path>>(src: P, dst: Q) -> anyhow::Result<()> {
    let src = src.as_ref();
    let dst = dst.as_ref();
    if dst.starts_with(src)
        || crate::storage::canonical_destination(dst).starts_with(src.canonicalize()?)
    {
        anyhow::bail!("Cannot copy a directory into itself");
    }
    fs::create_dir_all(dst)?;
    let entries = WalkDir::new(src)
        .follow_links(true)
        .into_iter()
        .filter_entry(is_payload);
    let mut directory_permissions = Vec::new();
    for entry in entries {
        let entry = entry?;
        let target = dst.join(entry.path().strip_prefix(src)?);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
            directory_permissions.push((target, fs::metadata(entry.path())?.permissions()));
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), target)?;
        }
    }
    for (directory, permissions) in directory_permissions.into_iter().rev() {
        fs::set_permissions(directory, permissions)?;
    }
    Ok(())
}
