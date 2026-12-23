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

/// Longer instructions cannot be judged in full, so nothing is installed.
const INSTRUCTIONS: u64 = 128 * 1024;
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
    let (p, _) = target(home, dir)?;
    for (journal, finish) in [
        (REMOVE, undo as fn(&Project, &Path, &Store) -> Result<bool>),
        (JOURNAL, recover),
    ] {
        if let Some(raw) = bytes(&p.store.join(journal))? {
            // A manual command may have been working in another worktree of this repository.
            let record: Value = serde_json::from_slice(&raw)?;
            let root = PathBuf::from(record["root"].as_str().context("invalid journal")?);
            validate_project(&p, &root)?;
            finish(&p, &root, &Store::management(&p.store)?)?;
        }
    }
    // Opening for writing also finishes an interrupted draft save.
    Store::open(&p.store)?;
    Ok(())
}

/// The recorded worktree is gone. Follow its links if it was moved, else link the main checkout.
fn rehome(p: &Project, main: &Path, s: &mut Store, n: &str) -> Result<()> {
    let target = s.dir.join("skills").join(n);
    let listed = project::git_at(main)
        .args(["worktree", "list", "--porcelain", "-z"])
        .output()?;
    ensure!(listed.status.success(), "cannot list worktrees");
    let mut home = main.to_owned();
    for field in std::str::from_utf8(&listed.stdout)?.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ")
            && let Ok(path) = fs::canonicalize(path)
            && link_target(&path, SCOPES[0], n)?.as_ref() == Some(&target)
        {
            home = path;
        }
    }
    let main = home.as_path();
    check_untracked(main, n)?;
    for scope in SCOPES {
        let ignored = project::git_at(main)
            .args(["check-ignore", "--no-index", "-q", "--"])
            .arg(format!("{scope}/skills/{n}"))
            .output()?;
        ensure!(ignored.status.success(), "Git would expose a private link");
        match link_target(main, scope, n)? {
            Some(found) => ensure!(found == target, "existing link; preserved"),
            None => {
                let d =
                    local_dir(main, &[scope, "skills"], true)?.context("missing link directory")?;
                std::os::unix::fs::symlink(&target, d.join(n))?;
                flush_dir(&d)?;
            }
        }
    }
    validate_project(p, main)?;
    let mut next = s.index.clone();
    next.installed.insert(n.to_owned(), main.to_owned());
    s.publish_managed(next)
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

    let orphans: Vec<String> = s
        .index
        .installed
        .iter()
        .filter(|(_, root)| is_missing(root))
        .map(|(n, _)| n.clone())
        .collect();
    for n in orphans {
        cancel::check()?;
        let result = rehome(&p, &main, &mut s, &n);
        report(&n, result.map(|()| format!("MOVED: {n}")));
    }

    // Retire first: it frees places under the limit.
    match idle(claude, &s) {
        Err(err) => report("usage", Err(err)),
        Ok(names) => {
            for n in names {
                cancel::check()?;
                let root = s.index.installed.get(&n).unwrap_or(&main).clone();
                let result = (|| {
                    // Check first, so a broken link cannot retire the change but not the skill.
                    let target = s.dir.join("skills").join(&n);
                    for scope in SCOPES {
                        ensure!(
                            link_target(&root, scope, &n)?.as_ref() == Some(&target),
                            "link missing or changed; preserved"
                        );
                    }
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
            if let Some(reason) = refusal(home, claude, &root, &s, &c, model)? {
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
    s: &Store,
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
    // `known` skips our own links, so add the skills this project already installed.
    let installed: Vec<Value> = s
        .index
        .active
        .iter()
        .filter(|(n, _)| **n != c.name)
        .map(|(n, d)| json!({"name": n, "description": d.description, "content": d.content}))
        .collect();
    let input = format!(
        "{}\n## Full project instructions\n{}\n## Installed skills\n{}\n## Candidate\n{}",
        known.text,
        instructions(root)?,
        json!(installed),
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

/// Every project instruction Claude Code loads, in full. Collection sends only a part.
fn instructions(root: &Path) -> Result<String> {
    static IMPORT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?:^|\s)@([^\s`]+)").expect("import pattern"));
    let mut queue: Vec<PathBuf> = [
        "AGENTS.md",
        "CLAUDE.local.md",
        ".claude/CLAUDE.md",
        "CLAUDE.md",
    ]
    .map(|name| root.join(name))
    .into();
    let mut folders = vec![root.join(".claude/rules")];
    while let Some(dir) = folders.pop() {
        if is_missing(&dir) {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            // Follows links: skipping a linked folder would hide its rules from the reviewer.
            if fs::metadata(&path)?.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "md") {
                queue.push(path);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut text = String::new();
    let mut size = 0;
    while let Some(path) = queue.pop() {
        if is_missing(&path) {
            continue;
        }
        let path = fs::canonicalize(path).context("cannot read project instructions")?;
        if !seen.insert(path.clone()) {
            continue;
        }
        let meta = fs::metadata(&path)?;
        size += meta.len();
        ensure!(
            path.starts_with(root) && meta.is_file() && size <= INSTRUCTIONS,
            "project instructions are outside the repository or too large to review"
        );
        let body = fs::read_to_string(&path)?;
        for name in IMPORT.captures_iter(&body) {
            let name = name[1].trim_end_matches(['.', ',', ';', ':', ')']);
            ensure!(
                !name.starts_with("~/"),
                "project instructions import a file outside the repository"
            );
            // Most other `@words` are mentions or package names, not files.
            let import = path.parent().context("no parent directory")?.join(name);
            if import.is_file() {
                queue.push(import);
            }
        }
        text.push_str(&crate::redact::redact(&body));
        text.push('\n');
    }
    Ok(text)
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
        let logs =
            scan(&claude.join("projects"), &mut names).context("cannot read session logs")?;
        if logs == 0 {
            names.clear(); // No recent work, or the wrong folder: nothing shows disuse.
        }
    }
    Ok(names)
}

fn older(p: &Path) -> Result<bool> {
    let modified = fs::symlink_metadata(p)?.modified()?;
    Ok(SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age > IDLE))
}

/// Drops every name used in a recent log, subagent logs included, and counts those logs. Project is ignored on purpose:
/// a deleted worktree no longer proves its owner, and a false match only keeps a skill longer.
// shortcut: Codex use is not counted, add its logs when skills are used mainly from Codex.
fn scan(dir: &Path, unused: &mut BTreeSet<String>) -> Result<usize> {
    let mut logs = 0;
    for entry in fs::read_dir(dir)? {
        cancel::check()?;
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            logs += scan(&path, unused)?;
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") && !older(&path)?
        {
            logs += 1;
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
    Ok(logs)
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
