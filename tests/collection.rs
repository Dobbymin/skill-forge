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

#[cfg(unix)]
mod persistence {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    const ID: &str = "00000000-0000-4000-8000-000000000001";
    fn setup() -> (Fixture, PathBuf, PathBuf) {
        let f = Fixture::new();
        let repo = f.repo("persistence");
        f.cli(&repo, &["init"]);
        f.log(
            &format!("{ID}.jsonl"),
            &[(repo.clone(), "fixture input, never persisted")],
            30000,
        );
        let bin = f.root.join("bin");
        fs::create_dir(&bin).unwrap();
        let mock = bin.join("claude");
        fs::write(&mock,r#"#!/bin/sh
set -eu
cat >/dev/null
printf x >> "$HOME/calls"
if test -e "$HOME/fail"; then exit 7; fi
if test -f "$HOME/decision"; then cat "$HOME/decision"; exit; fi
if test -e "$HOME/break-save"; then for dir in "$HOME"/forge/projects/repo-*; do mkdir "$dir/state.json"; done; fi
if test -e "$HOME/hold"; then touch "$HOME/entered"; while test -e "$HOME/hold"; do sleep 0.05; done; fi
printf '%s\n' '{"is_error":false,"subtype":"success","structured_output":{"action":"skip","reason":"fixture reason, never persisted"}}'
"#).unwrap();
        fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).unwrap();
        let registry = fs::read_dir(f.root.join("forge/projects"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        (f, repo, registry)
    }
    fn command(f: &Fixture, repo: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_skill-forge"));
        cmd.current_dir(repo)
            .arg("run")
            .args(args)
            .env("HOME", &f.root)
            .env("SKILL_FORGE_HOME", f.root.join("forge"))
            .env("CLAUDE_CONFIG_DIR", f.root.join("claude"))
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(f.root.join("bin"))
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            );
        cmd
    }
    const BLOOD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/blood/skillforge");

    fn blood(f: &Fixture) -> Command {
        let mut cmd = Command::new(BLOOD);
        cmd.env_clear()
            .env("HOME", &f.root)
            .env("PATH", "/usr/bin:/bin");
        cmd
    }

    #[test]
    #[ignore = "M0: built Blood binary"]
    fn blood_m0_custom_home() {
        let (f, repo, _) = setup();
        let sample = format!("합성 {0}/example {0}/한글", f.root.display());
        let plain = f.root.join("sample");
        fs::write(&plain, &sample).unwrap();
        f.log(&format!("{ID}.jsonl"), &[(repo.clone(), &sample)], 30000);
        let preview = f.show();
        let rust = preview
            .lines()
            .find_map(|s| s.strip_prefix("USER: "))
            .unwrap();
        assert_eq!(rust, "합성 ~/example ~/한글");

        let mask = blood(&f)
            .arg("--mask")
            .stdin(fs::File::open(plain).unwrap())
            .output()
            .unwrap();
        assert!(mask.status.success());
        assert_eq!(mask.stdout, rust.as_bytes());
        let log = f.root.join(format!("claude/projects/bucket/{ID}.jsonl"));
        let session = blood(&f)
            .arg("--session")
            .arg(repo)
            .stdin(fs::File::open(log).unwrap())
            .output()
            .unwrap();
        assert!(session.status.success());
        assert_eq!(session.stdout, format!("USER: {rust}").as_bytes());
    }

    #[test]
    #[ignore = "M0: synthetic replay, Rust dispatch versus Blood selection only"]
    fn blood_m0_replay() {
        use std::hash::{DefaultHasher, Hasher};
        use std::os::unix::fs::symlink;
        use std::time::Instant;

        for case in ["create", "reject", "lost", "break-save"] {
            let (f, repo, dir) = setup();
            let state = dir.join("state.json");
            let log = f.root.join(format!("claude/projects/bucket/{ID}.jsonl"));
            let offset = fs::metadata(log).unwrap().len();
            let external = f.root.join("link-target");
            fs::create_dir(&external).unwrap();
            fs::write(external.join("SKILL.md"), b"manual fixture\n").unwrap();
            let skills = repo.join(".claude/skills");
            fs::create_dir_all(&skills).unwrap();
            let link = skills.join("guarded");
            symlink(&external, &link).unwrap();

            let retry = matches!(case, "lost" | "break-save");
            if retry {
                // The fixture reads stdin and counts the call before exit 7 or the save fault.
                fs::write(f.root.join(if case == "lost" { "fail" } else { case }), "").unwrap();
            } else {
                let d = if case == "create" {
                    json!({"action":"create","name":"m0-example","description":"fixture","content":"synthetic body"})
                } else {
                    json!({"action":"reinforce","draft":"guarded"})
                };
                fs::write(
                    f.root.join("decision"),
                    json!({"is_error":false,"subtype":"success","structured_output":d}).to_string(),
                )
                .unwrap();
            }

            let snapshot = || {
                let bytes = match fs::read(&state) {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
                    Err(e) => panic!("unexpected checkpoint: {e}"),
                };
                let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                let e = &value["sessions"][ID];
                assert_eq!(
                    e["decision"]["action"],
                    if case == "create" { "create" } else { "skip" }
                );
                assert_eq!(e["offset"].as_u64(), Some(offset));
                let mut h = DefaultHasher::new();
                h.write(&bytes);
                Some((e["offset"].as_u64().unwrap(), h.finish(), bytes))
            };
            let mut calls = 0;
            for attempt in 1..=3 {
                let before = snapshot();
                let saved = before
                    .as_ref()
                    .map_or_else(|| "-".to_owned(), |(n, _, _)| n.to_string());
                let selected = blood(&f)
                    .args(["30000000000000", &saved, &offset.to_string(), ID])
                    .output()
                    .unwrap();
                assert!(selected.status.success());
                let send = attempt == 1 || (attempt == 2 && retry);
                assert_eq!(
                    selected.stdout.as_slice(),
                    if send { b"1\n" } else { b"0\n" }
                );

                let start = Instant::now();
                let run = command(&f, &repo, &[]).output().unwrap();
                let elapsed = start.elapsed();
                assert!(
                    elapsed < Duration::from_secs(60),
                    "{case} #{attempt}: {elapsed:?}"
                );
                assert_eq!(
                    run.status.success(),
                    attempt != 1 || case == "create",
                    "{case} #{attempt}"
                );
                calls += usize::from(send);
                assert_eq!(
                    fs::read(f.root.join("calls")).unwrap(),
                    vec![b'x'; calls],
                    "{case} #{attempt}"
                );
                assert_eq!(fs::read_link(&link).unwrap(), external);
                assert_eq!(
                    fs::read(external.join("SKILL.md")).unwrap().as_slice(),
                    b"manual fixture\n"
                );
                assert_eq!(fs::read_dir(&external).unwrap().count(), 1);

                if attempt == 1 && case == "break-save" {
                    assert!(
                        String::from_utf8_lossy(&run.stdout).contains("cannot save project state")
                    );
                    assert!(fs::symlink_metadata(&state).unwrap().is_dir());
                    fs::remove_dir(&state).unwrap(); // remove only the fixture's empty obstruction
                    fs::remove_file(f.root.join("break-save")).unwrap();
                }
                if attempt == 1 && case == "lost" {
                    fs::remove_file(f.root.join("fail")).unwrap();
                }
                if attempt == 1 && case == "reject" {
                    assert!(String::from_utf8_lossy(&run.stdout).contains("rejected answer"));
                }
                let after = snapshot();
                assert_eq!(after.is_none(), attempt == 1 && retry);
                if !send {
                    assert_eq!(before, after, "checkpoint hash or bytes changed on replay");
                }
                eprintln!(
                    "{case} #{attempt}: calls={calls} elapsed={elapsed:?} state_hash={:?}",
                    after.as_ref().map(|(_, hash, _)| hash)
                );
                let draft = dir.join("_drafts/m0-example/SKILL.md");
                if case == "create" {
                    assert!(
                        fs::read_to_string(draft)
                            .unwrap()
                            .contains("synthetic body")
                    );
                } else {
                    assert!(!draft.exists());
                }
            }
        }
    }

    #[test]
    fn checkpoints_only_after_durable_success_and_replaces_grown_session() {
        let (f, repo, dir) = setup();
        let state = dir.join("state.json");
        for flag in ["--show-input", "--dry-run"] {
            assert!(
                command(&f, &repo, &[flag])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            assert!(!state.exists());
        }
        let marker = f.root.join("fail");
        fs::write(&marker, "").unwrap();
        assert!(!command(&f, &repo, &[]).output().unwrap().status.success());
        assert!(!state.exists());
        fs::remove_file(marker).unwrap();
        let marker = f.root.join("break-save");
        fs::write(&marker, "").unwrap();
        assert!(!command(&f, &repo, &[]).output().unwrap().status.success());
        assert!(state.is_dir());
        fs::remove_file(marker).unwrap();
        fs::remove_dir(&state).unwrap();
        fs::write(dir.join(".state-interrupted"), "incomplete").unwrap();
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        let original = fs::read_to_string(&state).unwrap();
        assert!(!original.contains("never persisted"));
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xxxx");
        for flag in ["--show-input", "--dry-run"] {
            assert!(
                command(&f, &repo, &[flag])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            assert_eq!(fs::read_to_string(&state).unwrap(), original);
        }
        f.log(
            "legacy-log.jsonl",
            &[(repo.clone(), "not a persistent session")],
            30000,
        );
        f.log(
            &format!("{ID}.jsonl"),
            &[
                (repo.clone(), "fixture input, never persisted"),
                (repo.clone(), "next turn"),
            ],
            30000,
        );
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        let data: serde_json::Value = serde_json::from_slice(&fs::read(state).unwrap()).unwrap();
        assert_eq!(data["sessions"].as_object().unwrap().len(), 1);
        let log = f
            .root
            .join("claude/projects/bucket")
            .join(format!("{ID}.jsonl"));
        assert_eq!(
            data["sessions"][ID]["offset"],
            fs::metadata(log).unwrap().len()
        );
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xxxxxx");
    }
    #[test]
    fn rejected_answers_are_checkpointed_and_never_resent() {
        let (f, repo, dir) = setup();
        let reply = |v: serde_json::Value| {
            fs::write(
                f.root.join("decision"),
                json!({"is_error":false,"subtype":"success","structured_output":v}).to_string(),
            )
            .unwrap()
        };
        let calls = || fs::read_to_string(f.root.join("calls")).unwrap().len();
        let run = || command(&f, &repo, &[]).output().unwrap();
        reply(json!({"action":"create","name":"taken","description":"first","content":"first"}));
        assert!(run().status.success());
        let draft = dir.join("_drafts/taken/SKILL.md");
        let original = fs::read_to_string(&draft).unwrap();
        for (i, bad) in [
            json!({"action":"create","name":"taken","description":"REJECTED","content":"REJECTED"}),
            json!({"action":"create","name":"leaky","description":"REJECTED","content":"x@example.invalid"}),
            json!({"action":"reinforce","draft":"missing"}),
            json!({"action":"patch","target_skill":"taken","diff_summary":"REJECTED","updated_content":"REJECTED"}),
            json!({"action":"REJECTED"}),
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("00000000-0000-4000-8000-{:012}", i + 2);
            f.log(
                &format!("{id}.jsonl"),
                &[(repo.clone(), "another synthetic correction")],
                30000,
            );
            reply(bad);
            let saved = fs::read(dir.join("state.json")).unwrap();
            let preview = command(&f, &repo, &["--dry-run"]).output().unwrap();
            assert!(!preview.status.success());
            assert_eq!(fs::read(dir.join("state.json")).unwrap(), saved);
            let before = calls();
            let rejected = run();
            assert!(!rejected.status.success(), "rejection {i} must be reported");
            assert!(!String::from_utf8_lossy(&rejected.stdout).contains("x@example.invalid"));
            assert!(run().status.success(), "rejection {i} must not repeat");
            assert_eq!(calls(), before + 1, "rejection {i} was sent again");
            let state = fs::read_to_string(dir.join("state.json")).unwrap();
            assert!(state.contains(&id) && !state.contains("REJECTED"));
        }
        assert_eq!(fs::read_to_string(&draft).unwrap(), original);

        // Sharing one skills folder through a link is not a collision by itself.
        let id = "00000000-0000-4000-8000-000000000097";
        f.log(
            &format!("{id}.jsonl"),
            &[(repo.clone(), "another synthetic correction")],
            30000,
        );
        fs::create_dir_all(repo.join(".agents/skills")).unwrap();
        fs::create_dir(repo.join(".claude")).unwrap();
        std::os::unix::fs::symlink("../.agents/skills", repo.join(".claude/skills")).unwrap();
        reply(json!({"action":"reinforce","draft":"taken"}));
        assert!(run().status.success(), "linked folder lost evidence");
        let original = fs::read_to_string(&draft).unwrap();
        assert!(original.contains(id));

        // A skill the user added under the draft's name is a settled conflict, not a retry.
        let id = "00000000-0000-4000-8000-000000000098";
        f.log(
            &format!("{id}.jsonl"),
            &[(repo.clone(), "another synthetic correction")],
            30000,
        );
        fs::create_dir(repo.join(".agents/skills/taken")).unwrap();
        reply(json!({"action":"reinforce","draft":"taken"}));
        let before = calls();
        assert!(!run().status.success());
        assert!(run().status.success(), "colliding draft was sent again");
        assert_eq!(calls(), before + 1);
        assert_eq!(fs::read_to_string(&draft).unwrap(), original);
        reply(json!({"action":"REJECTED"}));

        // A grown session that already counts as evidence must still report a refusal.
        f.log(
            &format!("{ID}.jsonl"),
            &[
                (repo.clone(), "fixture input, never persisted"),
                (repo.clone(), "next turn"),
            ],
            30000,
        );
        let before = calls();
        assert!(!run().status.success(), "counted session hid a refusal");
        assert!(run().status.success());
        assert_eq!(calls(), before + 1);

        // An envelope without an answer is a CLI fault, so that session stays unrecorded.
        let id = "00000000-0000-4000-8000-000000000099";
        f.log(
            &format!("{id}.jsonl"),
            &[(repo.clone(), "another synthetic correction")],
            30000,
        );
        fs::write(
            f.root.join("decision"),
            r#"{"is_error":false,"subtype":"success"}"#,
        )
        .unwrap();
        let before = calls();
        assert!(!run().status.success() && !run().status.success());
        assert_eq!(calls(), before + 2);
        let state = fs::read_to_string(dir.join("state.json")).unwrap();
        assert!(!state.contains(id));
    }
    #[test]
    fn overlapping_saves_call_model_once() {
        let (f, repo, dir) = setup();
        let marker = f.root.join("hold");
        fs::write(&marker, "").unwrap();
        let mut a = command(&f, &repo, &[]).spawn().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !f.root.join("entered").exists() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let start = f.root.join("entered").exists();
        let contested = matches!(
            fs::File::open(&dir).unwrap().try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        );
        let mut b = command(&f, &repo, &[]).spawn().unwrap();
        fs::remove_file(marker).unwrap();
        assert!(a.wait().unwrap().success());
        assert!(b.wait().unwrap().success());
        assert!(
            start && contested,
            "the first real CLI must hold the project lock before the second starts"
        );
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
        assert!(dir.join("state.json").is_file());
    }
    #[test]
    fn refuses_state_in_worktree_before_model_call() {
        let (f, repo, _) = setup();
        let bad = repo.join("bad-home");
        let mut init = Command::new(env!("CARGO_BIN_EXE_skill-forge"));
        assert!(
            init.current_dir(&repo)
                .arg("init")
                .env("HOME", &f.root)
                .env("SKILL_FORGE_HOME", &bad)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(
            !command(&f, &repo, &[])
                .env("SKILL_FORGE_HOME", &bad)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!f.root.join("calls").exists());
        assert!(
            fs::read_dir(bad.join("projects")).unwrap().all(|d| !d
                .unwrap()
                .path()
                .join("state.json")
                .exists())
        );
    }

    #[test]
    fn drafts_use_distinct_sessions_and_never_activate_skills() {
        let (f, repo, dir) = setup();
        let reply = f.root.join("decision");
        let set = |d: serde_json::Value| {
            fs::write(
                &reply,
                json!({"is_error":false,"subtype":"success","structured_output":d}).to_string(),
            )
            .unwrap()
        };
        set(
            json!({"action":"create","name":"offline-fixture","description":"offline check","content":"FIXTURE_BODY_MUST_NOT_BE_PROMPT_METADATA"}),
        );
        let first = command(&f, &repo, &[]).output().unwrap();
        assert!(first.status.success());
        let p = dir.join("_drafts/offline-fixture/SKILL.md");
        let old = fs::read_to_string(&p).unwrap();
        assert!(old.contains(ID));
        assert!(!old.contains("fixture input"));
        let preview = f.show();
        assert!(
            preview.contains("offline-fixture: offline check")
                && !preview.contains("FIXTURE_BODY")
                && !preview.contains(ID)
        );
        let id2 = "00000000-0000-4000-8000-000000000002";
        f.log(
            &format!("{id2}.jsonl"),
            &[(repo.clone(), "a different synthetic correction")],
            30000,
        );
        set(json!({"action":"reinforce","draft":"offline-fixture"}));
        let o = command(&f, &repo, &[]).output().unwrap();
        assert!(o.status.success());
        assert!(
            String::from_utf8(o.stdout)
                .unwrap()
                .contains("READY_FOR_REVIEW: 2")
        );
        let new = fs::read_to_string(&p).unwrap();
        assert!(new.contains(id2) && new.matches(ID).count() == 1);
        for active in [
            repo.join(".claude/skills"),
            repo.join(".agents/skills"),
            dir.join("skills"),
        ] {
            assert!(!active.exists());
        }
        let id3 = "00000000-0000-4000-8000-000000000003";
        f.log(
            &format!("{id3}.jsonl"),
            &[(repo.clone(), "an unsafe target test")],
            30000,
        );
        set(
            json!({"action":"patch","target_skill":"offline-fixture","diff_summary":"wrong target","updated_content":"changed"}),
        );
        assert!(!command(&f, &repo, &[]).output().unwrap().status.success());
        assert_eq!(fs::read_to_string(&p).unwrap(), new);
    }
    #[test]
    fn only_approved_version_is_installed_in_its_own_worktree() {
        use std::{io::Write, process::Stdio};
        let (f, repo, dir) = setup();
        let other = f.repo("unregistered");
        let n = "offline-fixture";
        let reply = |v| {
            fs::write(
                f.root.join("decision"),
                json!({"is_error":false,"subtype":"success","structured_output":v}).to_string(),
            )
            .unwrap()
        };
        let promote = |root: &Path, answer: &[u8]| {
            let mut child = Command::new(env!("CARGO_BIN_EXE_skill-forge"))
                .current_dir(root)
                .args(["promote", n])
                .env("HOME", &f.root)
                .env("SKILL_FORGE_HOME", f.root.join("forge"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let _ = child.stdin.take().unwrap().write_all(answer);
            child.wait_with_output().unwrap()
        };
        reply(
            json!({"action":"create","name":n,"description":"inspect synthetic work","content":"Check the synthetic input before changing the setup."}),
        );
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        assert!(
            !promote(&repo, b"approve offline-fixture\n")
                .status
                .success()
        );
        let id2 = "00000000-0000-4000-8000-000000000002";
        f.log(
            &format!("{id2}.jsonl"),
            &[(repo.clone(), "different synthetic correction")],
            30000,
        );
        reply(json!({"action":"reinforce","draft":n}));
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        assert!(
            !promote(&other, b"approve offline-fixture\n")
                .status
                .success()
        );
        let no = promote(&repo, b"no\n");
        assert!(!no.status.success());
        let out = String::from_utf8(no.stdout).unwrap();
        assert!(out.contains(id2) && out.contains("Check the synthetic input"));
        assert!(!dir.join("skills").exists() && !repo.join(".claude").exists());
        assert!(
            promote(&repo, b"approve offline-fixture\n")
                .status
                .success()
        );
        for scope in [".claude", ".agents"] {
            let rel = Path::new(scope).join("skills").join(n);
            assert_eq!(
                fs::read_link(repo.join(&rel)).unwrap(),
                dir.join("skills").join(n)
            );
            assert!(!other.join(rel).exists());
        }

        // An unreadable managed file is retried; one the user edited settles the patch.
        let managed = dir.join("skills").join(n).join("SKILL.md");
        let calls = || fs::read_to_string(f.root.join("calls")).unwrap().len();
        let run = || command(&f, &repo, &[]).output().unwrap().status.success();
        let id3 = "00000000-0000-4000-8000-000000000003";
        f.log(
            &format!("{id3}.jsonl"),
            &[(repo.clone(), "third synthetic correction")],
            30000,
        );
        reply(
            json!({"action":"patch","target_skill":n,"diff_summary":"update","updated_content":"REJECTED"}),
        );
        let state = || fs::read_to_string(dir.join("state.json")).unwrap();
        let before = calls();
        fs::set_permissions(&managed, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(!run());
        assert!(!state().contains(id3));
        fs::set_permissions(&managed, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&managed, b"edited in a legacy encoding \xff").unwrap();
        assert!(!run());
        assert!(run(), "patch for an edited skill was sent again");
        assert_eq!(calls(), before + 2);
        assert!(state().contains(id3) && !state().contains("REJECTED"));
        assert!(fs::read(managed).unwrap().ends_with(b"\xff"));
    }
    #[test]
    fn v1_synthetic_lifecycle() {
        use std::{io::Write, process::Stdio};
        let (f, repo, dir) = setup();
        let n = "fixture-review";
        // The fake model itself rejects out-of-scope text, not just the preview assertion.
        let mock = f.root.join("bin/claude");
        fs::write(
            mock,
            r#"#!/bin/sh
set -eu
input=$(/bin/cat)
case "$input" in *UNREGISTERED_CANARY*) exit 71;; esac
printf x >> "$HOME/calls"
/bin/cat "$HOME/decision"
"#,
        )
        .unwrap();
        let make = |args: &[&str], input: &str| {
            let mut child = Command::new(env!("CARGO_BIN_EXE_skill-forge"))
                .current_dir(&repo)
                .args(args)
                .env("HOME", &f.root)
                .env("CLAUDE_CONFIG_DIR", f.root.join("claude"))
                .env(
                    "PATH",
                    std::env::join_paths([
                        f.root.join("bin"),
                        PathBuf::from("/usr/bin"),
                        PathBuf::from("/bin"),
                    ])
                    .unwrap(),
                )
                .env("SKILL_FORGE_HOME", f.root.join("forge"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
            child.wait_with_output().unwrap()
        };
        let reply = |v| {
            fs::write(
                f.root.join("decision"),
                json!({"is_error":false,"subtype":"success","structured_output":v}).to_string(),
            )
            .unwrap()
        };
        reply(
            json!({"action":"create","name":n,"description":"review fixture","content":"Apply the synthetic review."}),
        );
        let outsider = f.repo("never-registered");
        f.log(
            "00000000-0000-4000-8000-000000000003.jsonl",
            &[(outsider.clone(), "UNREGISTERED_CANARY")],
            30000,
        );
        let preview = command(&f, &repo, &["--show-input"]).output().unwrap();
        assert!(preview.status.success());
        let preview = String::from_utf8(preview.stdout).unwrap();
        assert!(preview.contains("fixture input") && !preview.contains("UNREGISTERED_CANARY"));
        assert!(!f.root.join("calls").exists());
        let dry = command(&f, &repo, &["--dry-run"]).output().unwrap();
        assert!(
            dry.status.success()
                && String::from_utf8(dry.stdout)
                    .unwrap()
                    .contains("CREATE: fixture-review")
        );
        assert!(!dir.join("state.json").exists() && !dir.join("_drafts").exists());
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        let listed = |args: &[&str]| {
            let o = make(args, "");
            assert!(o.status.success());
            String::from_utf8(o.stdout).unwrap()
        };
        assert!(listed(&["list"]).contains("초안 (신규) fixture-review / 근거 1개"));
        let alt = f.repo("another");
        f.cli(&alt, &["init"]);
        assert_eq!(listed(&["list", "--all"]).matches("프로젝트:").count(), 2);
        let id2 = "00000000-0000-4000-8000-000000000002";
        f.log(
            &format!("{id2}.jsonl"),
            &[(repo.clone(), "a second synthetic correction")],
            30000,
        );
        reply(json!({"action":"reinforce","draft":n}));
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        assert!(listed(&["list"]).contains("승격 가능 (신규) fixture-review / 근거 2개"));
        assert!(!make(&["promote", n], "no\n").status.success());
        for r in [&repo, &alt, &outsider] {
            for scope in [".agents", ".claude"] {
                assert_eq!(
                    fs::symlink_metadata(r.join(scope).join("skills").join(n))
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::NotFound
                );
            }
        }
        assert!(
            make(&["promote", n], "approve fixture-review\n")
                .status
                .success()
        );
        assert!(listed(&["list"]).contains("활성 fixture-review / 근거 2개"));
        for scope in [".claude", ".agents"] {
            assert_eq!(
                fs::read_link(repo.join(scope).join("skills").join(n)).unwrap(),
                dir.join("skills").join(n)
            );
            for not_selected in [&outsider, &alt] {
                assert_eq!(
                    fs::symlink_metadata(not_selected.join(scope).join("skills").join(n))
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::NotFound
                );
            }
        }
        let refused = make(&["remove", n], "no\n");
        assert!(!refused.status.success());
        assert!(
            String::from_utf8(refused.stdout)
                .unwrap()
                .contains(".agents/skills/fixture-review")
        );
        assert!(dir.join("skills").join(n).join("SKILL.md").is_file());
        assert!(
            make(&["remove", n], "remove fixture-review\n")
                .status
                .success()
        );
        assert!(listed(&["list"]).contains("항목 없음"));
        assert!(!make(&["remove", n], "").status.success());
        for scope in [".claude", ".agents"] {
            assert!(!alt.join(scope).exists());
        }
        assert!(command(&f, &repo, &[]).output().unwrap().status.success());
        // One preview with a model, two persistent decisions, no repeat on the final batch.
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xxx");
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        let offsets = state["sessions"].as_object().unwrap();
        assert!(offsets.len() == 2 && offsets.contains_key(ID) && offsets.contains_key(id2));
        for scope in [".agents", ".claude"] {
            assert!(
                fs::symlink_metadata(repo.join(scope).join("skills").join(n))
                    .unwrap_err()
                    .kind()
                    == std::io::ErrorKind::NotFound
            );
        }
    }
    #[test]
    fn scoped_batch_cancels_without_checkpoint_and_skips_other_registered_repos() {
        use std::time::{Duration, Instant};
        let (f, repo, store) = setup();
        let other = f.repo("other");
        f.cli(&other, &["init"]);
        let id2 = "00000000-0000-4000-8000-000000000002";
        f.log(
            &format!("{id2}.jsonl"),
            &[(other.clone(), "Different synthetic correction.")],
            30000,
        );
        let run = |p: &Path| command(&f, &repo, &["--project", p.to_str().unwrap()]);
        fs::write(f.root.join("hold"), "").unwrap();
        let mut child = run(&repo).spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !f.root.join("entered").exists() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            Command::new("/bin/kill")
                .args(["-TERM", &child.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(s) = child.try_wait().unwrap() {
                assert!(!s.success());
                break;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!store.join("state.json").exists());
        fs::remove_file(f.root.join("hold")).unwrap();
        assert!(run(&repo).output().unwrap().status.success());
        assert!(run(&repo).output().unwrap().status.success());
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xx");
        let index = fs::read_to_string(store.join("state.json")).unwrap();
        assert!(index.contains(ID) && !index.contains(id2));
        let missing = f.repo("not-registered");
        assert!(!run(&missing).output().unwrap().status.success());
        assert!(run(&other).output().unwrap().status.success());
        assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xxx");
    }
}
