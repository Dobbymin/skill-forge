//! Unattended promotion and retirement for one registered project.
use super::*;
use crate::{cancel, distill, extract, known};
use removal::{REMOVE, snapshot_remove, undo, withdraw};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::BufReader,
    sync::LazyLock,
    time::{Duration, SystemTime},
};

const IDLE: Duration = Duration::from_secs(14 * 24 * 3600);

// The manual review escapes these for the reader. Nobody reads here, so refuse them.
// U+FE0F only selects the emoji form of a visible character.
static HIDDEN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"[[\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]--\x{FE0F}]")
        .expect("hidden character classes")
});

/// Claude Code reads the main checkout's skills from every worktree, so install only there.
fn target(home: &Path, dir: &Path) -> Result<(Project, PathBuf)> {
    let id = project::common_dir(dir).context("selected project is not a Git repository")?;
    let p = project::load(home)
        .into_iter()
        .find(|p| p.git_dir == id)
        .context("not a registered project")?;
    let root = p.git_dir.parent().context("no main checkout")?.to_owned();
    validate_project(&p, &root).context("no main checkout")?;
    Ok((p, root))
}

/// Finish an interrupted install or removal, which would otherwise block every later run.
pub fn resume(home: &Path, dir: &Path) -> Result<()> {
    let (p, root) = target(home, dir)?;
    if is_missing(&p.store.join(JOURNAL)) && is_missing(&p.store.join(REMOVE)) {
        return Ok(());
    }
    let s = Store::management(&p.store)?;
    undo(&p, &root, &s)?;
    recover(&p, &root, &s)?;
    Ok(())
}

pub fn apply(home: &Path, claude: &Path, dir: &Path, model: &str) -> Result<()> {
    let (p, main) = target(home, dir)?;
    let mut s = Store::management(&p.store)?;
    ensure!(
        is_missing(&s.dir.join(JOURNAL)) && is_missing(&s.dir.join(REMOVE)),
        "a management operation is pending"
    );
    let mut failed = 0;
    let mut report = |n: &str, result: Result<String>| match result {
        Ok(line) => println!("{line}"),
        Err(err) => {
            failed += 1;
            println!("ERROR: {n}: {err:#}");
        }
    };

    // Retire first: it frees places under the limit.
    match idle(claude, &s) {
        Err(err) => report("usage", Err(err)),
        Ok(names) => {
            for n in names {
                cancel::check()?;
                let root = s.index.installed.get(&n).unwrap_or(&main).clone();
                let result = (|| {
                    if s.index.drafts.contains_key(&n) {
                        retire(&p, &root, &mut s, &n, Kind::Draft)?;
                    }
                    retire(&p, &root, &mut s, &n, Kind::Active)?;
                    Ok(format!("RETIRED: {n}: 14일 동안 사용 기록이 없습니다."))
                })();
                report(&n, result);
            }
        }
    }

    let ready: Vec<String> = s
        .index
        .drafts
        .iter()
        .filter(|(_, d)| d.evidence.len() >= 2)
        .map(|(n, _)| n.clone())
        .collect();
    for n in ready {
        cancel::check()?;
        if !s.index.active.contains_key(&n) && s.index.active.len() >= LIMIT {
            println!("WAITING: {n}: 활성 스킬이 {LIMIT}개입니다.");
            continue;
        }
        let root = s.index.installed.get(&n).unwrap_or(&main).clone();
        let result = (|| {
            let c = snapshot(&p, &root, &s, &n)?;
            if let Some(reason) = refusal(home, claude, &root, &c, model)? {
                retire(&p, &root, &mut s, &n, Kind::Draft)?;
                return Ok(format!("REFUSED: {n}: {reason}"));
            }
            install_with(&p, &c, &mut s, || Ok(()))?;
            Ok(format!("INSTALLED: {n}"))
        })();
        report(&n, result);
    }
    ensure!(failed == 0, "{failed} automatic change(s) failed");
    Ok(())
}

fn retire(p: &Project, root: &Path, s: &mut Store, n: &str, kind: Kind) -> Result<()> {
    let c = snapshot_remove(p, root, s, n, Some(kind))?;
    withdraw(p, s, &c, true, || Ok(()))
}

/// Why the candidate must not be installed. An error means no verdict: try again next run.
fn refusal(
    home: &Path,
    claude: &Path,
    root: &Path,
    c: &Promotion,
    model: &str,
) -> Result<Option<String>> {
    let d = &c.proposal;
    let summary = d.patch.as_ref().map(|p| p.summary.as_str());
    if [&d.description, &d.content, summary.unwrap_or_default()]
        .into_iter()
        .any(|t| HIDDEN.is_match(t))
    {
        return Ok(Some("보이지 않는 문자가 있습니다.".into()));
    }
    let known = known::collect(claude, root, false, &[])?;
    let input = format!(
        "{}\n## Candidate\n{}",
        known.text,
        json!({
            "name": c.name,
            "description": d.description,
            "content": d.content,
            "change": summary,
            "previous": c.old.as_ref().map(|o| &o.content),
        })
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "verdict": {"type": "string", "enum": ["approve", "reject"]},
            "reason": {"type": "string"}
        },
        "required": ["verdict", "reason"]
    });
    let answer = distill::ask(
        include_str!("../../prompts/vet.md"),
        &schema,
        &input,
        model,
        home,
    )?;
    match answer["verdict"].as_str() {
        Some("approve") => Ok(None),
        Some("reject") => {
            let reason = answer["reason"].as_str().unwrap_or_default();
            Ok(Some(visible(&extract::clip(reason, 300))))
        }
        _ => bail!("no verdict"),
    }
}

/// Active skills installed or changed over 14 days ago that no recent log shows in use.
fn idle(claude: &Path, s: &Store) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for n in s.index.active.keys() {
        let file = s.dir.join("skills").join(n).join("SKILL.md");
        if older(&file)? {
            names.insert(n.clone());
        }
    }
    if !names.is_empty() {
        scan(&claude.join("projects"), &mut names).context("cannot read session logs")?;
    }
    Ok(names)
}

fn older(p: &Path) -> Result<bool> {
    let modified = fs::symlink_metadata(p)?.modified()?;
    Ok(SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age > IDLE))
}

/// Drops every name used in a recent log, subagent logs included. Project is ignored on purpose:
/// a deleted worktree no longer proves its owner, and a false match only keeps a skill longer.
// shortcut: Codex use is not counted, add its logs when skills are used mainly from Codex.
fn scan(dir: &Path, unused: &mut BTreeSet<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        cancel::check()?;
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            scan(&path, unused)?;
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") && !older(&path)?
        {
            for line in BufReader::new(File::open(&path)?).split(b'\n') {
                let line = line?;
                let line = String::from_utf8_lossy(&line);
                if (line.contains("\"Skill\"") || line.contains("<command-name>"))
                    && let Ok(record) = serde_json::from_str::<Value>(&line)
                {
                    unused.retain(|n| !uses(&record, n));
                }
            }
        }
    }
    Ok(())
}

fn uses(record: &Value, n: &str) -> bool {
    let content = &record["message"]["content"];
    let typed = format!("<command-name>/{n}</command-name>");
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    content.as_str().is_some_and(|t| t.contains(&typed))
        || blocks.iter().any(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str().is_some_and(|t| t.contains(&typed)),
            Some("tool_use") => {
                b["name"] == "Skill"
                    && b["input"]["skill"]
                        .as_str()
                        .is_some_and(|k| k.trim_start_matches('/') == n)
            }
            _ => false,
        })
}
