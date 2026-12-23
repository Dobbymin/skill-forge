use crate::redact::redact;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Decision {
    Skip {
        reason: String,
    },
    Reinforce {
        draft: String,
    },
    Patch {
        target_skill: String,
        diff_summary: String,
        updated_content: String,
    },
    Create {
        name: String,
        description: String,
        content: String,
    },
}

/// Runs one headless `claude` call with no tools, no customizations and no saved session.
/// The outer error is a failed call worth retrying, the inner one an answer we refuse.
#[cfg(unix)]
pub fn distill(
    system_prompt: &str,
    input: &str,
    model: &str,
    cwd: &Path,
) -> Result<Result<Decision>> {
    // The API wants an object at the top level, so the variants are not a oneOf here.
    let schema = json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["skip", "create", "reinforce", "patch"]},
            "draft":{"type":"string"}, "target_skill":{"type":"string"}, "diff_summary":{"type":"string"}, "updated_content":{"type":"string"},
            "reason": {"type": "string"},
            "name": {"type": "string"},
            "description": {"type": "string"},
            "content": {"type": "string"}
        },
        "required": ["action"]
    });
    let system_prompt = format!(
        "{system_prompt}\n{}",
        include_str!("../prompts/decisions.md")
    );
    Ok(parse(&ask(&system_prompt, &schema, input, model, cwd)?))
}

/// The isolated call itself: no tools, settings, customizations or saved session.
#[cfg(unix)]
pub fn ask(
    system_prompt: &str,
    schema: &Value,
    input: &str,
    model: &str,
    cwd: &Path,
) -> Result<Value> {
    let schema = schema.to_string();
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
    let mut envelope: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid CLI response"))?;
    if envelope["is_error"] != false || envelope["subtype"] != "success" {
        bail!("claude returned an unsuccessful result");
    }
    let answer = envelope["structured_output"].take();
    ensure!(!answer.is_null(), "claude returned no structured output");
    Ok(answer)
}

#[cfg(not(unix))]
pub fn distill(_: &str, _: &str, _: &str, _: &Path) -> Result<Result<Decision>> {
    bail!("bounded Claude execution requires macOS or Linux")
}

/// Trust boundary: the name becomes a file path and the text is later loaded by agents.
fn parse(value: &Value) -> Result<Decision> {
    let decision =
        Decision::deserialize(value).map_err(|_| anyhow::anyhow!("invalid structured decision"))?;
    if let Decision::Skip { reason } = &decision {
        ensure!(
            crate::draft::text(reason, 2000, false),
            "invalid skip explanation"
        );
    }
    validate(&decision)?;
    Ok(decision)
}
pub fn validate(decision: &Decision) -> Result<()> {
    if let Decision::Skip { reason } = decision {
        ensure!(redact(reason) == *reason, "rejected: sensitive decision");
    }
    match decision {
        Decision::Create {
            name,
            description,
            content,
        } => ensure!(
            crate::draft::name(name)
                && crate::draft::text(description, 350, true)
                && crate::draft::text(content, 30000, false),
            "invalid or sensitive proposal"
        ),
        Decision::Reinforce { draft } => {
            ensure!(crate::draft::name(draft), "invalid draft reference")
        }
        Decision::Patch {
            target_skill,
            diff_summary,
            updated_content,
        } => ensure!(
            crate::draft::name(target_skill)
                && crate::draft::text(diff_summary, 700, true)
                && crate::draft::text(updated_content, 30000, false),
            "invalid or sensitive patch"
        ),
        Decision::Skip { .. } => (),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_action_shapes_reject_malformed_or_sensitive_fields() {
        for good in [
            json!({"action":"skip","reason":"one-time request"}),
            json!({"action":"create","name":"fixture","description":"a trigger","content":"a step"}),
            json!({"action":"reinforce","draft":"fixture"}),
            json!({"action":"patch","target_skill":"fixture","diff_summary":"update a step","updated_content":"new step"}),
        ] {
            assert!(parse(&good).is_ok());
        }
        for bad in [
            json!({"action":"skip","reason":"  "}),
            json!({"action":"create","name":"fixture","description":"a\nb","content":"x"}),
            json!({"action":"reinforce","draft":"../wrong"}),
            json!({"action":"reinforce","draft":3}),
            json!({"action":"patch","target_skill":"unsafe/path","diff_summary":"text","updated_content":"new"}),
            json!({"action":"patch","target_skill":"fixture","diff_summary":"fixture@example.invalid","updated_content":"new"}),
            json!({"action":"patch","target_skill":"fixture","diff_summary":"text"}),
        ] {
            assert!(parse(&bad).is_err());
        }
    }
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
