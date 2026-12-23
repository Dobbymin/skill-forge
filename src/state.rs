use crate::draft::{self, Catalog};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    sessions: BTreeMap<String, Entry>,
    #[serde(default)]
    pub drafts: Catalog,
    #[serde(default)]
    pub active: Catalog,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub installed: BTreeMap<String, PathBuf>,
    /// Refused or unused skills. Kept for reading back; their sessions cannot vote again.
    /// A later item of the same name is filed as `name~2`, so no text is ever replaced.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retired: Catalog,
    /// Earlier texts of changed skills, filed the same way. The active skill inherits their
    /// sessions, so these are not counted as separate evidence.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub replaced: Catalog,
    #[serde(default)]
    version: u8,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    quarantined_legacy: std::collections::BTreeSet<String>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    offset: u64,
    decision: crate::distill::Decision,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    before: Index,
    after: Index,
}
pub struct Store {
    pub dir: PathBuf,
    _lock: File,
    pub index: Index,
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}
pub fn session_id(p: &Path) -> Option<&str> {
    p.file_stem()?.to_str().filter(|id| valid_id(id))
}
fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<Option<T>> {
    match fs::symlink_metadata(p) {
        Ok(m) => {
            ensure!(m.is_file(), "invalid state file");
            Ok(Some(serde_json::from_reader(File::open(p)?)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("missing output directory")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let tmp = dir.join(format!(".state-{}-{stamp}", std::process::id()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&tmp)?;
    let mut put = || -> Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    };
    let result = put();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn ensure_dir(dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) => ensure!(m.is_dir(), "managed directory is not a real directory"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut d = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                d.mode(0o700);
            }
            d.create(dir)?;
            File::open(dir.parent().context("no parent")?)?.sync_all()?;
        }
        Err(e) => return Err(e.into()),
    };
    Ok(())
}
/// Files an item under the first free key: `name`, `name~2`, and so on.
#[cfg(unix)]
pub fn file(shelf: &mut Catalog, n: &str, item: crate::draft::Draft) {
    let mut key = n.to_owned();
    let mut i = 1;
    while shelf.contains_key(&key) {
        i += 1;
        key = format!("{n}~{i}");
    }
    shelf.insert(key, item);
}
impl Index {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version <= 1
                && self
                    .installed
                    .iter()
                    .all(|(n, p)| self.active.contains_key(n) && p.is_absolute())
                && self.sessions.keys().all(|id| valid_id(id))
                && self
                    .drafts
                    .iter()
                    .chain(self.active.iter())
                    .all(|(name, d)| draft::name(name) && d.validate())
                && self.retired.iter().chain(&self.replaced).all(|(key, d)| {
                    draft::name(key.split('~').next().unwrap_or_default()) && d.validate()
                }),
            "invalid local catalog"
        );
        let mut seen = std::collections::BTreeSet::new();
        for d in self
            .drafts
            .values()
            .chain(self.active.values())
            .chain(self.retired.values())
        {
            ensure!(
                d.evidence
                    .iter()
                    .all(|id| self.sessions.contains_key(id) && seen.insert(id)),
                "invalid evidence attribution"
            );
        }
        for (id, e) in &self.sessions {
            if self.version == 0 || self.quarantined_legacy.contains(id) {
                let safe_legacy = match &e.decision {
                    crate::distill::Decision::Skip { reason } => {
                        crate::redact::redact(reason) == *reason
                    }
                    crate::distill::Decision::Create {
                        name,
                        description,
                        content,
                    } => {
                        (1..=64).contains(&name.len())
                            && name
                                .bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                            && [name.as_str(), description.as_str(), content.as_str()]
                                .into_iter()
                                .all(|s| crate::redact::redact(s) == s)
                    }
                    _ => false,
                };
                ensure!(safe_legacy, "invalid legacy decision");
            } else {
                crate::distill::validate(&e.decision)?;
            }
        }
        ensure!(
            self.quarantined_legacy
                .iter()
                .all(|id| self.sessions.contains_key(id) && !seen.contains(id)),
            "invalid legacy quarantine"
        );
        Ok(())
    }
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        Self::access(dir, true)
    }
    pub fn access(dir: &Path, write: bool) -> Result<Self> {
        Self::locked(dir, write, false)
    }
    #[cfg(unix)]
    pub fn management(dir: &Path) -> Result<Self> {
        Self::locked(dir, false, true)
    }
    #[cfg(unix)]
    pub fn publish_managed(&mut self, next: Index) -> Result<()> {
        next.validate()?;
        atomic(&self.dir.join("state.json"), &serde_json::to_vec(&next)?)?;
        self.index = next;
        Ok(())
    }
    #[cfg(unix)]
    pub fn reload_managed(&mut self) -> Result<()> {
        self.index = read(&self.dir.join("state.json"))?.unwrap_or_default();
        self.index.validate()
    }
    fn locked(dir: &Path, write: bool, management: bool) -> Result<Self> {
        let dir = fs::canonicalize(dir).context("cannot locate local registry")?;
        ensure!(
            crate::project::common_dir(&dir).is_none(),
            "state location is inside a Git repository"
        );
        for a in dir.ancestors() {
            match fs::symlink_metadata(a.join(".git")) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => anyhow::bail!("cannot verify state location outside worktrees"),
            }
        }
        let lock = File::open(&dir)?;
        lock.lock()?;
        ensure!(
            management
                || ["promotion.json","removal.json"].into_iter().all(|name|matches!(fs::symlink_metadata(dir.join(name)),Err(e) if e.kind()==std::io::ErrorKind::NotFound)),
            "finish the pending management operation in its worktree"
        );
        let index: Index = read(&dir.join("state.json"))?.unwrap_or_default();
        index.validate()?;
        let mut store = Self {
            dir,
            _lock: lock,
            index,
        };
        if let Some(pending) = read::<Pending>(&store.dir.join("draft-transaction.json"))? {
            ensure!(write, "a previous save needs recovery with run");
            store.finish(&pending)?;
        }
        if store.index.version == 0 && !store.index.sessions.is_empty() {
            let mut next = store.index.clone();
            next.version = 1;
            let mut groups: BTreeMap<&str, Vec<(&String, &Entry)>> = BTreeMap::new();
            for (id, e) in &next.sessions {
                if let crate::distill::Decision::Create { name, .. } = &e.decision {
                    groups.entry(name).or_default().push((id, e));
                }
            }
            for entries in groups.values() {
                let sample = &entries[0].1.decision;
                if crate::distill::validate(sample).is_err()
                    || !entries.iter().all(|(_, e)| &e.decision == sample)
                {
                    next.quarantined_legacy
                        .extend(entries.iter().map(|(id, _)| (*id).clone()));
                    continue;
                }
                let crate::distill::Decision::Create { name, .. } = sample else {
                    unreachable!()
                };
                draft::apply(&mut next.drafts, &next.active, entries[0].0, sample)?;
                next.drafts
                    .get_mut(name)
                    .context("missing migrated draft")?
                    .evidence
                    .extend(entries.iter().skip(1).map(|(id, _)| (*id).clone()));
            }
            if write {
                store.replace(next)?;
            } else {
                store.index = next;
            }
        }
        Ok(store)
    }
    pub fn completed(&self, id: &str, offset: u64) -> bool {
        self.index
            .sessions
            .get(id)
            .is_some_and(|e| e.offset >= offset)
    }
    pub fn catalog(&self) -> String {
        let mut s = String::new();
        for (tag, items) in [
            ("Pending drafts", &self.index.drafts),
            ("Managed active skills", &self.index.active),
        ] {
            if !items.is_empty() {
                s.push_str(&format!("\n## {tag}\n"));
                for (n, d) in items {
                    s.push_str(&format!("- {n}: {}\n", d.description));
                }
            }
        }
        s
    }
    // Appended records may change the model's proposal, but cannot earn another vote.
    pub fn already_counted(&self, id: &str) -> bool {
        self.index
            .drafts
            .values()
            .chain(self.index.active.values())
            .chain(self.index.retired.values())
            .any(|d| d.evidence.contains(id))
    }
    pub fn verify_decision(&self, d: &crate::distill::Decision) -> Result<()> {
        if let crate::distill::Decision::Reinforce { draft } = d {
            ensure!(self.index.drafts.contains_key(draft), "no such draft");
        }
        if let crate::distill::Decision::Patch { target_skill, .. } = d {
            let current = self
                .index
                .active
                .get(target_skill)
                .context("not a managed active skill")?;
            ensure!(
                draft::file_at(&self.dir, "skills", target_skill)?
                    == Some(current.markdown(target_skill)),
                "managed active version changed"
            );
        }
        Ok(())
    }
    pub fn record(
        &mut self,
        id: &str,
        offset: u64,
        decision: crate::distill::Decision,
    ) -> Result<()> {
        let decision = if self.already_counted(id) {
            crate::distill::Decision::Skip {
                reason: String::new(),
            }
        } else {
            decision
        };
        self.verify_decision(&decision)?;
        let mut next = self.index.clone();
        next.version = 1;
        draft::apply(&mut next.drafts, &next.active, id, &decision)?;
        next.quarantined_legacy.remove(id);
        next.sessions
            .insert(id.to_owned(), Entry { offset, decision });
        self.replace(next)
    }
    fn replace(&mut self, next: Index) -> Result<()> {
        // A caller retaining this Store after a failed finish cannot overwrite a pending commit.
        ensure!(
            matches!(fs::symlink_metadata(self.dir.join("draft-transaction.json")),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "finish previous transaction before another write"
        );
        next.validate()?;
        if next.drafts == self.index.drafts && next.active == self.index.active {
            atomic(&self.dir.join("state.json"), &serde_json::to_vec(&next)?)?;
            self.index = next;
            return Ok(());
        }
        let p = Pending {
            before: self.index.clone(),
            after: next,
        };
        self.views(&p, false)?; // Reject a collision before reserving the transaction.
        atomic(
            &self.dir.join("draft-transaction.json"),
            &serde_json::to_vec(&p)?,
        )?;
        self.finish(&p)
    }
    fn finish(&mut self, p: &Pending) -> Result<()> {
        p.before.validate()?;
        p.after.validate()?;
        ensure!(
            self.index == p.before || self.index == p.after,
            "stale draft transaction"
        );
        self.views(p, true)?;
        atomic(&self.dir.join("state.json"), &serde_json::to_vec(&p.after)?)?;
        fs::remove_file(self.dir.join("draft-transaction.json"))?;
        File::open(&self.dir)?.sync_all()?;
        self.index = p.after.clone();
        Ok(())
    }
    fn views(&self, p: &Pending, replay: bool) -> Result<()> {
        // The journal is redo-only; either the old or the exact proposed bytes are acceptable
        // during recovery. It never contains a user-controlled path to open or replace.
        ensure!(
            p.before.active == p.after.active && p.before.installed == p.after.installed,
            "draft transaction cannot modify active skills"
        );
        for (n, d) in &p.after.drafts {
            if p.before.drafts.get(n) == Some(d) {
                continue;
            }
            let before = p.before.drafts.get(n).map(|v| v.markdown(n));
            let after = d.markdown(n);
            let actual = draft::file_at(&self.dir, "_drafts", n)?;
            let area = self.dir.join("_drafts");
            let dir = area.join(n);
            if replay && actual.as_ref() == Some(&after) {
                continue;
            }
            ensure!(actual == before, "draft contents conflict");
            if !replay && before.is_none() {
                ensure!(
                    matches!(fs::symlink_metadata(&dir),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                    "draft directory collision"
                );
            }
            if replay {
                ensure_dir(&area)?;
                ensure_dir(&dir)?;
                atomic(&dir.join("SKILL.md"), after.as_bytes())?;
            }
        }
        ensure!(
            p.before
                .drafts
                .keys()
                .all(|n| p.after.drafts.contains_key(n)),
            "unexpected draft removal"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn abrupt_exit_releases_lock_and_ignores_unpublished_state() {
        const FLAG: &str = "FORGE_SYNTHETIC_CRASH_STORE";
        if let Some(dir) = std::env::var_os(FLAG) {
            let dir = PathBuf::from(dir);
            let store = Store::open(&dir).unwrap();
            assert!(store.completed("00000000-0000-4000-8000-000000000001", 2));
            fs::write(dir.join(".state-synthetic-crash"), b"{").unwrap();
            // Exit without running Drop, as when the process is terminated mid-write.
            std::process::exit(23)
        }
        let temp = std::env::temp_dir().join(format!("forge-crash-store-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let decision = || crate::distill::Decision::Skip {
            reason: String::new(),
        };
        Store::open(&temp)
            .unwrap()
            .record("00000000-0000-4000-8000-000000000001", 2, decision())
            .unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "state::tests::abrupt_exit_releases_lock_and_ignores_unpublished_state",
            ])
            .env(FLAG, &temp)
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(23));
        let mut resumed = Store::open(&temp).unwrap();
        assert!(resumed.completed("00000000-0000-4000-8000-000000000001", 2));
        assert!(!resumed.completed("00000000-0000-4000-8000-000000000002", 1));
        resumed
            .record("00000000-0000-4000-8000-000000000002", 1, decision())
            .unwrap();
        drop(resumed);
        assert!(
            Store::open(&temp)
                .unwrap()
                .completed("00000000-0000-4000-8000-000000000002", 1)
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn fenced_drafts_and_pending_commit_recovery() {
        use crate::distill::Decision::*;
        let temp = std::env::temp_dir().join(format!("forge-draft-journal-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let ids = [
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
            "00000000-0000-4000-8000-000000000003",
        ];
        let make = || Create {
            name: "check-first".into(),
            description: "Fixture trigger".into(),
            content: "Original fixture body".into(),
        };
        let add = || Reinforce {
            draft: "check-first".into(),
        };
        let mut s = Store::open(&temp).unwrap();
        s.record(ids[0], 12, make()).unwrap();
        s.record(ids[0], 24, add()).unwrap();
        assert_eq!(s.index.drafts["check-first"].evidence.len(), 1);
        s.record(
            ids[0],
            25,
            Create {
                name: "unrelated".into(),
                description: "another".into(),
                content: "more".into(),
            },
        )
        .unwrap();
        assert!(s.completed(ids[0], 25));
        assert!(!s.index.drafts.contains_key("unrelated"));
        assert!(s.record(ids[1], 14, make()).is_err());
        assert!(
            s.record(
                ids[1],
                14,
                Reinforce {
                    draft: "not-managed".into()
                }
            )
            .is_err()
        );
        let mut next = s.index.clone();
        draft::apply(&mut next.drafts, &next.active, ids[1], &add()).unwrap();
        next.sessions.insert(
            ids[1].into(),
            Entry {
                decision: add(),
                offset: 14,
            },
        );
        let pending = Pending {
            before: s.index.clone(),
            after: next,
        };
        atomic(
            &temp.join("draft-transaction.json"),
            &serde_json::to_vec(&pending).unwrap(),
        )
        .unwrap();
        let original_journal = fs::read(temp.join("draft-transaction.json")).unwrap();
        assert!(
            s.record(
                ids[2],
                4,
                Skip {
                    reason: String::new()
                }
            )
            .is_err()
        );
        assert_eq!(
            fs::read(temp.join("draft-transaction.json")).unwrap(),
            original_journal
        );
        s.views(&pending, true).unwrap();
        drop(s); // Crash after the proposal view, before the checkpoint.
        assert!(Store::access(&temp, false).is_err());
        let mut s = Store::open(&temp).unwrap();
        assert!(s.completed(ids[1], 14));
        let d = &s.index.drafts["check-first"];
        assert_eq!(d.evidence.len(), 2);
        assert_eq!(
            draft::file_at(&temp, "_drafts", "check-first").unwrap(),
            Some(d.markdown("check-first"))
        );
        let patch = || Patch {
            target_skill: "check-first".into(),
            diff_summary: "Adjust the fixture".into(),
            updated_content: "Changed fixture".into(),
        };
        assert!(s.record(ids[2], 20, patch()).is_err());
        // Supply a legitimate activation fixture, not an installed external skill.
        let old = s.index.drafts.remove("check-first").unwrap();
        fs::remove_dir_all(temp.join("_drafts/check-first")).unwrap();
        let file = temp.join("skills/check-first/SKILL.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, old.markdown("check-first")).unwrap();
        s.index.active.insert("check-first".into(), old.clone());
        atomic(
            &temp.join("state.json"),
            &serde_json::to_vec(&s.index).unwrap(),
        )
        .unwrap();
        s.record(ids[2], 20, patch()).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            old.markdown("check-first")
        );
        assert!(s.index.drafts["check-first"].patch.is_some());
        fs::write(&file, "manually changed").unwrap();
        assert!(s.verify_decision(&patch()).is_err());
        drop(s);
        fs::remove_dir_all(temp).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn conflicting_draft_and_link_do_not_commit_a_session_or_overwrite_files() {
        use std::os::unix::fs::symlink;
        let temp =
            std::env::temp_dir().join(format!("forge-draft-collision-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let mut s = Store::open(&temp).unwrap();
        let outside = temp.join("external");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, temp.join("_drafts")).unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        let op = || crate::distill::Decision::Create {
            name: "safe".into(),
            description: "desc".into(),
            content: "body".into(),
        };
        assert!(s.record(id, 5, op()).is_err());
        assert!(!s.completed(id, 5));
        assert!(outside.read_dir().unwrap().next().is_none());
        fs::remove_file(temp.join("_drafts")).unwrap();
        let skill = temp.join("_drafts/safe");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "keep me").unwrap();
        assert!(s.record(id, 5, op()).is_err());
        assert_eq!(
            fs::read_to_string(skill.join("SKILL.md")).unwrap(),
            "keep me"
        );
        assert!(!temp.join("draft-transaction.json").exists());
        assert!(!temp.join("state.json").exists());
        drop(s);
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn preserves_legacy_offsets_and_quarantines_conflicts_without_retransmission() {
        let temp = std::env::temp_dir().join(format!("forge-draft-legacy-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let mut data = serde_json::Map::new();
        for (i, n, t) in [
            (1, "conflict", "one"),
            (2, "conflict", "two"),
            (3, "---", "old valid"),
            (4, "offline", "valid"),
        ] {
            data.insert(format!("00000000-0000-4000-8000-{i:012}"),serde_json::json!({"offset":99,"decision":{"action":"create","name":n,"description":if i==3{"long\nlegacy"}else{"desc"},"content":t}}));
        }
        let raw = serde_json::to_vec(&serde_json::json!({"sessions":data})).unwrap();
        fs::write(temp.join("state.json"), &raw).unwrap();
        let preview = Store::access(&temp, false).unwrap();
        assert_eq!(preview.index.quarantined_legacy.len(), 3);
        assert_eq!(preview.index.drafts.len(), 1);
        assert!(!preview.catalog().contains("conflict"));
        drop(preview);
        assert_eq!(fs::read(temp.join("state.json")).unwrap(), raw);
        assert!(!temp.join("_drafts").exists());
        let real = Store::open(&temp).unwrap();
        assert_eq!(real.index.sessions.len(), 4);
        drop(real);
        assert!(temp.join("_drafts/offline/SKILL.md").is_file());
        assert!(!temp.join("_drafts/conflict").exists());
        let real = Store::open(&temp).unwrap();
        assert_eq!(real.index.quarantined_legacy.len(), 3);
        assert_eq!(
            real.index.sessions["00000000-0000-4000-8000-000000000003"].offset,
            99
        );
        drop(real);
        fs::remove_dir_all(temp).unwrap();
    }
}
