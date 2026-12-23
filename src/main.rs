mod distill;
mod extract;
mod redact;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

const DEFAULT_PROMPT: &str = include_str!("../prompts/distill.md");
const QUIET: Duration = Duration::from_secs(6 * 3600);
const WINDOW: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_SESSIONS: usize = 10;

#[derive(Parser)]
#[command(about = "Distills Claude Code sessions into project skills")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Register the current git repository for collection
    Init,
    /// Distill recent quiet sessions of registered repositories
    Run {
        /// Print decisions without saving anything (required until Phase 2)
        #[arg(long)]
        dry_run: bool,
        /// Print what would be sent to the model, without calling it
        #[arg(long)]
        show_input: bool,
        #[arg(long, default_value = "sonnet")]
        model: String,
    },
}

struct Project {
    git_dir: PathBuf,
}

fn main() -> Result<()> {
    let user_home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let env_or = |key: &str, default: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .unwrap_or_else(|| user_home.join(default))
    };
    let home = env_or("SKILL_FORGE_HOME", ".skill-forge");
    let claude = env_or("CLAUDE_CONFIG_DIR", ".claude");

    match Cli::parse().command {
        Cmd::Init => init(&home),
        Cmd::Run {
            dry_run,
            show_input,
            model,
        } => {
            ensure!(
                dry_run || show_input,
                "saving drafts is Phase 2, use `run --dry-run`"
            );
            run(&home, &claude, show_input, &model)
        }
    }
}

/// The shared `.git` directory, so every worktree of a repository is one project.
fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim_end()))
}

fn init(home: &Path) -> Result<()> {
    let git_dir = git_common_dir(Path::new(".")).context("not inside a git repository")?;
    let git_dir = git_dir.to_str().context("repository path is not UTF-8")?;
    let key: String = git_dir
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();

    let project = home.join("projects").join(key);
    fs::create_dir_all(&project)?;
    fs::write(project.join("git-dir"), git_dir)?;

    let prompt = home.join("prompts/distill.md");
    if !prompt.exists() {
        fs::create_dir_all(home.join("prompts"))?;
        fs::write(&prompt, DEFAULT_PROMPT)?;
    }
    println!("registered {git_dir}\nprompt: {}", prompt.display());
    Ok(())
}

fn projects(home: &Path) -> Vec<Project> {
    let Ok(entries) = fs::read_dir(home.join("projects")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path().join("git-dir")).ok())
        .map(|s| Project {
            git_dir: PathBuf::from(s),
        })
        .collect()
}

fn belongs_to(cwd: &Path, project: &Project) -> bool {
    if cwd.is_dir() {
        return git_common_dir(cwd).as_ref() == Some(&project.git_dir);
    }
    // A removed worktree can only be matched by its path.
    project
        .git_dir
        .parent()
        .is_some_and(|root| cwd.starts_with(root))
}

/// Top-level session logs only (subagent logs sit deeper), newest first.
fn recent_logs(claude: &Path, now: SystemTime) -> Result<Vec<PathBuf>> {
    let dir = claude.join("projects");
    let mut logs: Vec<(SystemTime, PathBuf)> = fs::read_dir(&dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .flatten()
        .filter_map(|d| fs::read_dir(d.path()).ok())
        .flat_map(|files| files.flatten())
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| {
            let modified = fs::metadata(&p).ok()?.modified().ok()?;
            let age = now.duration_since(modified).ok()?;
            (QUIET..=WINDOW).contains(&age).then_some((modified, p))
        })
        .collect();
    logs.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    Ok(logs.into_iter().map(|(_, p)| p).collect())
}

/// Names and descriptions of the skills the agent already has, plus its CLAUDE.md files.
fn known(claude: &Path, root: &Path) -> String {
    let mut out = String::from("## Existing skills\n");
    for dir in [root.join(".claude/skills"), claude.join("skills")] {
        for skill in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(text) = fs::read_to_string(skill.path().join("SKILL.md")) else {
                continue;
            };
            let mut lines = text.lines().skip_while(|l| !l.starts_with("description:"));
            let first = lines
                .next()
                .unwrap_or_default()
                .trim_start_matches("description:")
                .trim();
            // YAML block scalars put the text on the following line.
            let description = if matches!(first, "" | ">" | "|" | ">-" | "|-") {
                lines.next().unwrap_or_default().trim()
            } else {
                first
            };
            out += &format!(
                "- {}: {}\n",
                skill.file_name().to_string_lossy(),
                extract::clip(description, 100)
            );
        }
    }
    out += "\n## Existing instructions\n";
    for file in [root.join("CLAUDE.md"), claude.join("CLAUDE.md")] {
        if let Ok(text) = fs::read_to_string(file) {
            out += &extract::clip(&text, 4_000);
            out.push('\n');
        }
    }
    out
}

fn run(home: &Path, claude: &Path, show_input: bool, model: &str) -> Result<()> {
    let projects = projects(home);
    if projects.is_empty() {
        bail!("no registered repository, run `skill-forge init` inside one");
    }
    let prompt_file = home.join("prompts/distill.md");
    let prompt = fs::read_to_string(&prompt_file)
        .with_context(|| format!("cannot read {}", prompt_file.display()))?;

    let mut done = 0;
    let mut failed = 0;
    for log in recent_logs(claude, SystemTime::now())? {
        if done == MAX_SESSIONS {
            break;
        }
        let Some(session) = fs::read_to_string(&log)
            .ok()
            .and_then(|s| extract::extract(&s))
        else {
            continue;
        };
        let Some(project) = projects
            .iter()
            .find(|p| belongs_to(Path::new(&session.cwd), p))
        else {
            continue;
        };
        done += 1;

        let root = project.git_dir.parent().unwrap_or(&project.git_dir);
        let input = format!(
            "{}\n## Session transcript\n{}",
            known(claude, root),
            session.transcript
        );
        let id = log
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        println!(
            "\n=== {id} ({}, {} chars)",
            redact::redact(&session.cwd),
            input.chars().count()
        );
        if show_input {
            println!("{input}");
            continue;
        }
        match distill::distill(&prompt, &input, model, home) {
            Ok(distill::Decision::Skip { reason }) => println!("SKIP: {reason}"),
            Ok(distill::Decision::Create {
                name,
                description,
                content,
            }) => {
                println!("CREATE: {name}\n{description}\n---\n{content}")
            }
            Err(e) => {
                failed += 1;
                println!("ERROR: {e:#}");
            }
        }
    }
    println!("\n{done} session(s), {failed} error(s)");
    ensure!(failed == 0, "{failed} session(s) failed");
    Ok(())
}
