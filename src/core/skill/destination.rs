//! A provider may use a directory alone or also register a directory in its config.
//! A direct import still needs the local payload even for a registry provider.
use super::{
    deployment,
    plan::{Change, Registration},
};
use crate::adapters::grok::{register_skill_path, set_skill_disabled};
use crate::core::placement::{
    copy_skill_dir_to_config_with_options, stable_link_target, SkillPlacementMode,
};
use crate::paths::{
    get_agent_mcp_config_path, get_agent_skills_dir, get_catalog_skill_dir, get_catalog_skills_dir,
    get_skill_path,
};
use crate::types::TargetName;
use std::path::{Path, PathBuf};

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum Strategy {
    Directory,
    Registry,
}
impl Strategy {
    pub fn for_target(target: TargetName) -> Self {
        if target.spec().uses_config_skill_registry {
            Self::Registry
        } else {
            Self::Directory
        }
    }
}

pub(crate) fn registry_path(root: &Path, target: TargetName) -> Option<PathBuf> {
    (Strategy::for_target(target) == Strategy::Registry)
        .then(|| get_agent_mcp_config_path(root, target))
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum Source {
    Catalog,
    Import,
    Direct,
}

pub(crate) struct Destination<'a> {
    root: &'a Path,
    target: TargetName,
    id: &'a str,
    config: Option<PathBuf>,
}
impl<'a> Destination<'a> {
    pub fn new(root: &'a Path, target: TargetName, id: &'a str) -> Self {
        Self {
            root,
            target,
            id,
            config: registry_path(root, target),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.config
            .clone()
            .unwrap_or_else(|| get_skill_path(self.root, self.target, self.id))
    }

    pub fn registry(&self) -> bool {
        self.config.is_some()
    }

    fn directory(&self, source: Source) -> PathBuf {
        match source {
            Source::Direct => get_agent_skills_dir(self.root, self.target),
            Source::Catalog | Source::Import => get_catalog_skills_dir(),
        }
    }

    fn needs_payload(&self, source: Source) -> bool {
        source == Source::Direct || !self.registry()
    }

    pub fn plan(
        &self,
        source: Source,
        path: &Path,
        mode: SkillPlacementMode,
        force: bool,
    ) -> anyhow::Result<Change> {
        let registration = if let Some(config) = &self.config {
            let directory = (source != Source::Catalog).then(|| self.directory(source));
            let registration = Registration::preview(config.clone(), self.id, directory)?;
            if !self.needs_payload(source) {
                return Ok(Change::Register(registration));
            }
            Some(registration)
        } else {
            None
        };
        let mut plan =
            deployment::plan_placement(self.root, self.target, self.id, path, mode, force)?;
        if source != Source::Catalog && mode == SkillPlacementMode::Link {
            let link_source = if source == Source::Import {
                get_catalog_skill_dir(self.id)
            } else {
                path.to_owned()
            };
            plan.link_target = Some(stable_link_target(&link_source, self.id));
        }
        if source == Source::Direct && !force && std::fs::symlink_metadata(&plan.path).is_ok() {
            plan.blocked = true;
            plan.conflict =
                Some("Skill already exists for this provider; use --force to replace it");
        }
        plan.registration = registration;
        Ok(Change::Directory(plan))
    }

    pub fn deploy(
        &self,
        source: Source,
        path: &Path,
        mode: SkillPlacementMode,
        force: bool,
    ) -> anyhow::Result<()> {
        if self.needs_payload(source) {
            copy_skill_dir_to_config_with_options(
                self.root,
                self.target,
                self.id,
                path,
                mode,
                force,
            )?;
        }
        if let Some(config) = &self.config {
            register_skill_path(config, &self.directory(source).display().to_string())?;
            set_skill_disabled(config, self.id, false)?;
        }
        Ok(())
    }

    pub fn remove(&self) -> anyhow::Result<()> {
        match &self.config {
            Some(config) => set_skill_disabled(config, self.id, true),
            None => deployment::remove_skill_placement(self.root, self.target, self.id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_imports_always_place_a_payload_even_for_registry_targets() {
        let root = Path::new("project");
        for target in TargetName::all() {
            let destination = Destination::new(root, *target, "example");
            assert!(destination.needs_payload(Source::Direct));
            for source in [Source::Catalog, Source::Import] {
                assert_eq!(
                    destination.needs_payload(source),
                    *target != TargetName::Grok
                );
            }
        }
    }
}
