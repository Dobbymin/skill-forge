use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    sessions: BTreeMap<String, Entry>,
}
#[derive(Serialize, Deserialize)]
struct Entry {
    offset: u64,
    decision: crate::distill::Decision,
}
pub struct Store {
    dir: PathBuf,
    _lock: File,
    index: Index,
}

pub fn session_id(path: &Path) -> Option<&str> {
    // The file's standard session UUID is safe to store; arbitrary filenames are not.
    let id = path.file_stem()?.to_str()?;
    (id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        }))
    .then_some(id)
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        let dir = fs::canonicalize(dir).context("cannot locate local registry")?;
        ensure!(
            crate::project::common_dir(&dir).is_none(),
            "state location is inside a Git repository"
        );
        // Even a Git safe-directory/configuration error must not turn a worktree
        // into an apparently safe local storage location.
        for ancestor in dir.ancestors() {
            match fs::symlink_metadata(ancestor.join(".git")) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => anyhow::bail!("cannot verify state location outside worktrees"),
            }
        }
        let lock = File::open(&dir).context("cannot open project lock")?;
        lock.lock().context("cannot acquire project lock")?;
        let path = dir.join("state.json");
        let index = match fs::symlink_metadata(&path) {
            Ok(meta) => {
                ensure!(meta.is_file(), "invalid state file");
                serde_json::from_reader(File::open(&path).context("cannot read state")?)
                    .context("cannot decode project state")?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Index::default(),
            Err(_) => anyhow::bail!("cannot inspect state"),
        };
        Ok(Self {
            dir,
            _lock: lock,
            index,
        })
    }
    pub fn completed(&self, id: &str, offset: u64) -> bool {
        self.index
            .sessions
            .get(id)
            .is_some_and(|rec| rec.offset >= offset)
    }
    pub fn record(
        &mut self,
        id: &str,
        offset: u64,
        decision: crate::distill::Decision,
    ) -> Result<()> {
        self.index
            .sessions
            .insert(id.to_owned(), Entry { offset, decision });
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let tmp = self
            .dir
            .join(format!(".state-{}-{stamp}", std::process::id()));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).context("cannot stage project state")?;
        let mut write = || -> Result<()> {
            serde_json::to_writer(&mut file, &self.index)?;
            file.flush()?;
            file.sync_all()?;
            fs::rename(&tmp, self.dir.join("state.json"))?;
            File::open(&self.dir)?.sync_all()?;
            Ok(())
        };
        let result = write();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.context("cannot commit project state")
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
            assert!(store.completed("first", 2));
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
            .record("first", 2, decision())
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
        assert!(resumed.completed("first", 2));
        assert!(!resumed.completed("second", 1));
        resumed.record("second", 1, decision()).unwrap();
        drop(resumed);
        assert!(Store::open(&temp).unwrap().completed("second", 1));
        fs::remove_dir_all(temp).unwrap();
    }
}
