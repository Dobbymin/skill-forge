#![cfg(unix)]
//! `run --auto` with synthetic state and a fake CLI. No model is called.
use serde_json::{Value, json};
use std::fs::{self, FileTimes};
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
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .status();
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
        let dir = self.store.join("_drafts").join(name);
        fs::create_dir_all(&dir).unwrap();
        let text = format!(
            "---\nname: \"{name}\"\ndescription: \"fixture\"\nevidence: {}\n---\n{content}\n",
            json!(ids)
        );
        fs::write(dir.join("SKILL.md"), text).unwrap();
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
    fn log(&self, path: &str, record: Value, days: u64) {
        let file = self.tmp.join("claude/projects/bucket").join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, record.to_string()).unwrap();
        self.age(file, days);
    }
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
