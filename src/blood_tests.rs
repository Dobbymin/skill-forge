use super::*;
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::process::{Command, Stdio};

const BLOOD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/blood/skillforge");

#[test]
#[ignore = "blood build 후 실행"]
fn selection() -> Result<()> {
    let base = "abcdef01-2345-6789-abcd-ef0123456789";
    let mut ids = BTreeSet::from([
        base.to_owned(),
        String::new(),
        base.to_uppercase(),
        format!("{base}x"),
        base[..35].to_owned(),
        "00000000-0000-0000-0000-000000000000".to_owned(),
    ]);
    for i in 0..base.len() {
        for ch in "af0F-X가".chars() {
            ids.insert(format!("{}{ch}{}", &base[..i], &base[i + 1..]));
        }
    }
    assert_eq!(ids.len(), 248);
    let dir = std::env::temp_dir().join(format!("forge-blood-state-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let mut store = state::Store::open(&dir)?;
    let start = QUIET.as_nanos() as u64;
    let end = WINDOW.as_nanos() as u64;
    for (saved, offset) in [
        (None, 0),
        (Some(0), 0),
        (Some(50), 49),
        (Some(50), 50),
        (Some(50), 51),
        (Some(u64::MAX), u64::MAX),
    ] {
        if let Some(previous) = saved {
            store.record(
                base,
                previous,
                distill::Decision::Skip {
                    reason: String::new(),
                },
            )?;
        }
        for age in [0, start - 1, start, start + 1, end, end + 1, u64::MAX] {
            let output = Command::new(BLOOD)
                .arg(age.to_string())
                .arg(saved.map_or_else(|| "-".into(), |n| n.to_string()))
                .arg(offset.to_string())
                .args(&ids)
                .output()?;
            assert!(output.status.success());
            let pending = (QUIET..=WINDOW).contains(&Duration::from_nanos(age))
                && !store.completed(base, offset);
            let expected: String = ids
                .iter()
                .map(|id| {
                    if pending && state::valid_id(id) {
                        "1\n"
                    } else {
                        "0\n"
                    }
                })
                .collect();
            assert_eq!(
                output.stdout,
                expected.as_bytes(),
                "{age} {saved:?} {offset}"
            );
        }
    }
    drop(store);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
#[ignore = "blood build 후 실행"]
fn scan() -> Result<()> {
    let root = std::env::temp_dir().join(format!("forge-blood-scan-{}", std::process::id()));
    fs::create_dir(&root)?;
    let projects = root.join("projects");
    let bucket = projects.join("세션 [1]");
    fs::create_dir_all(bucket.join("nested"))?;
    fs::create_dir_all(projects.join("b"))?;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let ns = Duration::from_nanos(1);
    let log =
        |name: &str, modified| fs::File::create_new(bucket.join(name))?.set_modified(modified);
    for n in (0..12).rev() {
        log(&format!("{n:02}.jsonl"), now - QUIET)?;
    }
    log("../b/name\n2.jsonl", now - QUIET)?;
    log("oldest.jsonl", now - WINDOW)?;
    log("middle.jsonl", now - QUIET - ns)?;
    log("young.jsonl", now - QUIET + ns)?;
    log("old.jsonl", now - WINDOW - ns)?;
    log("future.jsonl", now + ns)?;
    log(".jsonl", now - QUIET)?;
    log("wrong.JSONL", now - QUIET)?;
    log("nested/hidden.jsonl", now - QUIET)?;
    symlink("nested/hidden.jsonl", bucket.join("link.jsonl"))?;
    symlink(&bucket, projects.join("link"))?;
    fs::create_dir(bucket.join("dir.jsonl"))?;
    let logs = recent_logs(&root, now)?;
    assert_eq!(logs.len(), 15);
    let mut expected = Vec::new();
    for path in logs {
        expected.extend(path.as_os_str().as_encoded_bytes());
        expected.push(0);
    }
    let output = Command::new(BLOOD)
        .arg("--scan")
        .arg(projects)
        .arg(
            now.duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos()
                .to_string(),
        )
        .output()?;
    fs::remove_dir_all(root)?;
    assert!(output.status.success());
    assert_eq!(output.stdout, expected);
    Ok(())
}

#[test]
#[ignore = "blood build 후 실행"]
fn masks() -> Result<()> {
    for (input, expected) in [
        ("sk-0123456789abcdef", "[TOKEN]"),
        ("ghp_abcdefghij0123456789abcd", "[TOKEN]"),
        ("AKIAABCDEFGHIJKLMNOP", "[TOKEN]"),
        ("eyJabcdefgh.abcdefgh.abcdefgh", "[JWT]"),
        ("DB_PASSWORD=hunter2hunter2", "DB_PASSWORD=\"[SECRET]\""),
        ("\"apiKey\": \"abcdef123456\"", "\"apiKey\": \"[SECRET]\""),
        (
            "postgres://admin:s3cretpw@db:5432/x",
            "postgres://[CREDENTIALS]@db:5432/x",
        ),
        ("-----BEGIN RSA PRIVATE KEY-----\nMIIEabc", "[PRIVATE_KEY]"),
        (
            "-----BEGIN PRIVATE KEY-----\nmock\n-----END PRIVATE KEY-----\n끝",
            "[PRIVATE_KEY]\n끝",
        ),
        (
            "API_KEY='temporary value' PASSWORD=abc Bearer shortkey",
            "API_KEY=\"[SECRET]\" PASSWORD=\"[SECRET]\" Bearer [TOKEN]",
        ),
        (
            "/Users/synthetic/projects /home/example/work",
            "~/projects ~/work",
        ),
        ("C:\\Users\\mock\\x", "~\\x"),
        (
            "password:\n  temporary-sensitive-value",
            "password:\n  \"[SECRET]\"",
        ),
        (
            "API_KEY\r\n =\r\n 'temporary-sensitive-value'",
            "API_KEY\r\n =\r\n \"[SECRET]\"",
        ),
        (
            "Authorization: Bearer\n temporary-sensitive-value",
            "Authorization: Bearer\n [TOKEN]",
        ),
        (
            "Authorization: Basic temporary-sensitive-value",
            "Authorization: Basic [TOKEN]",
        ),
        (
            "DB_PASSWORD=some;synthetic-suffix",
            "DB_PASSWORD=\"[SECRET]\"",
        ),
        ("PASSWORD=left]synthetic-suffix", "PASSWORD=\"[SECRET]\""),
        ("SECRET=left}synthetic-suffix", "SECRET=\"[SECRET]\""),
        ("API_KEY=left\\ synthetic-suffix", "API_KEY=\"[SECRET]\""),
        ("PASSWD=left'synthetic-suffix'", "PASSWD=\"[SECRET]\""),
        ("bearer of good news", "bearer of good news"),
        (
            "토큰 갱신 로직은 refresh interceptor 에서 처리한다",
            "토큰 갱신 로직은 refresh interceptor 에서 처리한다",
        ),
    ] {
        for sample in [input, expected] {
            assert_eq!(redact::redact(sample), expected);
            let mut child = Command::new(BLOOD)
                .arg("--mask")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            child.stdin.take().unwrap().write_all(sample.as_bytes())?;
            let output = child.wait_with_output()?;
            assert!(output.status.success());
            assert_eq!(output.stdout, expected.as_bytes());
        }
    }
    Ok(())
}
