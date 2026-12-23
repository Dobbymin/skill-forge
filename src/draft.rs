use crate::{distill::Decision, redact::redact};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub description: String,
    pub content: String,
    pub evidence: BTreeSet<String>,
    pub patch: Option<Patch>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub base: String,
    pub summary: String,
}

pub fn name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && s.bytes().any(|b| b.is_ascii_alphanumeric())
        && redact(s) == s
}
pub fn text(s: &str, limit: usize, one_line: bool) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= limit
        && redact(s) == s
        && !s
            .chars()
            .any(|c| c.is_control() && (one_line || !matches!(c, '\n' | '\t')))
}
impl Draft {
    pub fn validate(&self) -> bool {
        text(&self.description, 350, true)
            && text(&self.content, 30000, false)
            && !self.evidence.is_empty()
            && self.evidence.iter().all(|e| crate::state::valid_id(e))
            && self
                .patch
                .as_ref()
                .is_none_or(|p| text(&p.summary, 700, true) && text(&p.base, 70000, false))
    }
    pub fn markdown(&self, name: &str) -> String {
        format!(
            "---\nname: {}\ndescription: {}\nevidence: {}\n---\n{}\n",
            serde_json::to_string(name).expect("string"),
            serde_json::to_string(&self.description).expect("string"),
            serde_json::to_string(&self.evidence).expect("strings"),
            self.content.trim_end()
        )
    }
}

pub type Catalog = BTreeMap<String, Draft>;

pub fn apply(drafts: &mut Catalog, active: &Catalog, id: &str, decision: &Decision) -> Result<()> {
    // A session that has already taught one procedure never casts a second vote.
    if let Some((previous, _)) = drafts
        .iter()
        .chain(active.iter())
        .find(|(_, d)| d.evidence.contains(id))
    {
        let target = match decision {
            Decision::Skip { .. } => None,
            Decision::Create { name, .. } => Some(name),
            Decision::Reinforce { draft } => Some(draft),
            Decision::Patch { target_skill, .. } => Some(target_skill),
        };
        ensure!(
            target.is_none_or(|n| n == previous),
            "a session cannot back two different skills"
        );
        return Ok(());
    }
    match decision {
        Decision::Skip { .. } => (),
        Decision::Create {
            name,
            description,
            content,
        } => {
            ensure!(
                !drafts.contains_key(name) && !active.contains_key(name),
                "skill name already exists"
            );
            drafts.insert(
                name.clone(),
                Draft {
                    description: description.clone(),
                    content: content.clone(),
                    evidence: BTreeSet::from([id.to_owned()]),
                    patch: None,
                },
            );
        }
        Decision::Reinforce { draft } => {
            drafts
                .get_mut(draft)
                .ok_or_else(|| anyhow::anyhow!("no such draft"))?
                .evidence
                .insert(id.to_owned());
        }
        Decision::Patch {
            target_skill,
            diff_summary,
            updated_content,
        } => {
            let old = active
                .get(target_skill)
                .ok_or_else(|| anyhow::anyhow!("not a managed active skill"))?;
            ensure!(
                !drafts.contains_key(target_skill) && old.content != *updated_content,
                "conflicting or unchanged patch"
            );
            drafts.insert(
                target_skill.clone(),
                Draft {
                    description: old.description.clone(),
                    content: updated_content.clone(),
                    evidence: BTreeSet::from([id.to_owned()]),
                    patch: Some(Patch {
                        base: old.markdown(target_skill),
                        summary: diff_summary.clone(),
                    }),
                },
            );
        }
    }
    Ok(())
}

// Read without following a managed leaf or its directory links. Missing files are distinct from access errors.
pub fn file_at(root: &Path, area: &str, n: &str) -> Result<Option<String>> {
    ensure!(name(n), "invalid skill name");
    let mut dir = root.join(area);
    for _ in 0..2 {
        match fs::symlink_metadata(&dir) {
            Ok(meta) => ensure!(meta.is_dir(), "skill directory is not a real directory"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        dir = dir.join(n);
    }
    let p = root.join(area).join(n).join("SKILL.md");
    match fs::symlink_metadata(&p) {
        Ok(meta) => {
            ensure!(meta.is_file() && meta.len() <= 300000, "invalid skill file");
            Ok(Some(fs::read_to_string(p)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
