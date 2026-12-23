#![cfg(unix)]
//! `run --auto` with synthetic state and a fake CLI. No model is called.
use serde_json::{Value, json};
use std::fs::{self, FileTimes};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const DAY: u64 = 24 * 3600;

struct Fixture {
    tmp: PathBuf,
    repo: PathBuf,
    store: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.tmp);
    }
}
impl Fixture {
    fn new(label: &str) -> Self {
        let tmp = std::env::temp_dir().join(format!("forge-auto-{}-{label}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        let tmp = fs::canonicalize(tmp).unwrap();
        let repo = tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(tmp.join("bin")).unwrap();
        fs::create_dir_all(tmp.join("claude/projects/bucket")).unwrap();
        let init = git().args(["init", "-q"]).current_dir(&repo).status();
        assert!(init.unwrap().success());
        let mut f = Self {
            tmp,
            repo,
            store: PathBuf::new(),
        };
        assert!(f.cli(&["init"]).status.success());
        let mut slots = fs::read_dir(f.tmp.join("forge/projects")).unwrap();
        f.store = slots.next().unwrap().unwrap().path();
        f
    }
    fn cli(&self, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.tmp.join("bin").display());
        Command::new(env!("CARGO_BIN_EXE_skill-forge"))
            .args(args)
            .current_dir(&self.repo)
            .env("PATH", path)
            .env("HOME", &self.tmp)
            .env("SKILL_FORGE_HOME", self.tmp.join("forge"))
            .env("CLAUDE_CONFIG_DIR", self.tmp.join("claude"))
            .output()
            .unwrap()
    }
    /// `git worktree add` needs a commit first.
    fn worktree(&self) -> PathBuf {
        let path = self.tmp.join("linked");
        for args in [
            &[
                "-c",
                "user.name=F",
                "-c",
                "user.email=f@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ][..],
            &["worktree", "add", "-q", "--detach", path.to_str().unwrap()][..],
        ] {
            let git = git().args(args).current_dir(&self.repo).status();
            assert!(git.unwrap().success());
        }
        path
    }
    /// Installed by hand from a linked worktree.
    fn promoted_in(&self, dir: &PathBuf) {
        self.ready("check-first", "fixture steps");
        let mut child = Command::new(env!("CARGO_BIN_EXE_skill-forge"))
            .args(["promote", "check-first"])
            .current_dir(dir)
            .env("HOME", &self.tmp)
            .env("SKILL_FORGE_HOME", self.tmp.join("forge"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"approve check-first\n").unwrap();
        drop(input);
        assert!(child.wait().unwrap().success());
    }
    /// Adds a change to the active skill, backed by two more sessions.
    fn patch(&self, content: &str) {
        self.patch_from(content, 3);
    }
    fn patch_from(&self, content: &str, first: u8) {
        let mut state = self.state();
        let ids = [first, first + 1].map(|i| format!("00000000-0000-4000-8000-{i:012}"));
        for id in &ids {
            state["sessions"][id] =
                json!({"offset":1,"decision":{"action":"reinforce","draft":"check-first"}});
        }
        let base = fs::read_to_string(self.store.join("skills/check-first/SKILL.md")).unwrap();
        state["drafts"]["check-first"] = json!({"description":"fixture","content":content,
            "evidence":ids,"patch":{"base":base,"summary":"fixture change"}});
        fs::write(self.store.join("state.json"), state.to_string()).unwrap();
        self.view("check-first", content, &ids);
    }
    fn view(&self, name: &str, content: &str, ids: &[String]) {
        let dir = self.store.join("_drafts").join(name);
        fs::create_dir_all(&dir).unwrap();
        let text = format!(
            "---\nname: \"{name}\"\ndescription: \"fixture\"\nevidence: {}\n---\n{content}\n",
            json!(ids)
        );
        fs::write(dir.join("SKILL.md"), text).unwrap();
    }
    fn auto(&self) -> (bool, String) {
        let out = self.cli(&["run", "--auto", "--project", self.repo.to_str().unwrap()]);
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    }
    /// The fake CLI logs each call, then answers with this verdict, or fails without one.
    fn reviewer(&self, verdict: Option<&str>) {
        let calls = self.tmp.join("calls");
        let answer = match verdict {
            Some(v) => format!(
                "echo '{}'",
                json!({"is_error":false,"subtype":"success","structured_output":{"verdict":v,"reason":"fixture reason"}})
            ),
            None => "exit 1".into(),
        };
        let file = self.tmp.join("bin/claude");
        let script = format!("#!/bin/sh\ncat >> '{}'\n{answer}\n", calls.display());
        fs::write(&file, script).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn reviewed(&self) -> bool {
        self.tmp.join("calls").exists()
    }
    /// A draft two sessions agree on, as collection leaves it.
    fn ready(&self, name: &str, content: &str) {
        let ids = [1, 2].map(|i| format!("00000000-0000-4000-8000-{i:012}"));
        let row = json!({"offset":1,"decision":{"action":"reinforce","draft":name}});
        let draft = json!({"description":"fixture","content":content,"evidence":ids,"patch":null});
        let state = json!({"version":1,"sessions":{&ids[0]:row,&ids[1]:row},"drafts":{name:draft}});
        fs::write(self.store.join("state.json"), state.to_string()).unwrap();
        self.view(name, content, &ids);
    }
    fn state(&self) -> Value {
        serde_json::from_slice(&fs::read(self.store.join("state.json")).unwrap()).unwrap()
    }
    fn linked(&self, name: &str) -> bool {
        let found = [".claude", ".agents"]
            .map(|scope| self.repo.join(scope).join("skills").join(name).is_symlink());
        assert_eq!(found[0], found[1]);
        found[0]
    }
    fn age(&self, file: PathBuf, days: u64) {
        let time = SystemTime::now() - Duration::from_secs(days * DAY);
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_times(FileTimes::new().set_modified(time)).unwrap();
    }
    fn installed(label: &str, days: u64) -> Self {
        let f = Self::new(label);
        f.ready("check-first", "fixture steps");
        f.reviewer(Some("approve"));
        let (ok, out) = f.auto();
        assert!(ok && out.contains("INSTALLED: check-first"), "{out}");
        f.age(f.store.join("skills/check-first/SKILL.md"), days);
        f
    }
    fn busy(&self) {
        self.log("busy.jsonl", call("another-skill"), 1);
    }
    fn log(&self, path: &str, record: Value, days: u64) {
        let file = self.tmp.join("claude/projects/bucket").join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, record.to_string()).unwrap();
        self.age(file, days);
    }
}
/// A hook's GIT_* variables would point these commands at the real repository.
fn git() -> Command {
    let mut git = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            git.env_remove(key);
        }
    }
    git
}
fn call(skill: &str) -> Value {
    json!({"type":"assistant","cwd":"/deleted/worktree","message":{"content":[
        {"type":"tool_use","name":"Skill","input":{"skill":skill}}]}})
}

#[test]
fn approved_candidate_is_installed_without_a_prompt() {
    let f = Fixture::installed("approve", 0);
    assert!(f.linked("check-first"));
    assert!(f.state()["active"]["check-first"].is_object());
    let input = fs::read_to_string(f.tmp.join("calls")).unwrap();
    assert!(input.contains("fixture steps"));
}

#[test]
fn refused_candidate_is_kept_aside_and_never_reviewed_again() {
    let f = Fixture::new("refuse");
    f.ready("check-first", "fixture steps");
    f.reviewer(Some("reject"));
    let (ok, out) = f.auto();
    assert!(
        ok && out.contains("REFUSED: check-first: fixture reason"),
        "{out}"
    );
    let state = f.state();
    assert_eq!(state["retired"]["check-first"]["content"], "fixture steps");
    assert!(state["drafts"]["check-first"].is_null() && !f.linked("check-first"));
    fs::remove_file(f.tmp.join("calls")).unwrap();
    f.reviewer(Some("approve"));
    assert!(f.auto().0 && !f.reviewed() && !f.linked("check-first"));
}

#[test]
fn hidden_characters_are_refused_before_any_model_call_but_emoji_are_not() {
    let f = Fixture::new("hidden");
    f.ready("check-first", "safe\u{202e}text");
    f.reviewer(Some("approve"));
    let (ok, out) = f.auto();
    assert!(ok && out.contains("REFUSED") && !f.reviewed(), "{out}");
    let f = Fixture::new("emoji");
    f.ready("check-first", "\u{26a0}\u{fe0f} 주의");
    f.reviewer(Some("approve"));
    assert!(f.auto().0 && f.linked("check-first"));
}

#[test]
fn failed_or_unreadable_review_installs_nothing_and_is_retried() {
    let f = Fixture::new("failed");
    f.ready("check-first", "fixture steps");
    for verdict in [None, Some("maybe")] {
        f.reviewer(verdict);
        assert!(!f.auto().0 && !f.linked("check-first"));
        assert!(f.state()["drafts"]["check-first"].is_object());
    }
    f.reviewer(Some("approve"));
    assert!(f.auto().0 && f.linked("check-first"));
}

#[test]
fn unused_skill_is_retired_after_two_weeks_with_its_text() {
    let f = Fixture::installed("unused", 15);
    f.log("other.jsonl", call("check-first-two"), 1);
    f.log("old.jsonl", call("check-first"), 16);
    let (ok, out) = f.auto();
    assert!(ok && out.contains("RETIRED: check-first"), "{out}");
    let state = f.state();
    assert!(!f.linked("check-first") && state["active"]["check-first"].is_null());
    assert_eq!(state["retired"]["check-first"]["content"], "fixture steps");
    let list = f.cli(&["list"]);
    assert!(
        String::from_utf8(list.stdout)
            .unwrap()
            .contains("보관 check-first")
    );
}

#[test]
fn recent_or_used_skills_stay() {
    let f = Fixture::installed("recent", 13);
    assert!(f.auto().0 && f.linked("check-first"));
    let typed =
        json!({"type":"user","message":{"content":"<command-name>/check-first</command-name>"}});
    for (i, record) in [call("check-first"), typed].into_iter().enumerate() {
        let f = Fixture::installed(&format!("used-{i}"), 15);
        f.log("session/subagents/agent.jsonl", record, 1);
        assert!(f.auto().0 && f.linked("check-first"));
    }
}

#[test]
fn unreadable_usage_never_retires() {
    let f = Fixture::installed("no-logs", 15);
    fs::remove_dir_all(f.tmp.join("claude/projects")).unwrap();
    assert!(!f.auto().0 && f.linked("check-first"));
}

#[test]
fn interrupted_removal_is_finished_by_the_next_run() {
    let f = Fixture::installed("resume", 0);
    let journal = json!({
        "name":"check-first","root":f.repo,"kind":"active",
        "item":f.state()["active"]["check-first"],
        "exclude":fs::read(f.repo.join(".git/info/exclude")).unwrap(),
    });
    fs::write(f.store.join("removal.json"), journal.to_string()).unwrap();
    fs::remove_file(f.repo.join(".claude/skills/check-first")).unwrap();
    let (ok, out) = f.auto();
    assert!(ok && f.linked("check-first"), "{out}");
    assert!(!f.store.join("removal.json").exists());
}

#[test]
fn auto_needs_one_project_and_a_real_run() {
    let f = Fixture::new("flags");
    assert!(!f.cli(&["run", "--auto"]).status.success());
    for preview in ["--dry-run", "--show-input"] {
        assert!(
            !f.cli(&["run", "--auto", "--project", ".", preview])
                .status
                .success()
        );
    }
}

#[test]
fn journal_and_skill_of_another_worktree_are_handled() {
    let f = Fixture::new("worktree");
    let wt = f.worktree();
    f.promoted_in(&wt);
    let active = f.state()["active"]["check-first"].clone();
    let link = wt.join(".claude/skills/check-first");
    let journal = json!({"name":"check-first","root":wt,"kind":"active","item":active,
        "exclude":fs::read(f.repo.join(".git/info/exclude")).unwrap()});
    fs::write(f.store.join("removal.json"), journal.to_string()).unwrap();
    fs::remove_file(&link).unwrap();
    let (ok, out) = f.auto();
    assert!(ok && link.is_symlink() && !f.linked("check-first"), "{out}");

    fs::remove_dir_all(&wt).unwrap();
    let (ok, out) = f.auto();
    assert!(ok && out.contains("MOVED: check-first"), "{out}");
    assert!(f.linked("check-first"));
    f.age(f.store.join("skills/check-first/SKILL.md"), 15);
    f.busy();
    let (ok, out) = f.auto();
    assert!(
        ok && out.contains("RETIRED") && !f.linked("check-first"),
        "{out}"
    );
}

#[test]
fn interrupted_install_is_undone_and_then_completed() {
    let f = Fixture::new("resume-install");
    f.ready("check-first", "fixture steps");
    f.reviewer(Some("approve"));
    let journal = json!({"name":"check-first","root":f.repo,
        "proposal":f.state()["drafts"]["check-first"],"old":null,
        "exclude":fs::read(f.repo.join(".git/info/exclude")).unwrap()});
    fs::write(f.store.join("promotion.json"), journal.to_string()).unwrap();
    let (ok, out) = f.auto();
    assert!(
        ok && out.contains("INSTALLED") && f.linked("check-first"),
        "{out}"
    );
}

#[test]
fn approved_change_replaces_the_active_text() {
    let f = Fixture::installed("patch", 0);
    f.patch("better steps");
    assert!(f.auto().0 && f.linked("check-first"));
    f.patch_from("best steps", 5);
    assert!(f.auto().0 && f.linked("check-first"));
    let state = f.state();
    assert_eq!(state["active"]["check-first"]["content"], "best steps");
    let replaced = &state["replaced"];
    assert_eq!(replaced["check-first"]["content"], "fixture steps");
    assert_eq!(replaced["check-first~2"]["content"], "better steps");
    let list = String::from_utf8(f.cli(&["list"]).stdout).unwrap();
    assert!(list.contains("이전 버전 check-first~2"));
}

#[test]
fn retired_texts_of_one_name_are_all_kept() {
    let f = Fixture::installed("keep-all", 0);
    f.patch("refused steps");
    f.reviewer(Some("reject"));
    assert!(f.auto().1.contains("REFUSED"));
    f.age(f.store.join("skills/check-first/SKILL.md"), 15);
    f.busy();
    assert!(f.auto().1.contains("RETIRED"));
    let retired = &f.state()["retired"];
    assert_eq!(retired["check-first"]["content"], "refused steps");
    assert_eq!(retired["check-first~2"]["content"], "fixture steps");
}

#[test]
fn reviewer_sees_linked_long_instructions_and_installed_skills() {
    let f = Fixture::installed("context", 0);
    fs::write(
        f.repo.join("AGENTS.md"),
        format!("{}LAST_RULE", "x".repeat(9000)),
    )
    .unwrap();
    std::os::unix::fs::symlink("AGENTS.md", f.repo.join("CLAUDE.md")).unwrap();
    fs::create_dir_all(f.repo.join(".claude/rules/deep")).unwrap();
    fs::create_dir_all(f.repo.join("docs")).unwrap();
    for (name, text) in [
        (
            ".claude/CLAUDE.md",
            "NESTED_RULE @../docs/more.md, @types/node",
        ),
        (".claude/rules/deep/a.md", "FOLDER_RULE"),
        ("docs/more.md", "IMPORTED_RULE @more.md"),
        ("CLAUDE.local.md", "LOCAL_RULE"),
    ] {
        fs::write(f.repo.join(name), text).unwrap();
    }
    let mut state = f.state();
    let ids = [3, 4].map(|i| format!("00000000-0000-4000-8000-{i:012}"));
    for id in &ids {
        state["sessions"][id] =
            json!({"offset":1,"decision":{"action":"reinforce","draft":"second"}});
    }
    state["drafts"]["second"] =
        json!({"description":"fixture","content":"second steps","evidence":ids,"patch":null});
    fs::write(f.store.join("state.json"), state.to_string()).unwrap();
    f.view("second", "second steps", &ids);
    fs::remove_file(f.tmp.join("calls")).unwrap();
    assert!(f.auto().0 && f.linked("second"));
    let input = fs::read_to_string(f.tmp.join("calls")).unwrap();
    for rule in [
        "LAST_RULE",
        "LOCAL_RULE",
        "NESTED_RULE",
        "FOLDER_RULE",
        "IMPORTED_RULE",
    ] {
        assert_eq!(input.matches(rule).count(), 1, "{rule}");
    }
    assert!(input.contains("fixture steps") && input.contains("second steps"));

    fs::remove_file(f.repo.join("CLAUDE.md")).unwrap();
    fs::write(f.repo.join("CLAUDE.md"), "x".repeat(140_000)).unwrap();
    f.patch("better steps");
    assert!(!f.auto().0);
    fs::write(f.repo.join("CLAUDE.md"), "@~/private.md").unwrap();
    assert!(!f.auto().0);
    assert_eq!(
        f.state()["active"]["check-first"]["content"],
        "fixture steps"
    );
}

#[test]
fn moved_worktree_keeps_its_links_and_is_cleaned_on_retirement() {
    let f = Fixture::new("moved");
    let old = f.worktree();
    f.promoted_in(&old);
    let new = f.tmp.join("elsewhere");
    let moved = git()
        .args([
            "worktree",
            "move",
            old.to_str().unwrap(),
            new.to_str().unwrap(),
        ])
        .current_dir(&f.repo)
        .status();
    assert!(moved.unwrap().success());
    let (ok, out) = f.auto();
    assert!(
        ok && out.contains("MOVED") && !f.linked("check-first"),
        "{out}"
    );
    let link = new.join(".claude/skills/check-first");
    assert!(link.is_symlink());
    f.age(f.store.join("skills/check-first/SKILL.md"), 15);
    f.busy();
    let (ok, out) = f.auto();
    assert!(ok && out.contains("RETIRED") && !link.is_symlink(), "{out}");
}

#[test]
fn retirement_needs_recent_logs_and_moves_a_pending_change_only_with_its_skill() {
    let f = Fixture::installed("quiet", 15);
    assert!(f.auto().0 && f.linked("check-first"));
    f.patch("better steps");
    let mut state = f.state();
    // One session is not enough to review the change, so only retirement could move it.
    let id = state["drafts"]["check-first"]["evidence"][0].clone();
    state["drafts"]["check-first"]["evidence"] = json!([id]);
    fs::write(f.store.join("state.json"), state.to_string()).unwrap();
    f.view(
        "check-first",
        "better steps",
        &[id.as_str().unwrap().into()],
    );
    f.busy();
    let kept = || {
        assert!(!f.auto().0);
        let state = f.state();
        assert!(state["drafts"]["check-first"].is_object() && state["retired"].is_null());
    };
    let extra = f.store.join("skills/check-first/reference.md");
    fs::write(&extra, "user file").unwrap();
    kept();
    fs::remove_file(&extra).unwrap();
    let link = f.repo.join(".claude/skills/check-first");
    let target = fs::read_link(&link).unwrap();
    fs::remove_file(&link).unwrap();
    kept();
    std::os::unix::fs::symlink(target, &link).unwrap();
    assert!(f.auto().0 && !f.linked("check-first"));
    let retired = &f.state()["retired"];
    assert_eq!(retired["check-first"]["content"], "better steps");
    assert_eq!(retired["check-first~2"]["content"], "fixture steps");
}
