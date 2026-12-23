mod distill;
mod extract;
mod project;
mod redact;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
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

fn init(home: &Path) -> Result<()> {
    let git_dir = project::register(home, Path::new("."))?;
    let prompt = home.join("prompts/distill.md");
    if !prompt.exists() {
        fs::create_dir_all(home.join("prompts"))?;
        fs::write(&prompt, DEFAULT_PROMPT)?;
    }
    println!(
        "registered {}\nprompt: {}",
        redact::redact(&git_dir.to_string_lossy()),
        redact::redact(&prompt.to_string_lossy())
    );
    Ok(())
}

/// Top-level session logs only (subagent logs sit deeper), newest first.
fn recent_logs(claude: &Path, now: SystemTime) -> Result<Vec<PathBuf>> {
    let dir = claude.join("projects");
    let mut logs: Vec<(SystemTime, PathBuf)> = fs::read_dir(&dir)
        .context("cannot read session index")?
        .flatten()
        .filter(|d| d.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|d| fs::read_dir(d.path()).ok())
        .flat_map(|files| files.flatten())
        .filter(|f| f.file_type().is_ok_and(|t| t.is_file()))
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| {
            let modified = fs::metadata(&p).ok()?.modified().ok()?;
            let age = now.duration_since(modified).ok()?;
            (QUIET..=WINDOW).contains(&age).then_some((modified, p))
        })
        .collect();
    logs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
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
                extract::clip(&skill.file_name().to_string_lossy(), 64),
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
    let projects = project::load(home);
    if projects.is_empty() {
        bail!("no registered repository, run `skill-forge init` inside one");
    }
    let prompt_file = home.join("prompts/distill.md");
    let prompt = fs::read_to_string(&prompt_file).context("cannot read distillation prompt")?;

    ensure!(
        redact::redact(&prompt) == prompt,
        "distillation prompt contains sensitive data; edit the local prompt"
    );
    let mut done = 0;
    let mut failed = 0;
    for log in recent_logs(claude, SystemTime::now())? {
        if done == MAX_SESSIONS {
            break;
        }
        let Ok(file) = fs::File::open(&log) else {
            continue;
        };
        let Some((owner, session)) = project::session(BufReader::new(file), &projects) else {
            continue;
        };
        let Some(root) = project::worktree_root(Path::new(&session.cwd), owner) else {
            continue;
        };
        done += 1;
        let input = format!(
            "{}\n## Session transcript\n{}",
            known(claude, &root),
            session.transcript
        );
        // The log filename is caller-controlled and may itself contain a secret.
        println!("\n=== session {done} ({} chars)", input.chars().count());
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
