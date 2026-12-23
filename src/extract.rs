use crate::redact::redact;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

const SESSION_CHARS: usize = 30_000;
const USER_CHARS: usize = 2_000;
const ASSISTANT_CHARS: usize = 800;
const ERROR_CHARS: usize = 200;

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<(/?)(system-reminder|pasted_content[a-z0-9_-]*)(?:\s[^>]*)?>")
        .expect("valid tag pattern")
});
static KEY_BOUNDARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----(BEGIN|END) [A-Z0-9 -]*PRIVATE KEY-----").expect("valid key boundary")
});

// Drop whole pasted/reminder blocks, including nested or unterminated blocks.
fn without_injected(text: &str) -> String {
    let mut stack = Vec::new();
    let mut last = 0;
    let mut out = String::new();
    for cap in TAG.captures_iter(text) {
        let m = cap.get(0).expect("whole match");
        if stack.is_empty() {
            out.push_str(&text[last..m.start()]);
        }
        if &cap[1] == "/" {
            if stack.last() == Some(&cap[2].to_ascii_lowercase()) {
                stack.pop();
            }
        } else {
            if stack.is_empty() {
                out.push_str("[omitted]");
            }
            stack.push(cap[2].to_ascii_lowercase());
        }
        last = m.end();
    }
    if stack.is_empty() {
        out.push_str(&text[last..]);
    }
    out
}

fn safe_field(text: &str, limit: usize, in_key: &mut bool) -> String {
    let mut last = 0;
    let mut out = String::new();
    for cap in KEY_BOUNDARY.captures_iter(text) {
        let m = cap.get(0).expect("whole match");
        if !*in_key {
            out.push_str(&text[last..m.start()]);
        }
        *in_key = &cap[1] == "BEGIN";
        if *in_key {
            out.push_str("[PRIVATE_KEY]");
        }
        last = m.end();
    }
    if !*in_key {
        out.push_str(&text[last..]);
    }
    clip(&without_injected(&out), limit)
}

pub struct Session {
    pub cwd: String,
    pub transcript: String,
}

/// Turns a session log into redacted text. `None` when no human wrote anything in it.
pub fn extract(jsonl: &str) -> Option<Session> {
    let mut cwd = None;
    let mut lines = Vec::new();
    let mut has_human = false;
    let mut in_key = false;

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
                        .filter(|b| b["type"] == "text")
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                };
                let text = safe_field(&text, USER_CHARS, &mut in_key);
                if !text.trim().is_empty() && !text.replace("[omitted]", "").trim().is_empty() {
                    has_human = true;
                    lines.push(format!("USER: {text}"));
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
                        None => b["content"]
                            .as_array()
                            .and_then(|bs| bs.iter().find(|v| v["type"] == "text"))
                            .unwrap_or(&Value::Null)["text"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    };
                    lines.push(format!(
                        "TOOL_ERROR: {}",
                        safe_field(&text, ERROR_CHARS, &mut in_key)
                    ));
                }
            }
            Some("assistant") => {
                for b in blocks {
                    match b["type"].as_str() {
                        Some("text") => lines.push(format!(
                            "ASSISTANT: {}",
                            safe_field(
                                b["text"].as_str().unwrap_or_default(),
                                ASSISTANT_CHARS,
                                &mut in_key
                            )
                        )),
                        Some("tool_use") => lines.push(format!(
                            "TOOL: {}",
                            safe_field(b["name"].as_str().unwrap_or("?"), 64, &mut in_key)
                        )),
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
    if max == 0 {
        return String::new();
    }
    let text = redact(text);
    if text.chars().count() <= max {
        return text;
    }
    text.chars()
        .take(max - 1)
        .chain(std::iter::once('…'))
        .collect()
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

#[cfg(test)]
mod privacy_contract {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_typed_text_and_masked_diagnostics_reach_input() {
        let rows=[
            json!({"type":"user","cwd":"/r","turnOrigin":"human","message":{"content":[{"type":"text","text":"합성 요청"},{"type":"image","text":"DO_NOT_FORWARD"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"앞 <system-reminder>DO_NOT_FORWARD</system-reminder> 뒤"},{"type":"tool_use","name":"someone@example.invalid","input":{"text":"DO_NOT_FORWARD"}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"DO_NOT_FORWARD"},{"type":"tool_result","is_error":true,"content":"error <pasted_content>DO_NOT_FORWARD"}]}}),
            json!({"type":"user","turnOrigin":"human","message":{"content":"마지막 <system-reminder>DO_NOT_FORWARD"}}),
        ].map(|r|r.to_string()).join("\n");
        let out = extract(&rows).unwrap().transcript;
        assert!(out.contains("합성 요청") && out.contains("TOOL_ERROR: error"));
        assert!(!out.contains("DO_NOT_FORWARD") && !out.contains("@example"));
        assert_eq!(clip("가나다라", 3).chars().count(), 3);
        assert!(clip("가", 0).is_empty());
    }
    #[test]
    fn never_forwards_body_of_a_pem_block_split_between_turns() {
        let chunks = [
            "메시지",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "FAKE_PRIVATE_MATERIAL",
            "-----END OPENSSH PRIVATE KEY-----",
            "보존할 문장",
        ];
        let rows = chunks
            .map(|s| {
                json!({"type":"user","cwd":"/r","turnOrigin":"human","message":{"content":s}})
                    .to_string()
            })
            .join("\n");
        let out = extract(&rows).unwrap().transcript;
        assert!(!out.contains("FAKE_PRIVATE_MATERIAL"));
        assert!(out.contains("보존할 문장"));
    }
}
