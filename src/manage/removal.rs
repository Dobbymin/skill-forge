use super::*;
use clap::ValueEnum;
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Draft,
    Active,
}
pub(super) const REMOVE: &str = "removal.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    name: String,
    root: PathBuf,
    kind: Kind,
    item: Draft,
    exclude: Option<Vec<u8>>,
}

impl Choice {
    fn area(&self) -> &'static str {
        match self.kind {
            Kind::Draft => "_drafts",
            Kind::Active => "skills",
        }
    }
    fn exclude_after(&self) -> Result<Option<Vec<u8>>> {
        if self.kind == Kind::Draft {
            return Ok(None);
        }
        let original = self
            .exclude
            .as_ref()
            .context("missing managed ignore rules")?;
        let block = ignore_block(&self.name);
        let mut places = original
            .windows(block.len())
            .enumerate()
            .filter(|(_, v)| *v == block);
        let (idx, _) = places.next().context("managed ignore block missing")?;
        ensure!(places.next().is_none(), "ambiguous ignore block");
        let mut out = original.clone();
        out.drain(idx..idx + block.len());
        Ok(Some(out))
    }
}
fn selected(i: &Index, n: &str, kind: Option<Kind>) -> Result<Kind> {
    let draft = i.drafts.contains_key(n);
    let active = i.active.contains_key(n);
    match (kind, draft, active) {
        (None, true, true) => {
            bail!("초안과 활성 스킬이 함께 있습니다. 먼저 --kind draft로 수정 제안을 정리하세요.")
        }
        (None, true, _) | (Some(Kind::Draft), true, _) => Ok(Kind::Draft),
        (None, false, true) | (Some(Kind::Active), false, true) => Ok(Kind::Active),
        (Some(Kind::Active), true, true) => bail!("먼저 수정 제안을 정리하세요."),
        _ => bail!("이 프로젝트가 관리하는 항목이 아닙니다."),
    }
}
pub(super) fn snapshot_remove(
    p: &Project,
    root: &Path,
    s: &Store,
    n: &str,
    k: Option<Kind>,
) -> Result<Choice> {
    ensure!(draft::name(n), "invalid skill name");
    let kind = selected(&s.index, n, k)?;
    snapshot_kind(p, root, s, n, kind)
}
/// Every condition for removing this item, except that a pending change must go first.
pub(super) fn snapshot_kind(
    p: &Project,
    root: &Path,
    s: &Store,
    n: &str,
    kind: Kind,
) -> Result<Choice> {
    validate_project(p, root)?;
    let (item, ignore) = match kind {
        Kind::Draft => (&s.index.drafts[n], None),
        Kind::Active => {
            ensure!(
                s.index.installed.get(n).map(PathBuf::as_path) == Some(root),
                "not the installation worktree"
            );
            let target = s.dir.join("skills").join(n);
            for scope in SCOPES {
                ensure!(
                    link_target(root, scope, n)?.as_ref() == Some(&target),
                    "link missing or changed; preserved"
                );
            }
            check_untracked(root, n)?;
            (&s.index.active[n], bytes(&exclude(p)?)?)
        }
    };
    let c = Choice {
        name: n.into(),
        root: root.into(),
        kind,
        item: item.clone(),
        exclude: ignore,
    };
    c.exclude_after()?;
    ensure!(
        unique_skill(&s.dir, c.area(), n)?.as_deref() == Some(c.item.markdown(n).as_bytes()),
        "managed file differs; preserved"
    );
    Ok(c)
}
fn present<'s>(i: &'s Index, c: &Choice) -> Option<&'s Draft> {
    match c.kind {
        Kind::Draft => i.drafts.get(&c.name),
        Kind::Active => i.active.get(&c.name),
    }
}
pub(super) fn undo(p: &Project, root: &Path, s: &Store) -> Result<bool> {
    let path = s.dir.join(REMOVE);
    if is_missing(&path) {
        return Ok(false);
    }
    let c: Choice = serde_json::from_slice(&bytes(&path)?.context("missing removal journal")?)?;
    ensure!(
        root == c.root && draft::name(&c.name) && c.item.validate(),
        "unexpected removal journal or worktree"
    );
    validate_project(p, root)?;
    // The canonical index is committed last. A crash after that point has nothing left to undo.
    if let Some(item) = present(&s.index, &c) {
        ensure!(item == &c.item, "stale removal journal");
        let n = &c.name;
        if c.kind == Kind::Active {
            ensure!(
                s.index.installed.get(n).map(PathBuf::as_path) == Some(root),
                "unowned target"
            );
            check_untracked(root, n)?;
        }
        restore_skill(
            &s.dir,
            c.area(),
            n,
            Some(c.item.markdown(n).as_bytes()),
            None,
        )?;
        if c.kind == Kind::Active {
            restore_file(
                &exclude(p)?,
                c.exclude.as_deref(),
                c.exclude_after()?.as_deref(),
            )?;
            let expected = s.dir.join("skills").join(n);
            for scope in SCOPES {
                match link_target(root, scope, n)? {
                    Some(dest) => ensure!(dest == expected, "changed link; preserved"),
                    None => {
                        let parent = local_dir(root, &[scope, "skills"], true)?
                            .context("missing link directory")?;
                        std::os::unix::fs::symlink(&expected, parent.join(n))?;
                        flush_dir(&parent)?;
                    }
                }
            }
        }
    } else if c.kind == Kind::Active {
        ensure!(
            !s.index.installed.contains_key(&c.name),
            "ambiguous installation receipt"
        );
    }
    fs::remove_file(path)?;
    flush_dir(&s.dir)?;
    Ok(true)
}
pub(super) fn uninstall_with(
    p: &Project,
    s: &mut Store,
    c: &Choice,
    barrier: impl FnOnce() -> Result<()>,
) -> Result<()> {
    withdraw(p, s, c, false, barrier)
}
/// Take an item out of use. `keep` files its text under `retired` in the same commit.
pub(super) fn withdraw(
    p: &Project,
    s: &mut Store,
    c: &Choice,
    keep: bool,
    barrier: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let root = &c.root;
    let n = &c.name;
    ensure!(
        snapshot_remove(p, root, s, n, Some(c.kind))? == *c,
        "item changed after review"
    );
    let journal = s.dir.join(REMOVE);
    change_file(&journal, None, Some(&serde_json::to_vec(c)?))?;
    let result = (|| -> Result<()> {
        let mut next = s.index.clone();
        if keep {
            let mut key = n.clone();
            let mut i = 1;
            while next.retired.contains_key(&key) {
                i += 1;
                key = format!("{n}~{i}");
            }
            next.retired.insert(key, c.item.clone());
        }
        match c.kind {
            Kind::Draft => {
                next.drafts.remove(n);
            }
            Kind::Active => {
                let target = s.dir.join("skills").join(n);
                for scope in SCOPES {
                    ensure!(
                        link_target(root, scope, n)?.as_ref() == Some(&target),
                        "changed link; preserved"
                    );
                    let parent = local_dir(root, &[scope, "skills"], false)?
                        .context("missing link directory")?;
                    fs::remove_file(parent.join(n))?;
                    flush_dir(&parent)?;
                }
                change_file(
                    &exclude(p)?,
                    c.exclude.as_deref(),
                    c.exclude_after()?.as_deref(),
                )?;
                next.active.remove(n);
                next.installed.remove(n);
            }
        }
        skill(
            &s.dir,
            c.area(),
            n,
            Some(c.item.markdown(n).as_bytes()),
            None,
        )?;
        barrier()?;
        s.publish_managed(next)
    })();
    if result.is_err() {
        s.reload_managed()?;
        undo(p, root, s).context("cleanup pending; repeat remove in the same worktree")?;
        result?;
    }
    if !is_missing(&journal) {
        fs::remove_file(journal)?;
        flush_dir(&s.dir)?;
    }
    Ok(())
}
pub fn remove(home: &Path, n: &str, k: Option<Kind>) -> Result<()> {
    let (p, root) = current(home)?;
    let s = Store::management(&p.store)?;
    ensure!(
        is_missing(&s.dir.join(JOURNAL)),
        "먼저 같은 작업 폴더에서 미완료 승격을 정리하세요."
    );
    let recovered = undo(&p, &root, &s)?;
    if recovered {
        println!("이전 제거 요청의 상태를 정리했습니다.");
    }
    let c = snapshot_remove(&p, &root, &s, n, k)?;
    drop(s);
    println!(
        "제거 대상: {} / {} (근거 {}개)",
        if c.kind == Kind::Active {
            "활성 스킬"
        } else {
            "초안"
        },
        n,
        c.item.evidence.len()
    );
    println!("  로컬 저장소: {}/{}/SKILL.md", c.area(), n);
    if c.kind == Kind::Active {
        for scope in SCOPES {
            println!("  프로젝트 링크: {scope}/skills/{n}");
        }
    }
    println!("제거하려면 remove {n} 을 그대로 입력하세요.");
    std::io::stdout().flush()?;
    if !answer("remove", n)? {
        bail!("승인하지 않아 변경하지 않았습니다")
    }
    let mut s = Store::management(&p.store)?;
    ensure!(
        is_missing(&s.dir.join(JOURNAL)) && is_missing(&s.dir.join(REMOVE)),
        "pending management operation"
    );
    uninstall_with(&p, &mut s, &c, || Ok(()))?;
    println!("제거했습니다: {n}");
    Ok(())
}
pub fn list(home: &Path, all: bool) -> Result<()> {
    let mut projects = if all {
        project::load(home)
    } else {
        vec![current(home)?.0]
    };
    projects.sort_by(|a, b| a.git_dir.cmp(&b.git_dir));
    if projects.is_empty() {
        println!("등록된 프로젝트가 없습니다.");
    }
    let mut failures = 0;
    for p in projects {
        let project_name = p
            .git_dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .unwrap_or("project");
        let id = p
            .store
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or("local");
        println!(
            "프로젝트: {} ({})",
            visible(&crate::redact::redact(project_name)),
            visible(id)
        );
        let Ok(s) = Store::access(&p.store, false) else {
            eprintln!("상태를 확인할 수 없습니다. 진행 중인 저장을 먼저 정리하세요.");
            failures += 1;
            continue;
        };
        println!("  활성 {}/{}", s.index.active.len(), LIMIT);
        if s.index.active.is_empty() && s.index.drafts.is_empty() && s.index.retired.is_empty() {
            println!("  항목 없음");
        }
        for (n, d) in &s.index.drafts {
            println!(
                "  {} {} {} / 근거 {}개",
                if d.evidence.len() >= 2 {
                    "승격 가능"
                } else {
                    "초안"
                },
                if d.patch.is_some() {
                    "(수정)"
                } else {
                    "(신규)"
                },
                n,
                d.evidence.len()
            );
        }
        for (n, d) in &s.index.active {
            println!("  활성 {} / 근거 {}개", n, d.evidence.len());
        }
        for n in s.index.retired.keys() {
            println!("  보관 {n}");
        }
    }
    ensure!(failures == 0, "일부 프로젝트 목록을 읽지 못했습니다.");
    Ok(())
}
