use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Project {
    pub git_dir: PathBuf,
    pub store: PathBuf,
}

// Drop inherited Git overrides so a hook or CI environment cannot accidentally
// identify every transcript as the caller's repository.
pub fn git_at(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).stdin(Stdio::null());
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(k);
        }
    }
    cmd
}

pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    let out = git_at(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&out.stdout).ok()?.strip_suffix('\n')?;
    let path = Path::new(text);
    if !path.is_absolute() {
        return None;
    }
    fs::canonicalize(path).ok()
}

pub fn load(home: &Path) -> Vec<Project> {
    let mut seen = HashSet::new();
    fs::read_dir(home.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            !entry.file_name().to_string_lossy().starts_with('.')
                && entry.file_type().is_ok_and(|t| t.is_dir())
        })
        .filter_map(|entry| {
            let marker = entry.path().join("git-dir");
            if !fs::symlink_metadata(&marker).ok()?.is_file() {
                return None;
            }
            let s = fs::read_to_string(marker).ok()?;
            let p = Path::new(&s);
            if !p.is_absolute() {
                return None;
            }
            let git_dir = fs::canonicalize(p).ok().filter(|full| full == p)?;
            Some(Project {
                git_dir,
                store: entry.path(),
            })
        })
        .filter(|p| seen.insert(p.git_dir.clone()))
        .collect()
}

pub fn register(home: &Path, dir: &Path) -> Result<PathBuf> {
    let git_dir = common_dir(dir).context("not inside a git repository")?;
    if load(home).iter().any(|p| p.git_dir == git_dir) {
        return Ok(git_dir);
    }
    let value = git_dir.to_str().context("repository path is not UTF-8")?;
    // A bounded filename is only an index. The complete stored canonical path
    // decides identity, including in the event of a hash collision.
    let hash = value.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    let base = home.join("projects");
    fs::create_dir_all(&base)?;
    // Stage a complete directory outside the visible index. A crashed init
    // cannot publish an empty slot or overwrite another repository's marker.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let temp = base.join(format!(".register-{}-{stamp}", std::process::id()));
    fs::create_dir(&temp)?;
    let publish = || -> Result<()> {
        fs::write(temp.join("git-dir"), value)?;
        for n in 0u32.. {
            let dest = base.join(format!("repo-{hash:016x}-{n}"));
            match fs::rename(&temp, &dest) {
                Ok(()) => return Ok(()),
                Err(e) => match fs::read_to_string(dest.join("git-dir")) {
                    Ok(old) if old == value => return Ok(()),
                    Ok(_) => continue,
                    Err(_) => return Err(e.into()),
                },
            }
        }
        anyhow::bail!("registry exhausted")
    };
    let result = publish();
    if temp.exists() {
        let _ = fs::remove_file(temp.join("git-dir"));
        let _ = fs::remove_dir(temp);
    }
    result?;
    Ok(git_dir)
}

#[derive(Deserialize)]
struct Location<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    cwd: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, rename = "isSidechain")]
    side: bool,
    #[serde(default, rename = "isMeta")]
    meta: bool,
}

// Read only record headers to establish ownership. A mixed or unprovable
// session must never become input to extraction or the model. Success consumes the
// complete snapshot to EOF; persistent callers use that byte position as the checkpoint.
pub fn session(
    reader: impl BufRead,
    projects: &[Project],
) -> Option<(&Project, crate::extract::Session)> {
    let mut checked = HashSet::new();
    let mut found: Option<&Project> = None;
    let mut input = String::new();
    for line in reader.lines() {
        let line = line.ok()?;
        if line.trim().is_empty() {
            continue;
        }
        let rec: Location<'_> = serde_json::from_str(&line).ok()?;
        if rec.side || rec.meta {
            continue;
        }
        // Non-message records are not evidence of where a session's user worked.
        if !matches!(rec.kind.as_deref(), Some("assistant" | "user")) {
            continue;
        }
        if let Some(cwd) = rec.cwd
            && checked.insert(cwd.clone().into_owned())
        {
            let dir = Path::new(cwd.as_ref());
            if !dir.is_absolute() {
                return None;
            }
            let common = common_dir(dir)?;
            let p = projects.iter().find(|p| p.git_dir == common)?;
            if found.is_some_and(|old| old.git_dir != p.git_dir) {
                return None;
            }
            found = Some(p);
        }
        found?;
        input.push_str(&line);
        input.push('\n');
    }
    Some((found?, crate::extract::extract(&input)?))
}

pub fn worktree_root(cwd: &Path, project: &Project) -> Option<PathBuf> {
    if common_dir(cwd)? != project.git_dir {
        return None;
    }
    let out = git_at(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    fs::canonicalize(std::str::from_utf8(&out.stdout).ok()?.strip_suffix('\n')?).ok()
}
