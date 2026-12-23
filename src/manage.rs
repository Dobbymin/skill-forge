pub mod auto;
mod removal;
use crate::{
    draft::{self, Draft},
    project::{self, Project},
    state::{Index, Store},
};
use anyhow::{Context, Result, bail, ensure};
pub use removal::{Kind, list, remove};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const JOURNAL: &str = "promotion.json";
const LIMIT: usize = 10;
const SCOPES: [&str; 2] = [".claude", ".agents"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Promotion {
    name: String,
    root: PathBuf,
    proposal: Draft,
    old: Option<Draft>,
    exclude: Option<Vec<u8>>,
}
impl Promotion {
    fn approved(&self) -> Draft {
        let mut d = self.proposal.clone();
        d.patch = None;
        if let Some(old) = &self.old {
            d.evidence.extend(old.evidence.clone());
        }
        d
    }
    fn block(&self) -> Vec<u8> {
        ignore_block(&self.name)
    }
    fn new_exclude(&self) -> Option<Vec<u8>> {
        if self.old.is_some() {
            return self.exclude.clone();
        }
        let mut v = self.exclude.clone().unwrap_or_default();
        v.extend(self.block());
        Some(v)
    }
}
fn ignore_block(n: &str) -> Vec<u8> {
    format!(
        "\n# skill-forge:{}\n/.claude/skills/{}\n/.agents/skills/{}\n# end skill-forge:{}\n",
        n, n, n, n
    )
    .into_bytes()
}
fn absent(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound
}
fn is_missing(p: &Path) -> bool {
    matches!(fs::symlink_metadata(p),Err(e) if absent(&e))
}
fn real_dir(p: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(p)?.is_dir(),
        "expected an ordinary directory"
    );
    Ok(())
}
fn local_dir(root: &Path, segments: &[&str], create: bool) -> Result<Option<PathBuf>> {
    real_dir(root)?;
    let mut p = root.to_owned();
    for s in segments {
        p.push(s);
        if is_missing(&p) {
            if !create {
                return Ok(None);
            }
            fs::create_dir(&p)?;
        }
        real_dir(&p)?;
    }
    Ok(Some(p))
}
fn bytes(p: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(p) {
        Ok(m) => {
            ensure!(
                m.is_file() && m.len() <= 512 * 1024,
                "unexpected file or file too large"
            );
            Ok(Some(fs::read(p)?))
        }
        Err(e) if absent(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn flush_dir(p: &Path) -> Result<()> {
    File::open(p)?.sync_all()?;
    Ok(())
}
// Stage bytes privately. A new target is published without replacing an existing entry.
fn change_file(p: &Path, old: Option<&[u8]>, new: Option<&[u8]>) -> Result<()> {
    stage_file(p, old, new, p.parent().context("missing parent")?)
}
fn stage_file(p: &Path, old: Option<&[u8]>, new: Option<&[u8]>, stage: &Path) -> Result<()> {
    ensure!(bytes(p)?.as_deref() == old, "file changed since approval");
    if old == new {
        return Ok(());
    }
    ensure!(
        new.is_none_or(|b| b.len() <= 512 * 1024),
        "file too large for safe recovery"
    );
    let parent = p.parent().context("no parent directory")?;
    if let Some(v) = new {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let tmp = stage.join(format!(".skill-forge-{}-{id}", std::process::id()));
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let result = (|| -> Result<()> {
            if old.is_some() {
                f.set_permissions(fs::metadata(p)?.permissions())?;
            }
            f.write_all(v)?;
            f.sync_all()?;
            ensure!(
                bytes(p)?.as_deref() == old,
                "file changed during publication"
            );
            if old.is_none() {
                fs::hard_link(&tmp, p)?;
            } else {
                fs::rename(&tmp, p)?;
            }
            Ok(())
        })();
        if tmp.exists() {
            fs::remove_file(&tmp)?;
        }
        result?;
    } else {
        fs::remove_file(p)?;
    }
    flush_dir(parent)
}
fn unique_skill(store: &Path, area: &str, n: &str) -> Result<Option<Vec<u8>>> {
    let Some(dir) = local_dir(store, &[area, n], false)? else {
        return Ok(None);
    };
    let items = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        items.iter().all(|x| x.file_name() == "SKILL.md"),
        "unmanaged skill contents"
    );
    bytes(&dir.join("SKILL.md"))
}
fn skill(store: &Path, area: &str, n: &str, old: Option<&[u8]>, new: Option<&[u8]>) -> Result<()> {
    ensure!(
        unique_skill(store, area, n)?.as_deref() == old,
        "skill contents changed"
    );
    let Some(dir) = local_dir(store, &[area, n], new.is_some())? else {
        ensure!(old.is_none(), "missing managed directory");
        return Ok(());
    };
    // Stage outside the managed skill directory: an interrupted temporary must not prevent rollback.
    stage_file(&dir.join("SKILL.md"), old, new, store)?;
    if new.is_none() {
        fs::remove_dir(&dir)?;
        flush_dir(dir.parent().context("missing parent")?)?;
    }
    Ok(())
}
fn link_target(root: &Path, scope: &str, n: &str) -> Result<Option<PathBuf>> {
    let Some(d) = local_dir(root, &[scope, "skills"], false)? else {
        return Ok(None);
    };
    let p = d.join(n);
    match fs::symlink_metadata(&p) {
        Ok(m) => {
            ensure!(m.is_symlink(), "existing non-link at installation target");
            Ok(Some(fs::read_link(p)?))
        }
        Err(e) if absent(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn validate_project(p: &Project, root: &Path) -> Result<()> {
    ensure!(
        project::worktree_root(root, p).as_deref() == Some(root),
        "worktree identity changed"
    );
    real_dir(&p.git_dir)?;
    Ok(())
}
fn exclude(p: &Project) -> Result<PathBuf> {
    let d = local_dir(&p.git_dir, &["info"], false)?.context("missing git info directory")?;
    Ok(d.join("exclude"))
}
fn check_untracked(root: &Path, n: &str) -> Result<()> {
    let tracked = project::git_at(root)
        .args([
            "ls-files",
            "-z",
            "--",
            &format!(".claude/skills/{n}"),
            &format!(".agents/skills/{n}"),
        ])
        .output()?;
    ensure!(
        tracked.status.success() && tracked.stdout.is_empty(),
        "installation path is tracked by Git"
    );
    Ok(())
}
fn snapshot(p: &Project, root: &Path, store: &Store, n: &str) -> Result<Promotion> {
    ensure!(draft::name(n), "invalid skill name");
    validate_project(p, root)?;
    let proposal = store.index.drafts.get(n).context("no such draft")?.clone();
    ensure!(
        proposal.evidence.len() >= 2,
        "two distinct sessions are required"
    );
    let old = store.index.active.get(n).cloned();
    ensure!(
        old.is_some() || store.index.active.len() < LIMIT,
        "project already has ten active skills"
    );
    ensure!(
        old.is_some() == proposal.patch.is_some(),
        "proposal type changed"
    );
    if let Some(old) = &old {
        ensure!(
            store.index.installed.get(n).map(PathBuf::as_path) == Some(root),
            "not this installation's worktree"
        );
        ensure!(
            proposal
                .patch
                .as_ref()
                .is_some_and(|x| x.base == old.markdown(n)),
            "active skill changed since patch proposal"
        );
    }
    ensure!(
        unique_skill(&store.dir, "_drafts", n)?.as_deref() == Some(proposal.markdown(n).as_bytes()),
        "draft changed"
    );
    ensure!(
        unique_skill(&store.dir, "skills", n)? == old.as_ref().map(|v| v.markdown(n).into_bytes()),
        "active skill changed"
    );
    if old.is_none() {
        ensure!(
            is_missing(&store.dir.join("skills").join(n)),
            "existing active directory"
        );
    }
    let target = store.dir.join("skills").join(n);
    for scope in SCOPES {
        ensure!(
            link_target(root, scope, n)? == old.as_ref().map(|_| target.clone()),
            "existing or changed link"
        );
    }
    check_untracked(root, n)?;
    let choice = Promotion {
        name: n.into(),
        root: root.into(),
        proposal,
        old,
        exclude: bytes(&exclude(p)?)?,
    };
    let block = choice.block();
    let count = choice
        .exclude
        .as_deref()
        .unwrap_or_default()
        .windows(block.len())
        .filter(|v| *v == block)
        .count();
    // Never adopt pre-existing marker text as our own.
    ensure!(
        count == usize::from(choice.old.is_some()),
        "missing or conflicting managed exclude block"
    );
    let marker = format!("# skill-forge:{n}\n");
    ensure!(
        choice
            .exclude
            .as_deref()
            .unwrap_or_default()
            .windows(marker.len())
            .filter(|v| *v == marker.as_bytes())
            .count()
            == count,
        "conflicting exclude marker"
    );
    Ok(choice)
}
// Render invisible direction changes explicitly so the confirmation cannot hide reversed text.
fn visible(line: &str) -> String {
    // Preserve ordinary Korean and spaces, but make display controls, default-ignorable
    // characters, separators, and literal backslashes unambiguous in the approval view.
    static HIDDEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[\p{Cc}\p{Cf}\p{Z}\p{Default_Ignorable_Code_Point}\\]")
            .expect("Unicode display classes")
    });
    HIDDEN
        .replace_all(line, |c: &regex::Captures<'_>| match &c[0] {
            " " => " ".to_owned(),
            "\\" => "\\\\".to_owned(),
            s => s.chars().flat_map(char::escape_unicode).collect(),
        })
        .into_owned()
}
fn show(c: &Promotion) {
    println!(
        "스킬: {} / 서로 다른 근거 {}개",
        c.name,
        c.proposal.evidence.len()
    );
    for e in &c.proposal.evidence {
        println!("  {e}");
    }
    if let Some(old) = &c.old {
        println!("이전 버전 (-)");
        for l in old.markdown(&c.name).lines() {
            println!("- {}", visible(l));
        }
    }
    println!("승인할 전체 버전 (+)");
    for l in c.approved().markdown(&c.name).lines() {
        println!("+ {}", visible(l));
    }
    println!(
        "이 프로젝트의 .claude/skills/{0}, .agents/skills/{0}에만 적용합니다.",
        c.name
    );
}
fn commit(store: &mut Store, c: &Promotion) -> Result<()> {
    let mut next = store.index.clone();
    ensure!(
        next.drafts.remove(&c.name).as_ref() == Some(&c.proposal)
            && next.active.get(&c.name) == c.old.as_ref(),
        "catalog changed"
    );
    if let Some(old) = &c.old {
        crate::state::file(&mut next.replaced, &c.name, old.clone());
    }
    next.active.insert(c.name.clone(), c.approved());
    next.installed.insert(c.name.clone(), c.root.clone());
    store.publish_managed(next)
}
fn is_committed(i: &Index, c: &Promotion) -> bool {
    !i.drafts.contains_key(&c.name)
        && i.active.get(&c.name) == Some(&c.approved())
        && i.installed.get(&c.name) == Some(&c.root)
}
fn restore_file(path: &Path, old: Option<&[u8]>, after: Option<&[u8]>) -> Result<()> {
    let act = bytes(path)?;
    if act.as_deref() != old {
        change_file(path, after, old)?;
    }
    Ok(())
}
fn restore_skill(
    store: &Path,
    area: &str,
    n: &str,
    old: Option<&[u8]>,
    after: Option<&[u8]>,
) -> Result<()> {
    let act = unique_skill(store, area, n)?;
    if act.as_deref() != old {
        skill(store, area, n, after, old)?;
    } else if old.is_none()
        && let Some(dir) = local_dir(store, &[area, n], false)?
    {
        fs::remove_dir(dir)?;
    }
    Ok(())
}
fn recover(p: &Project, root: &Path, s: &Store) -> Result<bool> {
    let path = s.dir.join(JOURNAL);
    if is_missing(&path) {
        return Ok(false);
    }
    let raw = bytes(&path)?.context("missing management journal")?;
    let c: Promotion = serde_json::from_slice(&raw)?;
    ensure!(
        c.root == root
            && draft::name(&c.name)
            && c.proposal.validate()
            && c.old.as_ref().is_none_or(Draft::validate),
        "invalid management transaction or wrong worktree"
    );
    validate_project(p, root)?;
    // The canonical marker is written last. If present, all other steps completed.
    if !is_committed(&s.index, &c) {
        ensure!(
            s.index.drafts.get(&c.name) == Some(&c.proposal)
                && s.index.active.get(&c.name) == c.old.as_ref(),
            "stale promotion journal"
        );
        let n = &c.name;
        let new = c.approved().markdown(n);
        let old = c.old.as_ref().map(|d| d.markdown(n));
        let draft = c.proposal.markdown(n);
        restore_skill(&s.dir, "_drafts", n, Some(draft.as_bytes()), None)?;
        restore_skill(
            &s.dir,
            "skills",
            n,
            old.as_deref().map(str::as_bytes),
            Some(new.as_bytes()),
        )?;
        if old.is_none() {
            for scope in SCOPES {
                if let Some(t) = link_target(root, scope, n)? {
                    ensure!(
                        t == s.dir.join("skills").join(n),
                        "link changed during rollback; preserved"
                    );
                    let d = local_dir(root, &[scope, "skills"], false)?
                        .context("missing link directory")?;
                    fs::remove_file(d.join(n))?;
                    flush_dir(&d)?;
                }
            }
        }
        // Do not unignore the paths until both managed links are gone.
        restore_file(
            &exclude(p)?,
            c.exclude.as_deref(),
            c.new_exclude().as_deref(),
        )?;
    }
    fs::remove_file(path)?;
    flush_dir(&s.dir)?;
    Ok(true)
}
fn install_with(
    p: &Project,
    c: &Promotion,
    s: &mut Store,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let root = &c.root;
    let n = &c.name;
    ensure!(
        snapshot(p, root, s, n)? == *c,
        "proposal, file, or repository changed; inspect again"
    );
    let journal = s.dir.join(JOURNAL);
    change_file(&journal, None, Some(&serde_json::to_vec(c)?))?;
    let result = (|| -> Result<()> {
        let n = &c.name;
        let target = s.dir.join("skills").join(n);
        change_file(
            &exclude(p)?,
            c.exclude.as_deref(),
            c.new_exclude().as_deref(),
        )?;
        // Make the ignore policy effective before publishing even the first private link.
        for scope in SCOPES {
            let ignored = project::git_at(root)
                .args([
                    "check-ignore",
                    "--no-index",
                    "-q",
                    "--",
                    &format!("{scope}/skills/{n}"),
                ])
                .output()?;
            ensure!(
                ignored.status.success(),
                "Git would expose a private link; installation cancelled"
            );
        }
        if c.old.is_none() {
            for scope in SCOPES {
                let d =
                    local_dir(root, &[scope, "skills"], true)?.context("missing link directory")?;
                std::os::unix::fs::symlink(&target, d.join(n))?;
                flush_dir(&d)?;
            }
        }
        let effective = project::git_at(root)
            .args([
                "ls-files",
                "--cached",
                "--others",
                "--exclude-standard",
                "-z",
                "--",
                &format!(".claude/skills/{n}"),
                &format!(".agents/skills/{n}"),
            ])
            .output()?;
        ensure!(
            effective.status.success() && effective.stdout.is_empty(),
            "Git can still see a managed link; installation cancelled"
        );
        let old = c.old.as_ref().map(|d| d.markdown(n));
        let next = c.approved().markdown(n);
        skill(
            &s.dir,
            "skills",
            n,
            old.as_deref().map(str::as_bytes),
            Some(next.as_bytes()),
        )?;
        skill(
            &s.dir,
            "_drafts",
            n,
            Some(c.proposal.markdown(n).as_bytes()),
            None,
        )?;
        before_commit()?;
        commit(s, c)?;
        Ok(())
    })();
    if result.is_err() {
        // atomic rename can have succeeded even when the subsequent directory fsync fails.
        s.reload_managed()?;
        recover(p, root, s).context("safe cleanup pending; repeat promote in this worktree")?;
        result?;
    }
    if !is_missing(&journal) {
        fs::remove_file(journal)?;
        flush_dir(&s.dir)?;
    }
    Ok(())
}
pub fn current(home: &Path) -> Result<(Project, PathBuf)> {
    let cwd = std::env::current_dir()?;
    let id = project::common_dir(&cwd).context("not a Git worktree")?;
    let p = project::load(home)
        .into_iter()
        .find(|p| p.git_dir == id)
        .context("not a registered project")?;
    let root = project::worktree_root(&cwd, &p).context("no registered worktree")?;
    Ok((p, root))
}
fn answer(op: &str, n: &str) -> Result<bool> {
    let mut line = String::new();
    std::io::stdin().lock().take(128).read_line(&mut line)?;
    Ok(line.trim_end() == format!("{op} {n}"))
}
pub fn promote(home: &Path, n: &str) -> Result<()> {
    let (p, root) = current(home)?;
    let s = Store::management(&p.store)?;
    ensure!(
        is_missing(&s.dir.join("removal.json")),
        "먼저 미완료 제거를 같은 작업 폴더에서 정리하세요."
    );
    if recover(&p, &root, &s)? {
        println!("이전 승인 작업의 상태를 정리했습니다.");
    }
    let choice = snapshot(&p, &root, &s, n)?;
    drop(s);
    show(&choice);
    println!("적용하려면 approve {n} 을 그대로 입력하세요.");
    std::io::stdout().flush()?;
    if !answer("approve", n)? {
        bail!("승인하지 않아 변경하지 않았습니다")
    }
    let mut s = Store::management(&p.store)?;
    ensure!(
        is_missing(&s.dir.join(JOURNAL)) && is_missing(&s.dir.join("removal.json")),
        "a different management operation is pending"
    );
    install_with(&p, &choice, &mut s, || Ok(()))?;
    println!("승격했습니다: {n}");
    Ok(())
}
use std::io::BufRead;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::distill::Decision;
    struct Case {
        tmp: PathBuf,
        root: PathBuf,
        p: Project,
    }
    impl Case {
        fn new(label: &str) -> Self {
            let tmp =
                std::env::temp_dir().join(format!("forge-managed-{}-{label}", std::process::id()));
            fs::create_dir(&tmp).unwrap();
            let tmp = fs::canonicalize(tmp).unwrap();
            let root = tmp.join("repo");
            let dir = tmp.join("registry");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&dir).unwrap();
            assert!(
                project::git_at(&root)
                    .args(["init", "-q"])
                    .status()
                    .unwrap()
                    .success()
            );
            let p = Project {
                git_dir: project::common_dir(&root).unwrap(),
                store: dir,
            };
            Self { tmp, root, p }
        }
        fn ready(&self, n: &str, s: &mut Store, offset: u32) {
            let id = |i| format!("00000000-0000-4000-8000-{i:012}");
            s.record(
                &id(offset),
                5,
                Decision::Create {
                    name: n.into(),
                    description: "synthetic procedure".into(),
                    content: "fixture steps".into(),
                },
            )
            .unwrap();
            s.record(&id(offset + 1), 5, Decision::Reinforce { draft: n.into() })
                .unwrap();
        }
    }
    impl Drop for Case {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.tmp);
        }
    }
    #[test]
    fn validates_reviewed_versions_and_rolls_back_staged_publication() {
        let f = Case::new("rollback");
        let n = "check-fixture";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        let original = snapshot(&f.p, &f.root, &s, n).unwrap();
        let ex = exclude(&f.p).unwrap();
        let before = bytes(&ex).unwrap();
        fs::write(&ex, b"my-new-rules\n").unwrap();
        assert!(install_with(&f.p, &original, &mut s, || Ok(())).is_err());
        assert_eq!(bytes(&ex).unwrap().as_deref(), Some(&b"my-new-rules\n"[..]));
        let chosen = snapshot(&f.p, &f.root, &s, n).unwrap();
        assert!(
            install_with(&f.p, &chosen, &mut s, || anyhow::bail!(
                "synthetic write error"
            ))
            .is_err()
        );
        assert!(s.index.active.is_empty() && !s.dir.join(JOURNAL).exists());
        assert_eq!(bytes(&ex).unwrap().as_deref(), Some(&b"my-new-rules\n"[..]));
        assert!(!s.dir.join("skills").join(n).exists());
        assert!(s.dir.join("_drafts").join(n).join("SKILL.md").is_file());
        for scope in SCOPES {
            assert!(link_target(&f.root, scope, n).unwrap().is_none());
        }
        // Simulate a process dying after publishing one link and the exclude block.
        change_file(
            &s.dir.join(JOURNAL),
            None,
            Some(&serde_json::to_vec(&chosen).unwrap()),
        )
        .unwrap();
        let links = local_dir(&f.root, &[SCOPES[0], "skills"], true)
            .unwrap()
            .unwrap();
        std::os::unix::fs::symlink(s.dir.join("skills").join(n), links.join(n)).unwrap();
        change_file(
            &ex,
            chosen.exclude.as_deref(),
            chosen.new_exclude().as_deref(),
        )
        .unwrap();
        drop(s);
        assert!(Store::open(&f.p.store).is_err());
        let s = Store::management(&f.p.store).unwrap();
        assert!(recover(&f.p, &f.root, &s).unwrap());
        assert!(!links.join(n).is_symlink());
        assert_eq!(bytes(&ex).unwrap(), chosen.exclude);
        assert_ne!(before, chosen.exclude);
    }
    #[test]
    fn refuses_collisions_symlink_parent_and_a_project_at_capacity() {
        let f = Case::new("refusals");
        let n = "one";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        let outside = f.tmp.join("outside");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, f.root.join(".claude")).unwrap();
        assert!(snapshot(&f.p, &f.root, &s, n).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(f.root.join(".claude")).unwrap();
        let d = local_dir(&f.root, &[".agents", "skills"], true)
            .unwrap()
            .unwrap();
        std::os::unix::fs::symlink(&outside, d.join(n)).unwrap();
        assert!(snapshot(&f.p, &f.root, &s, n).is_err());
        assert_eq!(fs::read_link(d.join(n)).unwrap(), outside);
        fs::remove_file(d.join(n)).unwrap();
        for i in 0..10 {
            let name = format!("s{i}");
            f.ready(&name, &mut s, 10 + 3 * i);
            let proposal = snapshot(&f.p, &f.root, &s, &name).unwrap();
            install_with(&f.p, &proposal, &mut s, || Ok(())).unwrap();
        }
        assert!(snapshot(&f.p, &f.root, &s, n).is_err());
        assert_eq!(s.index.active.len(), 10);
    }
    #[test]
    fn a_worktree_ignore_override_cannot_publish_a_private_link() {
        let f = Case::new("ignore");
        let n = "local-only";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        let ex = exclude(&f.p).unwrap();
        let previous = bytes(&ex).unwrap();
        fs::write(f.root.join(".gitignore"), "!/.claude/skills/local-only\n").unwrap();
        let c = snapshot(&f.p, &f.root, &s, n).unwrap();
        assert!(install_with(&f.p, &c, &mut s, || Ok(())).is_err());
        assert!(s.index.active.is_empty() && !s.dir.join(JOURNAL).exists());
        assert_eq!(bytes(&ex).unwrap(), previous);
        for scope in SCOPES {
            assert!(link_target(&f.root, scope, n).unwrap().is_none());
        }
    }
    #[test]
    fn approval_renders_invisible_characters_and_literal_escapes_differently() {
        for ch in [
            '\u{1b}',
            '\r',
            '\u{8}',
            '\u{7f}',
            '\u{9b}',
            '\u{ad}',
            '\u{2028}',
            '\u{2029}',
            '\u{2060}',
            '\u{202e}',
            '\u{e0041}',
            '\t',
        ] {
            let expected: String = ch.escape_unicode().collect();
            assert_eq!(visible(&ch.to_string()), expected);
            assert_ne!(visible(&expected), expected);
        }
        assert_eq!(visible("프로젝트 스킬"), "프로젝트 스킬");
    }
    #[test]
    fn rollback_keeps_ignore_rules_until_links_are_safely_removed() {
        let f = Case::new("rollback-visibility");
        let n = "private-link";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        let c = snapshot(&f.p, &f.root, &s, n).unwrap();
        let link = f.root.join(".claude/skills").join(n);
        let ex = exclude(&f.p).unwrap();
        let before = bytes(&ex).unwrap();
        assert!(
            install_with(&f.p, &c, &mut s, || {
                fs::remove_file(&link)?;
                fs::write(&link, "user edit")?;
                anyhow::bail!("synthetic failure")
            })
            .is_err()
        );
        assert_eq!(fs::read_to_string(&link).unwrap(), "user edit");
        assert_eq!(bytes(&ex).unwrap(), c.new_exclude());
        assert!(s.dir.join(JOURNAL).exists());
        fs::rename(&link, f.tmp.join("preserved-user-file")).unwrap();
        assert!(recover(&f.p, &f.root, &s).unwrap());
        assert_eq!(bytes(&ex).unwrap(), before);
        for scope in SCOPES {
            assert!(link_target(&f.root, scope, n).unwrap().is_none());
        }
    }
    #[test]
    fn removal_conflicts_and_storage_failure_leave_user_files_and_receipts_untouched() {
        use super::removal::{self, Kind};
        let f = Case::new("remove-safety");
        let n = "remove-fixture";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        let ex = exclude(&f.p).unwrap();
        let rules = bytes(&ex).unwrap();
        let ready = snapshot(&f.p, &f.root, &s, n).unwrap();
        install_with(&f.p, &ready, &mut s, || Ok(())).unwrap();
        let actual = s.dir.join("skills").join(n);
        let src = actual.join("SKILL.md");
        let start = fs::read(&src).unwrap();
        let extra = actual.join("notes.md");
        fs::write(&extra, "user-owned").unwrap();
        assert!(removal::snapshot_remove(&f.p, &f.root, &s, n, None).is_err());
        assert_eq!(fs::read_to_string(&extra).unwrap(), "user-owned");
        fs::remove_file(extra).unwrap();
        let link = f.root.join(".claude/skills").join(n);
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&f.tmp, &link).unwrap();
        assert!(removal::snapshot_remove(&f.p, &f.root, &s, n, None).is_err());
        assert_eq!(fs::read_link(&link).unwrap(), f.tmp);
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        let choice = removal::snapshot_remove(&f.p, &f.root, &s, n, Some(Kind::Active)).unwrap();
        assert!(
            removal::uninstall_with(&f.p, &mut s, &choice, || anyhow::bail!("synthetic failure"))
                .is_err()
        );
        assert_eq!(fs::read(&src).unwrap(), start);
        assert!(s.index.active.contains_key(n));
        for scope in SCOPES {
            assert_eq!(
                link_target(&f.root, scope, n).unwrap(),
                Some(actual.clone())
            );
        }
        removal::uninstall_with(&f.p, &mut s, &choice, || Ok(())).unwrap();
        for scope in SCOPES {
            assert_eq!(link_target(&f.root, scope, n).unwrap(), None);
        }
        assert_eq!(bytes(&ex).unwrap(), rules);
        assert!(!src.exists());
        assert!(s.index.active.is_empty() && s.index.installed.is_empty());
        assert!(removal::snapshot_remove(&f.p, &f.root, &s, n, None).is_err());
    }
    #[test]
    fn removal_reopens_pending_journal_and_does_not_resurrect_another_skill() {
        use super::removal::{self, Kind};
        let f = Case::new("remove-crash");
        let n = "pending";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        f.ready("untouched", &mut s, 10);
        let c = removal::snapshot_remove(&f.p, &f.root, &s, n, Some(Kind::Draft)).unwrap();
        let neighbor = s.index.drafts["untouched"].clone();
        change_file(
            &s.dir.join("removal.json"),
            None,
            Some(&serde_json::to_vec(&c).unwrap()),
        )
        .unwrap();
        skill(
            &s.dir,
            "_drafts",
            n,
            Some(s.index.drafts[n].markdown(n).as_bytes()),
            None,
        )
        .unwrap();
        drop(s);
        assert!(Store::open(&f.p.store).is_err());
        let mut s = Store::management(&f.p.store).unwrap();
        assert!(removal::undo(&f.p, &f.root, &s).unwrap());
        assert_eq!(
            unique_skill(&s.dir, "_drafts", n).unwrap(),
            Some(s.index.drafts[n].markdown(n).into_bytes())
        );
        removal::uninstall_with(&f.p, &mut s, &c, || Ok(())).unwrap();
        assert_eq!(s.index.drafts["untouched"], neighbor);
        assert!(removal::uninstall_with(&f.p, &mut s, &c, || Ok(())).is_err());
    }
    #[test]
    fn patch_uses_reviewed_base_and_preserves_active_on_failed_commit() {
        let f = Case::new("patch");
        let n = "local-only";
        let mut s = Store::open(&f.p.store).unwrap();
        f.ready(n, &mut s, 1);
        let one = snapshot(&f.p, &f.root, &s, n).unwrap();
        install_with(&f.p, &one, &mut s, || Ok(())).unwrap();
        let file = s.dir.join("skills").join(n).join("SKILL.md");
        let original = fs::read(&file).unwrap();
        s.record(
            "00000000-0000-4000-8000-000000000003",
            5,
            Decision::Patch {
                target_skill: n.into(),
                diff_summary: "correct order".into(),
                updated_content: "revised procedure".into(),
            },
        )
        .unwrap();
        assert!(snapshot(&f.p, &f.root, &s, n).is_err());
        s.record(
            "00000000-0000-4000-8000-000000000004",
            5,
            Decision::Reinforce { draft: n.into() },
        )
        .unwrap();
        let two = snapshot(&f.p, &f.root, &s, n).unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);
        assert!(
            install_with(&f.p, &two, &mut s, || anyhow::bail!(
                "synthetic patch error"
            ))
            .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), original);
        assert!(s.index.drafts.contains_key(n) && s.index.replaced.is_empty());
        install_with(&f.p, &two, &mut s, || Ok(())).unwrap();
        assert_eq!(s.index.replaced[n].markdown(n).as_bytes(), original);
        assert!(
            fs::read_to_string(file)
                .unwrap()
                .contains("revised procedure")
        );
        assert_eq!(s.index.active[n].evidence.len(), 4);
        for scope in SCOPES {
            assert_eq!(
                link_target(&f.root, scope, n).unwrap(),
                Some(s.dir.join("skills").join(n))
            );
        }
        assert!(
            project::git_at(&f.root)
                .args([
                    "check-ignore",
                    "--",
                    ".claude/skills/local-only",
                    ".agents/skills/local-only"
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}
