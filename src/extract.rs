use crate::redact::redact;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

const SESSION_CHARS: usize = 30_000;
const USER_CHARS: usize = 2_000;
const ASSISTANT_CHARS: usize = 800;
const ERROR_CHARS: usize = 200;

static INJECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<system-reminder>.*?</system-reminder>|<pasted_content[^>]*>.*?</pasted_content[^>]*>")
        .expect("valid regex")
});

pub struct Session {
    pub cwd: String,
    pub transcript: String,
}

/// Turns a session log into redacted text. `None` when no human wrote anything in it.
pub fn extract(jsonl: &str) -> Option<Session> {
    let mut cwd = None;
    let mut lines = Vec::new();
    let mut has_human = false;

    for record in jsonl
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        if record["isSidechain"] == true || record["isMeta"] == true {
            continue;
        }
        if cwd.is_none() {
            cwd = record["cwd"].as_str().map(String::from);
        }
        let content = &record["message"]["content"];
        let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
        match record["type"].as_str() {
            Some("user") if record["turnOrigin"] == "human" => {
                let text = match content.as_str() {
                    Some(s) => s.to_string(),
                    None => blocks
                        .iter()
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                };
                let text = INJECTED.replace_all(&text, "[omitted]");
                if !text.trim().is_empty() {
                    has_human = true;
                    lines.push(format!("USER: {}", clip(&text, USER_CHARS)));
                }
            }
            // Of tool results only the failures are kept, never the successful output.
            Some("user") => {
                for b in blocks
                    .iter()
                    .filter(|b| b["type"] == "tool_result" && b["is_error"] == true)
                {
                    let text = match b["content"].as_str() {
                        Some(s) => s.to_string(),
                        None => b["content"][0]["text"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    };
                    lines.push(format!("TOOL_ERROR: {}", clip(&text, ERROR_CHARS)));
                }
            }
            Some("assistant") => {
                for b in blocks {
                    match b["type"].as_str() {
                        Some("text") => lines.push(format!(
                            "ASSISTANT: {}",
                            clip(b["text"].as_str().unwrap_or_default(), ASSISTANT_CHARS)
                        )),
                        Some("tool_use") => {
                            lines.push(format!("TOOL: {}", b["name"].as_str().unwrap_or("?")))
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if !has_human {
        return None;
    }
    let mut transcript = lines.join("\n");
    // shortcut: keeps only the tail of a long session, rank by signal if early corrections get lost.
    if let Some((start, _)) = transcript.char_indices().rev().nth(SESSION_CHARS - 1) {
        transcript.drain(..start);
    }
    Some(Session {
        cwd: cwd?,
        transcript,
    })
}

/// Redacts before clipping, so a cut can never leave half a secret that no rule matches.
pub fn clip(text: &str, max: usize) -> String {
    let text = redact(text);
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_human_text_and_failures_only() {
        let log = [
            json!({"type":"user","cwd":"/r","turnOrigin":"human","message":{"content":"pnpm 써 <system-reminder>hidden</system-reminder>"}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"private"},{"type":"tool_use","name":"Bash","input":{"command":"x"}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"FILE BODY"},{"type":"tool_result","is_error":true,"content":"exit 1"}]}}),
            json!({"type":"user","turnOrigin":"task_notification","message":{"content":"MACHINE"}}),
            json!({"type":"user","isSidechain":true,"turnOrigin":"human","message":{"content":"SIDE"}}),
        ]
        .map(|v| v.to_string())
        .join("\n");

        let session = extract(&log).unwrap();
        assert_eq!(session.cwd, "/r");
        assert_eq!(
            session.transcript,
            "USER: pnpm 써 [omitted]\nTOOL: Bash\nTOOL_ERROR: exit 1"
        );
    }

    #[test]
    fn caps_long_sessions_and_skips_machine_only_ones() {
        let turn = json!({"type":"user","cwd":"/r","turnOrigin":"human","message":{"content":"가".repeat(1_500)}}).to_string();
        let long = vec![turn; 40].join("\n");
        assert_eq!(
            extract(&long).unwrap().transcript.chars().count(),
            SESSION_CHARS
        );
        assert!(extract(r#"{"type":"user","cwd":"/r","message":{"content":"x"}}"#).is_none());
    }
}
