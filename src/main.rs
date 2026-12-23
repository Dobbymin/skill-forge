mod distill;
mod extract;
mod known;
mod project;
mod redact;
#[cfg(unix)]
mod runner;
mod state;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use std::fs;
use std::io::{BufReader, Seek};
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
        /// Print decisions without updating local state
        #[arg(long)]
        dry_run: bool,
        /// Print what would be sent to the model, without calling it
        #[arg(long)]
        show_input: bool,
        /// Include the user-level skills and CLAUDE.md in the model input
        #[arg(long)]
        include_user_context: bool,
        /// Include metadata from this explicitly approved local plugin root
        #[arg(long)]
        plugin_root: Vec<PathBuf>,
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
            include_user_context,
            plugin_root,
        } => run(
            &home,
            &claude,
            (show_input, dry_run),
            &model,
            include_user_context,
            &plugin_root,
        ),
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

fn run(
    home: &Path,
    claude: &Path,
    mode: (bool, bool),
    model: &str,
    include_user: bool,
    plugins: &[PathBuf],
) -> Result<()> {
    let (show_input, dry_run) = mode;
    let persist = !show_input && !dry_run;
    known::validate(claude, include_user, plugins)?;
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
        // Only Claude UUID logs have a durable identity. Ignore unrelated top-level
        // files before reading them, not as a recurring batch error.
        if persist && state::session_id(&log).is_none() {
            continue;
        }
        let Ok(file) = fs::File::open(&log) else {
            continue;
        };
        let mut reader = BufReader::new(file);
        let Some((owner, session)) = project::session(&mut reader, &projects) else {
            continue;
        };
        let Some(root) = project::worktree_root(Path::new(&session.cwd), owner) else {
            continue;
        };
        let mut record = if persist {
            let Some(id) = state::session_id(&log) else {
                continue;
            };
            let Ok(offset) = reader.stream_position() else {
                failed += 1;
                continue;
            };
            let Ok(store) = state::Store::open(&owner.store) else {
                failed += 1;
                println!("ERROR: cannot safely lock or load project state");
                continue;
            };
            if store.completed(id, offset) {
                continue;
            }
            Some((store, id, offset))
        } else {
            None
        };
        done += 1;
        let Ok(known) = known::collect(claude, &root, include_user, plugins) else {
            failed += 1;
            println!("ERROR: session {done}: cannot safely read existing skills or instructions");
            continue;
        };
        let input = format!(
            "{}\n## Session transcript\n{}",
            known.text, session.transcript
        );
        // The log filename is caller-controlled and may itself contain a secret.
        println!("\n=== session {done} ({} chars)", input.chars().count());
        if show_input {
            println!("{input}");
            continue;
        }
        let decision = match distill::distill(&prompt, &input, model, home) {
            Ok(distill::Decision::Create { ref name, .. }) if known.contains(name) => {
                distill::Decision::Skip {
                    reason: "같은 이름의 스킬이 이미 있습니다.".into(),
                }
            }
            Ok(value) => value,
            Err(err) => {
                failed += 1;
                println!("ERROR: {err:#}");
                continue;
            }
        };
        if let Some((store, id, offset)) = &mut record {
            let stored = match decision {
                distill::Decision::Skip { .. } => distill::Decision::Skip {
                    reason: String::new(),
                },
                other => other,
            };
            if store.record(id, *offset, stored).is_err() {
                failed += 1;
                println!("ERROR: cannot save project state");
            } else {
                println!("RECORDED");
            }
        } else {
            match decision {
                distill::Decision::Skip { reason } => println!("SKIP: {reason}"),
                distill::Decision::Create {
                    name,
                    description,
                    content,
                } => println!("CREATE: {name}\n{description}\n---\n{content}"),
            }
        }
    }
    println!("\n{done} session(s), {failed} error(s)");
    ensure!(failed == 0, "{failed} session(s) failed");
    Ok(())
}
