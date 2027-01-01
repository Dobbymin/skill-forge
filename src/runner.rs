//! Bound the CLI's pipes, lifetime and owned process group on macOS and Linux.
use anyhow::{Result, bail, ensure};
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::{net::UnixStream, process::CommandExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(8);
const SHELL: &str = r#"
/bin/cat | "$@"
rc=$?
printf '%d\n' "$rc" >&0 || exit 1
kill -STOP "$$"
"#;

struct Group(Option<Child>);
impl Group {
    // Never reap the leader before signalling its group. Even a leader that died
    // unexpectedly still owns its PID until wait() collects it.
    fn finish(&mut self) -> Result<()> {
        let Some(mut leader) = self.0.take() else {
            return Ok(());
        };
        // kill(2), not the kill executable: cleanup must not need a spare PID.
        // The leader is our unreaped child and was started in its own group.
        unsafe extern "C" {
            fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
        }
        let id = i32::try_from(leader.id()).expect("POSIX child PID fits pid_t");
        // SAFETY: -id names only the process group we created and still own.
        let ok = unsafe { kill(-id, 9) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(3); // ESRCH: group already gone.
        if !ok {
            let _ = leader.kill();
        }
        leader
            .wait()
            .map_err(|_| anyhow::anyhow!("cannot reap CLI supervisor"))?;
        ensure!(ok, "cannot clean up CLI process group");
        Ok(())
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
fn pipe() -> Result<(UnixStream, Stdio)> {
    let (reader, child) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    Ok((reader, Stdio::from(OwnedFd::from(child))))
}
fn read(s: &mut UnixStream, buf: &mut [u8]) -> Result<Option<usize>> {
    match s.read(buf) {
        Ok(n) => Ok(Some(n)),
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(None),
        Err(_) => bail!("cannot read CLI pipe"),
    }
}
pub fn call(args: &[&str], input: &[u8], cwd: &Path) -> Result<Vec<u8>> {
    bounded(
        "claude",
        args,
        input,
        cwd,
        Duration::from_secs(120),
        256 * 1024,
        64 * 1024,
    )
}
fn bounded(
    exe: &str,
    args: &[&str],
    input: &[u8],
    cwd: &Path,
    timeout: Duration,
    out_limit: usize,
    err_limit: usize,
) -> Result<Vec<u8>> {
    crate::cancel::check()?;
    let (mut control, stdin) = pipe()?;
    let (mut stdout, out) = pipe()?;
    let (mut stderr, err) = pipe()?;
    let mut command = Command::new("/bin/sh");
    command.env_clear();
    for key in [
        "HOME",
        "PATH",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "USER",
        "LOGNAME",
        "__CF_USER_TEXT_ENCODING",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let leader = command
        .args(["-c", SHELL, "skill-forge", exe])
        .args(args)
        .process_group(0)
        .current_dir(cwd)
        .stdin(stdin)
        .stdout(out)
        .stderr(err)
        .spawn()
        .map_err(|_| anyhow::anyhow!("cannot start CLI supervisor"))?;
    // Command retains its configured sockets even after spawning. Drop our spare
    // child ends or successful subprocesses will never produce an EOF.
    drop(command);
    let mut group = Group(Some(leader));
    let start = Instant::now();
    let mut sent = 0;
    let mut input_closed = false;
    let mut code = Vec::with_capacity(4);
    let mut result = Vec::new();
    let mut err_count = 0;
    let mut out_eof = false;
    let mut err_eof = false;
    let mut finished = false;
    let mut buf = [0_u8; 8192];
    loop {
        crate::cancel::check()?;
        ensure!(start.elapsed() < timeout, "CLI timed out");
        let mut progress = false;
        if !finished && !input_closed {
            if sent < input.len() {
                match control.write(&input[sent..(sent + 8192).min(input.len())]) {
                    Ok(n) if n > 0 => {
                        sent += n;
                        progress = true;
                    }
                    Err(e)
                        if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                    _ => bail!("cannot send CLI input"),
                }
            }
            if sent == input.len() {
                control.shutdown(Shutdown::Write)?;
                input_closed = true;
            }
        }
        if !finished && let Some(n) = read(&mut control, &mut buf)? {
            ensure!(n > 0 && code.len() + n <= 4, "CLI supervisor failed");
            code.extend_from_slice(&buf[..n]);
            progress = true;
            if code.ends_with(b"\n") {
                group.finish()?;
                ensure!(code == b"0\n", "claude failed");
                ensure!(input_closed, "CLI did not receive complete input");
                finished = true;
            }
        }
        if !out_eof && let Some(n) = read(&mut stdout, &mut buf)? {
            ensure!(result.len() + n <= out_limit, "CLI output exceeded limit");
            out_eof = n == 0;
            progress = true;
            result.extend_from_slice(&buf[..n]);
        }
        if !err_eof && let Some(n) = read(&mut stderr, &mut buf)? {
            err_count += n;
            ensure!(err_count <= err_limit, "CLI diagnostic exceeded limit");
            err_eof = n == 0;
            progress = true;
        }
        if finished && out_eof && err_eof {
            return Ok(result);
        }
        if !progress {
            std::thread::sleep(TICK)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    // Blood starts this same test binary with a private HOME/PATH for each case.
    #[test]
    #[ignore = "requires the Blood 0.0.30 toolchain"]
    fn blood_runner_contract() -> Result<()> {
        let Ok(case) = std::env::var("M0_RUNNER_CASE") else {
            let status = Command::new("python3")
                .args(["-I", "scripts/test-blood-runner.py"])
                .arg(std::env::current_exe().unwrap())
                .status()
                .unwrap();
            assert!(status.success());
            return Ok(());
        };
        let dir = std::env::current_dir().unwrap();
        assert_eq!(std::env::var_os("HOME"), Some(dir.clone().into_os_string()));
        assert_eq!(
            std::env::var_os("PATH"),
            Some(dir.join("bin").into_os_string())
        );
        let (args, input) = ([case.as_str()], std::fs::read(dir.join("input")).unwrap());
        let result = match case.as_str() {
            "unread" | "tree-timeout" => bounded(
                "claude",
                &args,
                &input,
                &dir,
                Duration::from_secs(2),
                256 * 1024,
                64 * 1024,
            ),
            _ => call(&args, &input, &dir), // The production 120-second default.
        };
        let (status, bytes) = match result {
            Ok(out) => ("ok", out),
            Err(e) => ("error", e.to_string().into_bytes()),
        };
        std::fs::write(dir.join("receipt"), bytes)?;
        std::fs::write(dir.join("status"), status)?;
        Ok(())
    }

    #[test]
    fn bounds_every_stream_and_a_cli_that_never_reads_stdin() {
        let run = |script, input: &[u8], timeout| {
            bounded(
                "/bin/sh",
                &["-c", script],
                input,
                Path::new("."),
                timeout,
                64,
                64,
            )
        };
        let t = Duration::from_secs(3);
        assert_eq!(run("cat", b"hello", t).unwrap(), b"hello");
        assert!(
            run("yes x", b"", t)
                .unwrap_err()
                .to_string()
                .contains("output exceeded")
        );
        assert!(
            run("yes x >&2", b"", t)
                .unwrap_err()
                .to_string()
                .contains("diagnostic exceeded")
        );
        assert!(
            run(
                "sleep 20",
                &vec![1; 1024 * 1024],
                Duration::from_millis(250)
            )
            .unwrap_err()
            .to_string()
            .contains("timed out")
        );
    }
    #[test]
    fn cleans_ordinary_descendants_on_success_and_timeout() {
        let d = (0u32..)
            .find_map(|i| {
                let p =
                    std::env::temp_dir().join(format!("forge-group-{}-{i}", std::process::id()));
                match std::fs::create_dir(&p) {
                    Ok(()) => Some(p),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => None,
                    Err(e) => panic!("cannot create group fixture: {e}"),
                }
            })
            .unwrap();
        for (script, timeout, success) in [
            (
                "sleep 30 & echo $! > pid; echo done",
                Duration::from_secs(5),
                true,
            ),
            (
                "sleep 30 & echo $! > pid; wait",
                Duration::from_secs(2),
                false,
            ),
        ] {
            let out = bounded("/bin/sh", &["-c", script], b"", &d, timeout, 64, 64);
            assert_eq!(out.is_ok(), success, "{out:?}");
            let pid = std::fs::read_to_string(d.join("pid")).unwrap();
            let pid = pid.trim().parse::<u32>().unwrap().to_string();
            std::fs::remove_file(d.join("pid")).unwrap();
            let since = Instant::now();
            loop {
                let ps = Command::new("ps")
                    .args(["-o", "stat=", "-p", &pid])
                    .output()
                    .unwrap();
                let state = String::from_utf8(ps.stdout).unwrap();
                if state.trim().is_empty() || state.trim().starts_with('Z') {
                    break;
                }
                assert!(
                    since.elapsed() < Duration::from_secs(3),
                    "descendant still alive"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        std::fs::remove_dir(d).unwrap();
    }
}
