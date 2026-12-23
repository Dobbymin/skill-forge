use crate::redact::redact;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Deserialize, Serialize, Debug)]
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
#[cfg(unix)]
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

    ensure!(
        !model.is_empty()
            && model.len() <= 120
            && model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
            && !model.starts_with('-'),
        "invalid Claude model"
    );
    let args = [
        "-p",
        "--safe-mode",
        "--no-session-persistence",
        "--tools",
        "",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--model",
        model,
        "--output-format",
        "json",
        "--json-schema",
        &schema,
        "--system-prompt",
        system_prompt,
    ];
    let bytes = crate::runner::call(&args, input.as_bytes(), cwd)?;
    let envelope: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid CLI response"))?;
    if envelope["is_error"] != false || envelope["subtype"] != "success" {
        bail!("claude returned an unsuccessful result");
    }
    parse(&envelope["structured_output"])
}

#[cfg(not(unix))]
pub fn distill(_: &str, _: &str, _: &str, _: &Path) -> Result<Decision> {
    bail!("bounded Claude execution requires macOS or Linux")
}

/// Trust boundary: the name becomes a file path and the text is later loaded by agents.
fn parse(value: &Value) -> Result<Decision> {
    let decision =
        Decision::deserialize(value).map_err(|_| anyhow::anyhow!("invalid structured decision"))?;
    if let Decision::Skip { reason } = &decision {
        ensure!(redact(reason) == *reason, "rejected: sensitive decision");
    }
    if let Decision::Create {
        name,
        description,
        content,
    } = &decision
    {
        ensure!(
            (1..=64).contains(&name.len())
                && redact(name) == *name
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "rejected: invalid skill name"
        );
        ensure!(
            redact(description) == *description && redact(content) == *content,
            "rejected: sensitive decision"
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
