use super::*;
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::process::{Command, Stdio};

const BLOOD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/blood/skillforge");

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let dir = fs::canonicalize(std::env::temp_dir())?
            .join(format!("forge-{label}-{}-{stamp}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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
    let scratch = Scratch::new("state")?;
    let mut store = state::Store::open(&scratch.0)?;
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
    Ok(())
}

#[test]
#[ignore = "blood build 후 실행"]
fn scan() -> Result<()> {
    let scratch = Scratch::new("scan")?;
    let root = &scratch.0;
    let projects = root.join("projects");
    let bucket = projects.join("세션 [1]");
    fs::create_dir_all(bucket.join("nested"))?;
    fs::create_dir_all(projects.join("세션 [1]-web"))?;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let ns = Duration::from_nanos(1);
    let log =
        |name: &str, modified| fs::File::create_new(bucket.join(name))?.set_modified(modified);
    for n in (0..12).rev() {
        log(&format!("{n:02}.jsonl"), now - QUIET)?;
    }
    log("../세션 [1]-web/name\n2.jsonl", now - QUIET)?;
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
    let logs = recent_logs(root, now)?;
    assert_eq!(logs.len(), 15);
    assert!(logs[MAX_SESSIONS - 1].ends_with("09.jsonl"));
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
#[test]
#[ignore = "blood build 후 실행"]
fn session_and_batch_parity() -> Result<()> {
    use serde_json::json;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    fn git(dir: &Path, home: &Path, args: &[&str]) -> Result<()> {
        let status = project::git_at(dir)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgSign=false",
            ])
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .status()?;
        ensure!(status.success(), "fixture git {args:?}: {status}");
        Ok(())
    }

    fn oracle(path: &Path, projects: &[project::Project]) -> Result<Option<String>> {
        let reader = BufReader::new(fs::File::open(path)?);
        Ok(
            project::session(reader, projects).and_then(|(owner, session)| {
                project::worktree_root(Path::new(&session.cwd), owner)?;
                Some(session.transcript)
            }),
        )
    }

    fn blood(path: &Path, roots: &[PathBuf]) -> Result<Option<String>> {
        let output = Command::new(BLOOD)
            .arg("--session")
            .args(roots)
            .stdin(fs::File::open(path)?)
            .output()?;
        match output.status.code() {
            Some(0) => Ok(Some(String::from_utf8(output.stdout)?)),
            Some(3) if output.stdout.is_empty() => Ok(None),
            _ => bail!(
                "--session: {}, stdout {} bytes",
                output.status,
                output.stdout.len()
            ),
        }
    }

    let scratch = Scratch::new("session")?;
    let root = &scratch.0;
    let a = root.join("등록 A");
    let linked = root.join("연결 worktree");
    let sub = linked.join("src");
    let b = root.join("등록 B");
    let outside = root.join("미등록");
    for p in [&a, &b, &outside] {
        fs::create_dir(p)?;
        git(p, root, &["init", "-q"])?;
    }
    git(&a, root, &["commit", "--allow-empty", "-qm", "fixture"])?;
    git(
        &a,
        root,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().context("UTF-8")?,
            "HEAD",
        ],
    )?;
    fs::create_dir(&sub)?;
    let roots = [a.clone(), b.clone()];
    let registry = root.join("registry");
    for p in &roots {
        project::register(&registry, p)?;
    }
    let projects = project::load(&registry);
    assert_eq!(projects.len(), 2);
    let common = project::common_dir(&a).context("fixture common dir")?;
    let owner = projects
        .iter()
        .find(|p| p.git_dir == common)
        .context("registered A")?;
    assert_eq!(project::common_dir(&sub).as_ref(), Some(&common));
    assert_eq!(project::worktree_root(&sub, owner).as_ref(), Some(&linked));
    assert_eq!(project::worktree_root(&b, owner), None);

    let human = |p: &Path, s: &str| {
        json!({"type":"user","cwd":p,"turnOrigin":"human","message":{"content":s}}).to_string()
    };
    let input = root.join("synthetic.jsonl");
    let invoke = |args: &[&str], path: &Path| -> Result<std::process::Output> {
        Ok(Command::new(BLOOD)
            .args(args)
            .env("HOME", root)
            .stdin(fs::File::open(path)?)
            .output()?)
    };
    let session_args = ["--session", a.to_str().context("UTF-8")?];
    fs::write(&input, vec![b' '; 4 * 1024 * 1024 + 1])?;
    let oversized = invoke(&session_args, &input)?;
    fs::write(&input, [0xff])?;
    for output in [
        oversized,
        invoke(&session_args, &input)?,
        invoke(&session_args, root)?,
    ] {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
    }
    let limit = vec![b' '; 65536];
    fs::write(&input, &limit)?;
    let exact = invoke(&["--mask"], &input)?;
    assert!(exact.status.success());
    assert_eq!(exact.stdout, limit);
    fs::write(&input, vec![b' '; 65537])?;
    let over = invoke(&["--mask"], &input)?;
    assert_eq!(over.status.code(), Some(1));
    assert!(over.stdout.is_empty());

    let check = |label: &str, log: &str, accepted: bool| -> Result<()> {
        fs::write(&input, log)?;
        let expected = oracle(&input, &projects)?;
        assert_eq!(expected.is_some(), accepted, "{label}: Rust fixture");
        if let Some(text) = &expected {
            assert_eq!(
                &extract::extract(log).context("extract")?.transcript,
                text,
                "{label}"
            );
        }
        assert_eq!(blood(&input, &roots)?, expected, "{label}");
        Ok(())
    };
    let white: String = ('\0'..='\u{3000}').filter(|c| c.is_whitespace()).collect();
    let first = human(&a, "첫 요청");
    let no_cwd = r#"{"type":"user","turnOrigin":"human","message":{"content":"이어 쓰기"}}"#;
    for (label, log, accepted) in [
        (
            "linked",
            format!("{first}\n{}", human(&sub, "같은 저장소")),
            true,
        ),
        ("second registered", human(&b, "별도 등록"), true),
        ("unregistered", human(&outside, "다른 저장소"), false),
        (
            "mixed registered",
            format!("{first}\n{}", human(&b, "다른 소유자")),
            false,
        ),
        (
            "mixed outside",
            format!("{first}\n{}", human(&outside, "미등록")),
            false,
        ),
        ("missing first cwd", format!("{no_cwd}\n{first}"), false),
        ("inherited cwd", format!("{first}\n{no_cwd}"), true),
        (
            "relative cwd",
            format!("{first}\n{}", human(Path::new("."), "상대")),
            false,
        ),
        ("absent path", human(&a.join("없는 경로"), "없음"), false),
        ("empty", String::new(), false),
        ("whitespace only", human(&a, &white), false),
        (
            "omitted + NBSP",
            human(&a, "<system-reminder>x</system-reminder>\u{a0}"),
            false,
        ),
        ("blank lines", format!("{white}\n{first}"), true),
        ("visible U+200B", human(&a, "\u{3000}\u{200b}\u{a0}"), true),
        ("nonblank U+200B line", format!("\u{200b}\n{first}"), false),
        ("malformed tail", format!("{first}\n{{"), false),
        (
            "duplicate header",
            format!("{first}\n{{\"type\":\"user\",\"type\":\"assistant\"}}"),
            false,
        ),
        (
            "no human",
            json!({"type":"assistant","cwd":a,"message":{"content":[]}}).to_string(),
            false,
        ),
    ] {
        check(label, &log, accepted)?;
    }
    let cwd = serde_json::to_string(&sub)?;
    check(
        "duplicate content",
        &format!(
            r#"{{"type":"user","cwd":{cwd},"turnOrigin":"human","message":{{"content":"앞","content":"뒤"}}}}"#
        ),
        true,
    )?;

    let rows = [
        json!({"type":"system","cwd":outside,"message":{"content":"HIDDEN"}}),
        json!({"type":"user","cwd":outside,"isMeta":true,"turnOrigin":"human","message":{"content":"HIDDEN"}}),
        json!({"type":"user","cwd":outside,"isSidechain":true,"turnOrigin":"human","message":{"content":"HIDDEN"}}),
        json!({"type":"user","cwd":sub,"turnOrigin":"human","message":{"content":[
            {"type":"image","text":"HIDDEN"},{"type":"text","text":"한글 <system-reminder>HIDDEN</system-reminder>"},
            {"type":"text","text":"API_KEY=fixtureonly <pasted_content_1>HIDDEN</pasted_content_1>"}]}}),
        json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"HIDDEN"},
            {"type":"tool_use","name":"Bash","input":{"command":"HIDDEN"}},
            {"type":"text","text":"설명 -----BEGIN PRIVATE KEY-----"}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","content":"HIDDEN"},
            {"type":"tool_result","is_error":true,"content":[{"type":"text","text":"SYNTHETIC_PEM_BODY"}]}]}}),
        json!({"type":"user","turnOrigin":"human","message":{"content":"-----END PRIVATE KEY----- 계속"}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":"합성 오류"}]}}),
    ];
    check(
        "filtered blocks",
        &rows.map(|v| v.to_string()).join("\n"),
        true,
    )?;
    let long = (0..24)
        .map(|i| human(&sub, &format!("{i:02}{}", "가".repeat(2_100))))
        .collect::<Vec<_>>()
        .join("\n");
    check("Unicode tail", &long, true)?;
    assert_eq!(
        extract::extract(&long)
            .context("long session")?
            .transcript
            .chars()
            .count(),
        30_000
    );

    let claude = root.join("claude");
    let index = claude.join("projects");
    let bucket = index.join("합성");
    fs::create_dir_all(&bucket)?;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for i in 0..16u64 {
        let log = match i {
            0 => human(&outside, "미등록"),
            2 => "{".to_owned(),
            7 => no_cwd.to_owned(),
            _ => human(if i % 2 == 0 { &sub } else { &b }, &format!("배치 {i}")),
        };
        let mut file = fs::File::create_new(bucket.join(format!("{i:02}.jsonl")))?;
        file.write_all(log.as_bytes())?;
        file.set_modified(now - QUIET - Duration::from_secs(i))?;
    }
    let ordered = recent_logs(&claude, now)?;
    let expected = ordered
        .iter()
        .map(|p| oracle(p, &projects).map(|s| s.map(|s| (p.clone(), s))))
        .filter_map(Result::transpose)
        .take(MAX_SESSIONS)
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(expected.len(), 10);
    assert_eq!(expected.last().context("tenth")?.0, bucket.join("12.jsonl"));

    let scan = Command::new(BLOOD)
        .arg("--scan")
        .arg(&index)
        .arg(
            now.duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos()
                .to_string(),
        )
        .output()?;
    assert!(scan.status.success());
    let bytes = scan
        .stdout
        .strip_suffix(&[0])
        .context("missing final NUL")?;
    let paths: Vec<_> = bytes
        .split(|b| *b == 0)
        .map(|s| PathBuf::from(OsStr::from_bytes(s)))
        .collect();
    assert_eq!(paths, ordered);
    let mut actual = Vec::new();
    for p in paths {
        if let Some(text) = blood(&p, &roots)? {
            actual.push((p, text));
            if actual.len() == MAX_SESSIONS {
                break;
            }
        }
    }
    assert_eq!(actual, expected);
    Ok(())
}
