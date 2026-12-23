use serde_json::json;
use std::fs::{self, FileTimes};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture {
    root: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "forge-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        fs::create_dir_all(root.join("claude/projects/bucket")).unwrap();
        Self { root }
    }
    fn repo(&self, name: &str) -> PathBuf {
        let p = self.root.join(name);
        fs::create_dir_all(&p).unwrap();
        self.git(&p, &["init", "-q"]);
        self.git(
            &p,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "fixture",
            ],
        );
        p
    }
    fn git(&self, p: &Path, args: &[&str]) {
        let mut git = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                git.env_remove(key);
            }
        }
        let result = git
            .args(args)
            .current_dir(p)
            .env("HOME", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(result.status.success(), "fixture Git operation failed");
    }
    fn cli(&self, p: &Path, args: &[&str]) -> Output {
        let result = Command::new(env!("CARGO_BIN_EXE_skill-forge"))
            .current_dir(p)
            .args(args)
            .env("HOME", &self.root)
            .env("SKILL_FORGE_HOME", self.root.join("forge"))
            .env("CLAUDE_CONFIG_DIR", self.root.join("claude"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "command failed: {:?}",
            result.status
        );
        result
    }
    fn log(&self, file: &str, turns: &[(PathBuf, &str)], age: u64) {
        let p = self.root.join("claude/projects/bucket").join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let data = turns
            .iter()
            .map(|(cwd, text)| {
                json!({"type":"user","turnOrigin":"human","cwd":cwd,"message":{"content":text}})
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&p, data).unwrap();
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(age)))
            .unwrap();
    }
    fn show(&self) -> String {
        String::from_utf8(self.cli(&self.root, &["run", "--show-input"]).stdout).unwrap()
    }
}
#[test]
fn registered_identity_worktrees_collisions_and_missing_paths() {
    let f = Fixture::new();
    let a = f.repo("same-name");
    let b = f.repo("same_name");
    let outsider = f.repo("same-name2");
    let wt = f.root.join("linked");
    f.git(
        &a,
        &["worktree", "add", "--detach", wt.to_str().unwrap(), "HEAD"],
    );
    f.cli(&a, &["init"]);
    f.cli(&wt, &["init"]);
    assert_eq!(
        fs::read_dir(f.root.join("forge/projects")).unwrap().count(),
        1
    );
    f.log("in.jsonl", &[(wt.clone(), "OK_WORKTREE")], 25000);
    f.log("collision.jsonl", &[(b.clone(), "COLLISION")], 25000);
    f.log(
        "outside.jsonl",
        &[(outsider.clone(), "WRONG_OUTSIDE")],
        25000,
    );
    f.log(
        "mixed.jsonl",
        &[(a.clone(), "WRONG_MIXED_A"), (outsider, "WRONG_MIXED_B")],
        25000,
    );
    f.log(
        "gone.jsonl",
        &[(a.join("missing-child"), "WRONG_MISSING")],
        25000,
    );
    let out = f.show();
    assert!(out.contains("OK_WORKTREE"));
    assert!(!out.contains("WRONG"));
    assert!(!out.contains("COLLISION"));
    f.cli(&b, &["init"]);
    assert_eq!(
        fs::read_dir(f.root.join("forge/projects")).unwrap().count(),
        2
    );
    assert!(f.show().contains("COLLISION"));
    f.git(&a, &["worktree", "remove", wt.to_str().unwrap()]);
    assert!(!f.show().contains("OK_WORKTREE"));
}
#[test]
fn filters_before_the_limit_and_keeps_newest_top_level_sessions() {
    let f = Fixture::new();
    let repo = f.repo("one");
    let unrelated = f.repo("two");
    f.cli(&repo, &["init"]);
    for i in 0..12 {
        f.log(
            &format!("{i}.jsonl"),
            &[(repo.clone(), &format!("FIXTURE-{i:02}"))],
            30000 + i * 10,
        );
    }
    f.log("young.jsonl", &[(repo.clone(), "WRONG_YOUNG")], 5 * 3600);
    f.log(
        "old.jsonl",
        &[(repo.clone(), "WRONG_OLD")],
        7 * 24 * 3600 + 7,
    );
    f.log(
        "nested/agent/side.jsonl",
        &[(repo.clone(), "WRONG_NESTED")],
        22000,
    );
    f.log("outside.jsonl", &[(unrelated, "WRONG_OUTSIDE")], 22000);
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        f.log("other/deeper.jsonl", &[(repo, "WRONG_LINK")], 22000);
        let d = f.root.join("claude/projects/bucket");
        symlink(d.join("other/deeper.jsonl"), d.join("link.jsonl")).unwrap();
        symlink(d.join("other"), f.root.join("claude/projects/dirlink")).unwrap();
    }
    let out = f.show();
    for i in 0..10 {
        assert!(out.contains(&format!("FIXTURE-{i:02}")));
    }
    let positions: Vec<_> = (0..10)
        .map(|i| out.find(&format!("FIXTURE-{i:02}")).unwrap())
        .collect();
    assert!(positions.windows(2).all(|p| p[0] < p[1]));
    assert!(!out.contains("FIXTURE-10") && !out.contains("FIXTURE-11") && !out.contains("WRONG"));
    assert!(out.contains("10 session(s), 0 error(s)"));
}

