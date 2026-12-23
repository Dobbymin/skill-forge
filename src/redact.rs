use regex::Regex;
use std::sync::LazyLock;

static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        // An unterminated key block is masked to the end of the text.
        (r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)", "[PRIVATE_KEY]"),
        (r"\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,}|xox[baprs]-[A-Za-z0-9-]{10,}|nvapi-[A-Za-z0-9_-]{20,})", "[TOKEN]"),
        (r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", "[JWT]"),
        (r"(?i)(\bauthorization\s*:\s*(?:basic|bearer)\s+)[A-Za-z0-9._~+/=-]+", "${1}[TOKEN]"),
        (r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{6,}", "Bearer [TOKEN]"),
        (r"(://)[^/\s:@]+:[^/\s@]+@", "${1}[CREDENTIALS]@"),
        (r#"(?is)((?:password|passwd|secret|token|api[_-]?key|access[_-]?key)[a-z0-9_]*["']?\s*[:=]\s*)(?:"(?:\\.|[^"\\])*(?:"|\z)|'[^']*(?:'|\z)|\\.|[^\s"'\\]+)+"#, "${1}\"[SECRET]\""),
        (r"(?:/Users/|/home/)[^/\s]+", "~"),
        (r"(?i)[a-z]:\\users\\[^\\\s]+", "~"),
        (r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b", "[EMAIL]"),
    ]
    .into_iter()
    .map(|(pattern, mask)| (Regex::new(pattern).expect("valid regex"), mask))
    .collect()
});

pub fn redact(text: &str) -> String {
    let mut out = match std::env::var("HOME") {
        Ok(home) if home.len() > 1 => text.replace(&home, "~"),
        _ => text.to_string(),
    };
    for (rule, mask) in RULES.iter() {
        out = rule.replace_all(&out, *mask).into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn masks_secrets_and_keeps_prose() {
        let home = std::env::var("HOME").unwrap();
        let api_key = format!("sk-{}", "a1".repeat(12));
        for secret in [
            api_key.as_str(),
            "ghp_abcdefghij0123456789abcd",
            "AKIAABCDEFGHIJKLMNOP",
            "DB_PASSWORD=hunter2hunter2",
            "\"apiKey\": \"abcdef123456\"",
            "postgres://admin:s3cretpw@db:5432/x",
            "someone@example.com",
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEabc",
        ] {
            let out = redact(secret);
            assert!(out.contains('['), "not masked: {secret} -> {out}");
        }
        assert_eq!(redact(&format!("{home}/x")), "~/x");
        let prose = "토큰 갱신 로직은 refresh interceptor 에서 처리한다";
        assert_eq!(redact(prose), prose);
    }
}

#[cfg(test)]
mod variations {
    #[test]
    fn masks_whole_quoted_values_short_tokens_and_other_home_paths() {
        let sample = "API_KEY='temporary value' PASSWORD=abc Bearer shortkey /Users/synthetic/projects /home/example/work";
        let safe = super::redact(sample);
        for forbidden in [
            "temporary",
            " value",
            "=abc",
            "shortkey",
            "/Users/synthetic",
            "/home/example",
        ] {
            assert!(!safe.contains(forbidden));
        }
        assert_eq!(super::redact(&safe), safe);
    }
}

#[cfg(test)]
mod folded_credentials {
    #[test]
    fn multiline_and_basic_headers_are_masked_before_and_after_distillation() {
        for text in [
            "password:\n  temporary-sensitive-value",
            "API_KEY\r\n =\r\n 'temporary-sensitive-value'",
            "Authorization: Bearer\n temporary-sensitive-value",
            "Authorization: Basic temporary-sensitive-value",
        ] {
            let out = super::redact(text);
            assert!(!out.contains("temporary-sensitive-value"));
            assert_eq!(out, super::redact(&out));
        }
        assert_eq!(super::redact("bearer of good news"), "bearer of good news");
    }
}

#[cfg(test)]
mod punctuation {
    #[test]
    fn key_values_do_not_leak_suffixes_after_punctuation() {
        for s in [
            r"DB_PASSWORD=some;synthetic-suffix",
            r"PASSWORD=left]synthetic-suffix",
            r"SECRET=left}synthetic-suffix",
            r"API_KEY=left\ synthetic-suffix",
            "PASSWD=left'synthetic-suffix'",
        ] {
            let out = super::redact(s);
            assert!(!out.contains("synthetic-suffix"));
            assert_eq!(super::redact(&out), out);
        }
    }
}
