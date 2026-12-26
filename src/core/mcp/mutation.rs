//! The same native operation projects its resulting fields and applies through
//! the adapter. Only application acquires mutation locks and invokes installers.
use crate::adapters::{
    add_mcp_to_config, remove_mcp_from_config, replace_mcp_recipe, set_mcp_enabled, ServerInfo,
};
use crate::types::{McpRecipe, TargetName};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) enum Mutation<'a> {
    Add(&'a McpRecipe),
    Replace(&'a ServerInfo, &'a McpRecipe),
    Toggle(&'a ServerInfo, bool),
    Remove,
}

impl<'a> Mutation<'a> {
    pub fn enable(
        current: Option<&'a ServerInfo>,
        fallback: Option<&'a McpRecipe>,
    ) -> Option<Self> {
        match current {
            Some(server) => Some(Self::Toggle(server, true)),
            None => fallback.map(Self::Add),
        }
    }

    pub fn after(&self) -> Value {
        match self {
            Self::Add(recipe) => json!({"enabled":true,"recipe":recipe}),
            Self::Replace(before, recipe) => json!({"enabled":before.enabled,"recipe":recipe}),
            Self::Toggle(before, enabled) => json!({"enabled":enabled,"recipe":before.recipe}),
            Self::Remove => Value::Null,
        }
    }

    pub fn apply(&self, target: TargetName, path: &Path, key: &str) -> anyhow::Result<()> {
        match self {
            Self::Add(recipe) => add_mcp_to_config(target, path, key, recipe).map(|_| ()),
            Self::Replace(expected, recipe) => {
                replace_mcp_recipe(target, path, key, expected, recipe)
            }
            Self::Toggle(_, enabled) => set_mcp_enabled(target, path, key, *enabled).map(|_| ()),
            Self::Remove => remove_mcp_from_config(target, path, key).map(|_| ()),
        }
    }
}