#[test]
fn occupied_hash_slot_is_never_overwritten() {
    let f = Fixture::new();
    let first = f.repo("first");
    let other = f.repo("other");
    f.cli(&first, &["init"]);
    let entries = f.root.join("forge/projects");
    let slot = fs::read_dir(&entries)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let marker = slot.join("git-dir");
    // Simulate an actual index collision without relying on finding equal hash inputs.
    let old = other.join(".git");
    fs::write(&marker, old.to_str().unwrap()).unwrap();
    f.cli(&first, &["init"]);
    f.cli(&first, &["init"]);
    assert_eq!(fs::read_to_string(&marker).unwrap(), old.to_str().unwrap());
    assert_eq!(fs::read_dir(entries).unwrap().count(), 2);
}

#[test]
#[cfg(unix)]
fn preview_never_runs_a_model_and_cli_failures_do_not_echo_payloads() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let repo = f.repo("privacy");
    f.cli(&repo, &["init"]);
    f.log(
        "filename-secret@example.invalid.jsonl",
        &[(
            repo.clone(),
            "메일: sample@example.invalid, password='fake secret words'",
        )],
        30000,
    );
    let skill = repo.join(".claude/skills/label@example.invalid");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: demo\ndescription: demo@example.invalid\n---\nPRIVATE_SKILL_BODY",
    )
    .unwrap();
    fs::write(repo.join("CLAUDE.md"), "TOKEN=abc123").unwrap();
    let bin = f.root.join("bin");
    fs::create_dir(&bin).unwrap();
    let mock = bin.join("claude");
    fs::write(&mock,"#!/bin/sh\ncat >/dev/null\nprintf 'fake-stderr@example.invalid' >&2\nprintf x > \"$HOME/cli-ran\"\nexit 7\n").unwrap();
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |flag: &str| {
        Command::new(env!("CARGO_BIN_EXE_skill-forge"))
            .current_dir(&repo)
            .args(["run", flag])
            .env("HOME", &f.root)
            .env("CLAUDE_CONFIG_DIR", f.root.join("claude"))
            .env("SKILL_FORGE_HOME", f.root.join("forge"))
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(bin.clone())
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .output()
            .unwrap()
    };
    let preview = run("--show-input");
    assert!(preview.status.success());
    assert!(!f.root.join("cli-ran").exists());
    let out = String::from_utf8(preview.stdout).unwrap();
    assert!(out.contains("[SECRET]") && out.contains("[EMAIL]"));
    assert!(
        !out.contains("@example.invalid")
            && !out.contains("fake secret")
            && !out.contains("abc123")
            && !out.contains("PRIVATE_SKILL_BODY")
    );
    let failed = run("--dry-run");
    assert!(!failed.status.success());
    assert!(f.root.join("cli-ran").exists());
    assert!(
        !String::from_utf8(failed.stdout)
            .unwrap()
            .contains("@example.invalid")
    );
    assert!(
        !String::from_utf8(failed.stderr)
            .unwrap()
            .contains("@example.invalid")
    );
    fs::remove_file(f.root.join("cli-ran")).unwrap();
    fs::write(
        f.root.join("forge/prompts/distill.md"),
        "Authorization: Basic
 syntheticcredential",
    )
    .unwrap();
    let rejected = run("--dry-run");
    assert!(!rejected.status.success());
    assert!(!f.root.join("cli-ran").exists());
    assert!(
        !String::from_utf8(rejected.stderr)
            .unwrap()
            .contains("syntheticcredential")
    );
}

