#[cfg(all(test, unix))]
mod blood_tests;
#[cfg(unix)]
mod cancel;
mod distill;
mod draft;
mod extract;
mod known;
#[cfg(all(test, unix))]
mod m1_tests;
#[cfg(unix)]
mod manage;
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
    /// Show this project's skills, or all registered projects
    #[cfg(unix)]
    List {
        #[arg(long)]
        all: bool,
    },
    /// Remove an explicitly selected managed draft or installation
    #[cfg(unix)]
    Remove {
        name: String,
        #[arg(long, value_enum)]
        kind: Option<manage::Kind>,
    },
    /// Review and approve a project-specific skill
    #[cfg(unix)]
    Promote { name: String },
    /// Distill recent quiet sessions of registered repositories
    Run {
        /// Only collect sessions belonging to this registered Git repository
        #[arg(long)]
        project: Option<PathBuf>,
        /// Then install vetted candidates and retire unused skills without asking
        #[arg(long, requires = "project", conflicts_with_all = ["dry_run", "show_input"])]
        auto: bool,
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
        #[cfg(unix)]
        Cmd::Promote { name } => manage::promote(&home, &name),
        #[cfg(unix)]
        Cmd::List { all } => manage::list(&home, all),
        #[cfg(unix)]
        Cmd::Remove { name, kind } => manage::remove(&home, &name, kind),
        Cmd::Run {
            project,
            auto,
            dry_run,
            show_input,
            model,
            include_user_context,
            plugin_root,
        } => {
            ensure!(cfg!(unix) || !auto, "--auto requires macOS or Linux");
            let scope = project.as_deref();
            #[cfg(unix)]
            let unattended = scope.filter(|_| auto);
            #[cfg(unix)]
            if let Some(dir) = unattended {
                manage::auto::resume(&home, dir)?;
            }
            let collected = run(
                &home,
                &claude,
                (show_input, dry_run),
                &model,
                include_user_context,
                &plugin_root,
                scope,
            );
            // One refused session must not hold back candidates that are already complete.
            #[cfg(unix)]
            if let Some(dir) = unattended
                && let Err(err) = manage::auto::apply(&home, &claude, dir, &model)
            {
                println!("ERROR: {err:#}");
                return collected.and(Err(err));
            }
            collected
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

fn run(
    home: &Path,
    claude: &Path,
    mode: (bool, bool),
    model: &str,
    include_user: bool,
    plugins: &[PathBuf],
    scope: Option<&Path>,
) -> Result<()> {
    #[cfg(unix)]
    cancel::install()?;
    let (show_input, dry_run) = mode;
    let persist = !show_input && !dry_run;
    known::validate(claude, include_user, plugins)?;
    let mut projects = project::load(home);
    if let Some(root) = scope {
        let id = project::common_dir(root).context("selected project is not a Git repository")?;
        projects.retain(|p| p.git_dir == id);
    }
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
        #[cfg(unix)]
        cancel::check()?;
        if done == MAX_SESSIONS {
            break;
        }
        let id = state::session_id(&log);
        if persist && id.is_none() {
            continue;
        } // Discard non-UUID logs before opening or sending anything.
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
        let Ok(mut store) = (if persist {
            state::Store::open(&owner.store)
        } else {
            state::Store::access(&owner.store, false)
        }) else {
            failed += 1;
            println!("ERROR: cannot safely open project state");
            continue;
        };
        let Ok(offset) = reader.stream_position() else {
            failed += 1;
            continue;
        };
        if persist && id.is_some_and(|id| store.completed(id, offset)) {
            continue;
        }
        done += 1;
        let Ok(known) = known::collect(claude, &root, include_user, plugins) else {
            failed += 1;
            println!("ERROR: session {done}: cannot safely read existing skills or instructions");
            continue;
        };
        let catalog = store.catalog();
        if catalog.len() > 128 * 1024 {
            failed += 1;
            println!("ERROR: project catalog is too large");
            continue;
        }
        let input = format!(
            "{}{}\n## Session transcript\n{}",
            known.text, catalog, session.transcript
        );
        // The log filename is caller-controlled and may itself contain a secret.
        println!("\n=== session {done} ({} chars)", input.chars().count());
        if show_input {
            println!("{input}");
            continue;
        }
        let answer = match distill::distill(&prompt, &input, model, home) {
            Ok(answer) => answer,
            Err(err) => {
                failed += 1;
                println!("ERROR: {err:#}");
                continue;
            }
        };
        let counted = id.is_some_and(|s| store.already_counted(s));
        let checked = answer.and_then(|decision| {
            if counted {
                return Ok(distill::Decision::Skip {
                    reason: "이미 근거로 센 세션입니다.".into(),
                });
            }
            match &decision {
                distill::Decision::Create { name, .. }
                    if known.contains(name) || local_skill_path_occupied(&root, name)? =>
                {
                    return Ok(distill::Decision::Skip {
                        reason: "같은 이름의 스킬이 이미 있습니다.".into(),
                    });
                }
                distill::Decision::Reinforce { draft }
                    if !store.index.active.contains_key(draft)
                        && (known.contains(draft) || local_skill_path_occupied(&root, draft)?) =>
                {
                    bail!("draft now collides with an existing skill")
                }
                _ => (),
            }
            draft::apply(
                &mut store.index.drafts.clone(),
                &store.index.active,
                id.unwrap_or("preview"),
                &decision,
            )?;
            store.verify_decision(&decision)?;
            Ok(decision)
        });
        let decision = match checked {
            Ok(decision) => decision,
            // Failing to read local files says nothing about the answer, so try again later.
            // InvalidData is different: the file was read, and the user's edit is not UTF-8.
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() != std::io::ErrorKind::InvalidData) =>
            {
                failed += 1;
                println!("ERROR: cannot check local skills: {err:#}");
                continue;
            }
            Err(err) => {
                failed += 1;
                println!("ERROR: rejected answer: {err:#}");
                if !persist {
                    continue;
                }
                // Checkpoint the refusal as a skip, or every run would send this session again.
                distill::Decision::Skip {
                    reason: String::new(),
                }
            }
        };
        #[cfg(unix)]
        cancel::check()?;
        if persist {
            let Some(id) = id else {
                continue;
            };
            let stored = match decision {
                distill::Decision::Skip { .. } => distill::Decision::Skip {
                    reason: String::new(),
                },
                other => other,
            };
            if store.record(id, offset, stored).is_err() {
                failed += 1;
                println!("ERROR: cannot save project state");
            } else {
                println!("RECORDED");
                if let Some(d) = store
                    .index
                    .drafts
                    .values()
                    .find(|d| d.evidence.contains(id) && d.evidence.len() >= 2)
                {
                    println!("READY_FOR_REVIEW: {}", d.evidence.len());
                }
            }
        } else {
            match decision {
                distill::Decision::Reinforce { draft } => println!("REINFORCE: {draft}"),
                distill::Decision::Patch {
                    target_skill,
                    diff_summary,
                    ..
                } => println!("PATCH: {target_skill}: {diff_summary}"),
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

fn local_skill_path_occupied(root: &Path, name: &str) -> std::io::Result<bool> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    for scope in [".claude", ".agents"] {
        match fs::symlink_metadata(root.join(scope).join("skills").join(name)) {
            Ok(_) => return Ok(true),
            Err(err) if matches!(err.kind(), NotFound | NotADirectory) => (),
            Err(err) => return Err(err),
        }
    }
    Ok(false)
}
