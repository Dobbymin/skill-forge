use crate::extract::clip;
use anyhow::{Result, bail, ensure};
use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

pub struct Known {
    pub text: String,
    names: BTreeSet<String>,
}
impl Known {
    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }
}
const HEADER: u64 = 16 * 1024;
const INSTRUCTIONS: usize = 128 * 1024;
fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}
fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}
fn metadata(path: &Path) -> Result<(Option<String>, String)> {
    let mut reader = BufReader::new(fs::File::open(path)?.take(HEADER + 1));
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 || line.trim_end() != "---" {
        return Ok((None, String::new()));
    }
    let mut header = Vec::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        ensure!(n != 0, "skill header missing or too large");
        if line.trim_end() == "---" {
            break;
        }
        header.push(line.trim_end().to_owned());
    }
    let field = |key: &str| {
        let (i, first) = header
            .iter()
            .enumerate()
            .find_map(|(i, l)| l.strip_prefix(key).map(|v| (i, v.trim())))?;
        if matches!(first, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            Some(
                header[i + 1..]
                    .iter()
                    .take_while(|l| l.is_empty() || l.starts_with(' '))
                    .map(|l| l.trim())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else {
            Some(first.trim_matches(['\'', '"']).to_owned())
        }
    };
    Ok((field("name:"), field("description:").unwrap_or_default()))
}
pub fn validate(claude: &Path, include_user: bool, plugins: &[std::path::PathBuf]) -> Result<()> {
    ensure!(
        !include_user || directory(claude),
        "user context must be a real directory"
    );
    for p in plugins {
        ensure!(
            directory(p) && directory(&p.join("skills")),
            "invalid plugin root"
        );
    }
    Ok(())
}
pub fn collect(
    claude: &Path,
    root: &Path,
    include_user: bool,
    plugins: &[std::path::PathBuf],
) -> Result<Known> {
    let mut scopes = vec![(root.to_path_buf(), root.join(".claude"), true)];
    if include_user {
        scopes.push((claude.to_path_buf(), claude.to_path_buf(), true));
    }
    for p in plugins {
        ensure!(
            directory(p) && directory(&p.join("skills")),
            "invalid plugin root"
        );
        scopes.push((p.clone(), p.clone(), false));
    }
    let mut names = BTreeSet::new();
    let mut pairs = BTreeSet::new();
    let mut instructions = String::new();
    for (base, scope, with_instructions) in scopes {
        if !directory(&base) {
            continue;
        }
        let index = scope.join("skills");
        if directory(&scope) && directory(&index) {
            for entry in fs::read_dir(&index)? {
                let entry = entry?;
                let f = entry.path().join("SKILL.md");
                if !entry.file_type()?.is_dir() || !regular(&f) {
                    continue;
                }
                let (actual, desc) = metadata(&f)?;
                let alias = entry.file_name().to_string_lossy().into_owned();
                let name = actual
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| alias.clone());
                names.insert(alias);
                names.insert(name.clone());
                pairs.insert(format!("- {}: {}\n", clip(&name, 64), clip(&desc, 240)));
                ensure!(
                    names.len() <= 1024 && pairs.len() <= 512,
                    "too many existing skills; reduce scope"
                );
            }
        }
        let f = base.join("CLAUDE.md");
        if with_instructions && regular(&f) {
            let mut s = String::new();
            fs::File::open(f)?
                .take(INSTRUCTIONS as u64 + 1)
                .read_to_string(&mut s)?;
            if s.len() > INSTRUCTIONS {
                bail!("existing instruction file too large");
            }
            instructions.push_str(&clip(&s, 4000));
            instructions.push('\n');
        }
    }
    let text = format!(
        "## Existing skills\n{}\n## Existing instructions\n{instructions}",
        pairs.into_iter().collect::<String>()
    );
    Ok(Known { text, names })
}