#[test]
#[cfg(unix)]
fn bounded_claude_uses_only_approved_metadata_and_never_writes_a_skill() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let repo = f.repo("context");
    f.cli(&repo, &["init"]);
    f.log("a.jsonl", &[(repo.clone(), "SYNTHETIC_SESSION")], 30000);
    for (d, desc) in [
        (repo.join(".claude/skills/old-name"), "PROJECT_METADATA"),
        (f.root.join("claude/skills/user"), "OPTIN_METADATA"),
    ] {
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("SKILL.md"),
            format!(
                "---\nname: new-name\ndescription: >-\n  {desc}\n  SECOND_LINE\n---\nPRIVATE_BODY"
            ),
        )
        .unwrap();
    }
    let external = f.root.join("elsewhere");
    fs::create_dir(&external).unwrap();
    fs::write(
        external.join("SKILL.md"),
        "---\ndescription: OUTSIDE_SCOPE\n---",
    )
    .unwrap();
    symlink(&external, repo.join(".claude/skills/link")).unwrap();
    fs::write(f.root.join("claude/CLAUDE.md"), "USER_INSTRUCTIONS").unwrap();
    let preview = f.show();
    assert!(preview.contains("PROJECT_METADATA SECOND_LINE"));
    for v in [
        "OUTSIDE_SCOPE",
        "PRIVATE_BODY",
        "OPTIN_METADATA",
        "USER_INSTRUCTIONS",
    ] {
        assert!(!preview.contains(v));
    }
    let opt = String::from_utf8(
        f.cli(&repo, &["run", "--show-input", "--include-user-context"])
            .stdout,
    )
    .unwrap();
    assert!(opt.contains("OPTIN_METADATA") && opt.contains("USER_INSTRUCTIONS"));
    let plugin = f.root.join("plugin");
    let d = plugin.join("skills/greeting");
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        "---\nname: greeting\ndescription: PLUGIN_METADATA\n---\nPLUGIN_BODY",
    )
    .unwrap();
    fs::write(plugin.join("CLAUDE.md"), "PLUGIN_INSTRUCTIONS").unwrap();
    let o = String::from_utf8(
        f.cli(
            &repo,
            &[
                "run",
                "--show-input",
                "--plugin-root",
                plugin.to_str().unwrap(),
            ],
        )
        .stdout,
    )
    .unwrap();
    assert!(
        o.contains("PLUGIN_METADATA")
            && !o.contains("PLUGIN_INSTRUCTIONS")
            && !o.contains("PLUGIN_BODY")
    );
    let bin = f.root.join("bin");
    fs::create_dir(&bin).unwrap();
    let mock = bin.join("claude");
    fs::write(&mock,r#"#!/bin/sh
set -eu
[ -z "${ANTHROPIC_API_KEY+x}" ]
[ -z "${ANTHROPIC_BASE_URL+x}" ]
[ -z "${CLAUDE_CONFIG_DIR+x}" ]
[ "$1" = "-p" ] && [ "$2" = "--safe-mode" ] && [ "$3" = "--no-session-persistence" ] || exit 7
[ "$4" = "--tools" ] && [ "$5" = "" ] && [ "$6" = "--strict-mcp-config" ] || exit 8
[ "$7" = "--setting-sources" ] && [ "$8" = "" ] && [ "$9" = "--model" ] && [ "${10}" = "sonnet" ] || exit 9
cat >/dev/null
cat "$HOME/reply.json"
"#).unwrap();
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |v: serde_json::Value| {
        fs::write(f.root.join("reply.json"), v.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_skill-forge"))
            .args(["run", "--dry-run"])
            .current_dir(&repo)
            .env("HOME", &f.root)
            .env("SKILL_FORGE_HOME", f.root.join("forge"))
            .env("CLAUDE_CONFIG_DIR", f.root.join("claude"))
            .env("ANTHROPIC_API_KEY", "SYNTHETIC")
            .env("ANTHROPIC_BASE_URL", "https://example.invalid")
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(bin.clone())
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .output()
            .unwrap()
    };
    let reply = |n: &str| json!({"is_error":false,"subtype":"success","structured_output":{"action":"create","name":n,"description":"test","content":"test"}});
    for name in ["old-name", "new-name"] {
        let result = run(reply(name));
        assert!(result.status.success());
        assert!(String::from_utf8(result.stdout).unwrap().contains("SKIP:"));
    }
    let result = run(reply("fresh"));
    assert!(result.status.success());
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .contains("CREATE: fresh")
    );
    assert!(!repo.join(".claude/skills/fresh").exists());
    for v in [
        json!({"is_error":true,"subtype":"success","structured_output":{"action":"skip","reason":"BAD_MARKER"}}),
        json!({"is_error":false,"subtype":"success","structured_output":{"action":"wrong"}}),
    ] {
        let o = run(v);
        assert!(!o.status.success());
        assert!(!String::from_utf8(o.stdout).unwrap().contains("BAD_MARKER"));
    }
}

#[test]
fn one_unreadable_scope_does_not_block_other_registered_projects() {
    let f = Fixture::new();
    let bad = f.repo("bad");
    let good = f.repo("good");
    f.cli(&bad, &["init"]);
    f.cli(&good, &["init"]);
    let dir = bad.join(".claude/skills/broken");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), "---\nname: unclosed\n").unwrap();
    f.log(
        "bad.jsonl",
        &[(bad, "BAD_TRANSCRIPT_MUST_NOT_APPEAR")],
        27000,
    );
    f.log("good.jsonl", &[(good, "GOOD_PROJECT")], 28000);
    let run = Command::new(env!("CARGO_BIN_EXE_skill-forge"))
        .args(["run", "--show-input"])
        .env("HOME", &f.root)
        .env("SKILL_FORGE_HOME", f.root.join("forge"))
        .env("CLAUDE_CONFIG_DIR", f.root.join("claude"))
        .output()
        .unwrap();
    assert!(!run.status.success());
    let out = String::from_utf8(run.stdout).unwrap();
    assert!(out.contains("GOOD_PROJECT") && out.contains("2 session(s), 1 error(s)"));
    assert!(!out.contains("BAD_TRANSCRIPT_MUST_NOT_APPEAR"));
}
