use criv_state_wire::{StateDocument, layout};
use serde::Serialize;

use crate::identity::DECISION_INDEX_ID;
use crate::{CrivError, Result};

pub const DEFAULT_CONFIG: &str = include_str!("fixtures/criv.toml");

pub fn default_state() -> Result<String> {
    criv_state_wire::encode(&StateDocument::default())
        .map_err(|err| CrivError::new(format!("failed to serialize {}: {err}", layout::STATE)))
}

pub fn decisions_readme() -> Result<String> {
    let frontmatter =
        serde_norway::to_string(&DecisionReadmeFrontmatter::default()).map_err(|err| {
            CrivError::new(format!(
                "failed to serialize the decision index frontmatter: {err}"
            ))
        })?;
    Ok(format!(
        "---\n{frontmatter}---\n\n# Decisions\n\nAccepted decisions live in this directory as notes named `YYYYMMDD-kebab-title.md`, with the id `DEC-YYYYMMDD-kebab-title`. Run `criv decision new <title>` to create the draft of a new decision.\n"
    ))
}

#[derive(Debug, Serialize)]
struct DecisionReadmeFrontmatter {
    id: &'static str,
    kind: &'static str,
    title: &'static str,
    tags: Vec<&'static str>,
}

impl Default for DecisionReadmeFrontmatter {
    fn default() -> Self {
        Self {
            id: DECISION_INDEX_ID,
            kind: "doc",
            title: "Decisions",
            tags: vec!["criv"],
        }
    }
}
