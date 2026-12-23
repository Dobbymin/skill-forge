use crate::redact::redact;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Deserialize, Debug)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Decision {
    Skip {
        reason: String,
    },
    Create {
        name: String,
        description: String,
        content: String,
    },
}

/// Runs one headless `claude` call with no tools, no customizations and no saved session.
pub fn distill(system_prompt: &str, input: &str, model: &str, cwd: &Path) -> Result<Decision> {
    // The API wants an object at the top level, so the variants are not a oneOf here.
    let schema = json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["skip", "create"]},
            "reason": {"type": "string"},
            "name": {"type": "string"},
            "description": {"type": "string"},
            "content": {"type": "string"}
        },
        "required": ["action"]
    })
    .to_string();

    // shortcut: no timeout on the call, add one before the unattended launchd run.
    let mut child = Command::new("claude")
        .args([
            "-p",
            "--safe-mode",
            "--no-session-persistence",
            "--tools",
            "",
        ])
        .args(["--model", model, "--output-format", "json"])
        .args(["--json-schema", &schema, "--system-prompt", system_prompt])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot start `claude`")?;
    child
        .stdin
        .take()
        .context("no stdin")?
        .write_all(input.as_bytes())?;
    let out = child.wait_with_output()?;
    let envelope: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if !out.status.success() {
        let message = envelope["result"].as_str().map(String::from);
        let message = message.unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).into_owned());
        bail!("claude failed ({}): {message}", out.status);
    }
    parse(&envelope["structured_output"])
}

/// Trust boundary: the name becomes a file path and the text is later loaded by agents.
fn parse(value: &Value) -> Result<Decision> {
    let decision =
        Decision::deserialize(value).with_context(|| format!("bad decision: {value}"))?;
    if let Decision::Create {
        name,
        description,
        content,
    } = &decision
    {
        ensure!(
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "rejected: invalid skill name {name:?}"
        );
        ensure!(
            redact(description) == *description && redact(content) == *content,
            "rejected: {name} contains a secret, email or home path"
        );
    }
    Ok(decision)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_output() {
        let create = |name: &str, content: &str| {
            parse(&json!({"action":"create","name":name,"description":"d","content":content}))
        };
        assert!(create("use-pnpm", "pnpm 을 쓴다").is_ok());
        assert!(create("../escape", "x").is_err());
        assert!(create("leaky", "mail me@example.com").is_err());
        assert!(matches!(
            parse(&json!({"action":"skip","reason":"r","name":""})),
            Ok(Decision::Skip { .. })
        ));
        assert!(parse(&Value::Null).is_err());
    }
}

#[cfg(test)]
mod decision_privacy {
    use super::*;
    #[test]
    fn skip_and_invalid_decisions_never_expose_model_supplied_values() {
        for v in [
            json!({"action":"skip","reason":"synthetic@example.invalid"}),
            json!({"action":"synthetic@example.invalid"}),
            json!({"action":"create","name":"synthetic@example.invalid","description":"d","content":"c"}),
        ] {
            let err = parse(&v).expect_err("rejected without echoing input");
            assert!(!format!("{err:#}").contains("synthetic@example.invalid"));
        }
    }
}
