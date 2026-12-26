//! One refresh of CLI status or the TUI. Keep failures separate so that a
//! broken provider file does not hide unrelated rows in the TUI.
use super::{mcp, plugin, skill};
use crate::catalog::store::catalog_lists;
use crate::types::{
    McpWorkspaceStatus, PluginWorkspaceStatus, SkillCatalogEntry, SkillWorkspaceStatus, TargetName,
};
use anyhow::Result;
use std::path::Path;

pub(crate) struct Workspace {
    pub mcps: Result<McpWorkspaceStatus>,
    pub skills: Result<SkillWorkspaceStatus>,
    pub plugins: Result<PluginWorkspaceStatus>,
    pub catalog_skills: Vec<SkillCatalogEntry>,
}

pub(crate) fn read(root: &Path, targets: &[TargetName], plugin_root: &Path) -> Workspace {
    let (catalog_skills, skills, native) = match catalog_lists() {
        Ok((servers, entries)) => {
            let native = mcp::native_servers(root, targets, &servers);
            let skills = skill::workspace_status(root, targets, &entries);
            (entries, skills, native)
        }
        Err(error) => (Vec::new(), Err(anyhow::anyhow!("{error}")), Err(error)),
    };

    // Keep the original error for MCPs, which the CLI reports first.
    // The secondary error is only used for display in the TUI.
    let (mcps, plugins) = match plugin::Inventory::read() {
        Ok(inventory) => {
            let local = inventory.status(root, targets);
            let mcps =
                native.map(|servers| mcp::with_plugins(root, targets, servers, &inventory, &local));
            // Default CLI scope projects MCPs in the project but plugins at home.
            let plugins = if root == plugin_root {
                local
            } else {
                inventory.status(plugin_root, targets)
            };
            (mcps, Ok(plugins))
        }
        Err(error) => {
            let message = anyhow::anyhow!("{error}");
            (native.and(Err(error)), Err(message))
        }
    };
    Workspace {
        mcps,
        skills,
        plugins,
        catalog_skills,
    }
}
