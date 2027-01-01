"""Blood 0.0.30 -> Rust test bridge -> real call/bounded -> synthetic claude.
Tests owned, ordinary descendants, not daemon escape or a native Blood supervisor.
"""
import fcntl
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time

DRIVER = '''namespace runnerprobe

pub fn main() -> u8 {
    provide { std.sys.Host } {
        let a = std.os.args()
        if a.len() != 3 { return 2 }
        let home = a[1].clone()
        let mode = a[2].clone()
        let cmd = std.sys.argv_command([a[0].clone(), "--exact", "runner::tests::blood_runner_contract", "--ignored"])
        cmd.env = .Some(["HOME=${home}", "TMPDIR=${home}", "PATH=${home}/bin", "M0_RUNNER_CASE=${mode}"])
        let ran: Option<std.sys.Output> = try std.sys.Process.run(cmd)
        let .Some(_) = ran else { return 2 }
        let status: Option<str> = try std.sys.Fs.read_text("${home}/status")
        let .Some(value) = status else { return 2 }
        if value == "ok" { return 0 }
        if value == "error" { return 3 }
        2
    }
}
'''


def wait_for_stop():
    # Even if the supervisor regresses, no fixture outlives this deadline.
    until = time.monotonic() + 40
    while Path("live").exists() and time.monotonic() < until:
        time.sleep(0.04)


def model(mode):
    if mode == "echo":
        sys.stdout.buffer.write(sys.stdin.buffer.read())
    elif mode == "fail":
        sys.stdout.write("must not be accepted")
        return 17
    elif mode.startswith(("out", "err")):
        stdout = mode.startswith("out")
        n = (256 if stdout else 64) * 1024 + int(mode.endswith("+"))
        (sys.stdout if stdout else sys.stderr).buffer.write(b"x" * n)
    elif mode == "unread":
        Path("ready").touch()
        wait_for_stop()  # Never read stdin.
    elif mode in ("tree-ok", "tree-timeout"):
        # Only the ordinary descendant holds this lock after the fake CLI exits.
        with open("lease", "xb") as lease:
            fcntl.flock(lease, fcntl.LOCK_EX)
            if os.fork() == 0:
                try:
                    wait_for_stop()
                finally:
                    os._exit(0)
        Path("ready").touch()
        if mode == "tree-timeout":
            wait_for_stop()
        sys.stdout.write("done")
    else:
        raise ValueError(mode)
    return 0


def check_dead(path):
    # A shared open-file description survives fork, but not the holder's death.
    deadline = time.monotonic() + 1
    with path.open("rb") as fd:
        while True:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise AssertionError("ordinary descendant survived")
                time.sleep(0.02)


def check(bridge):
    with tempfile.TemporaryDirectory(prefix="forge-runner-") as raw:
        root = Path(raw).resolve()
        pkg = root / "runnerprobe"
        pkg.mkdir()
        (pkg / "package.blood").write_text(
            'Package {\n name: "runnerprobe"\n version: "0.1.0"\n entry: "runnerprobe.main"\n deps: []\n}\n'
        )
        (pkg / "package.lock").write_text("Lock {\n deps: []\n}\n")
        (pkg / "main.blood").write_text(DRIVER)
        subprocess.run(["blood", "build", "--frozen"], cwd=pkg, check=True, timeout=120)
        echo = b"synthetic\x00\xff\n"
        cases = [
            ("echo", echo, "ok", echo), ("fail", b"", "error", b"claude failed"),
            ("out", b"", "ok", b"x" * (256 * 1024)),
            ("out+", b"", "error", b"CLI output exceeded limit"),
            ("err", b"", "ok", b""), ("err+", b"", "error", b"CLI diagnostic exceeded limit"),
            ("unread", b"s" * (1024 * 1024), "error", b"CLI timed out"),
            ("tree-ok", b"", "ok", b"done"), ("tree-timeout", b"", "error", b"CLI timed out"),
        ]
        for mode, data, kind, want in cases:
            home = root / mode
            (home / "bin").mkdir(parents=True)
            cli = home / "bin" / "claude"
            py, src = map(shlex.quote, (sys.executable, str(Path(__file__).resolve())))
            cli.write_text(f'#!/bin/sh\nexec {py} -I {src} --fake "$@"\n')
            cli.chmod(0o700)
            (home / "input").write_bytes(data)
            live = home / "live"
            live.touch()
            try:
                result = subprocess.run([pkg / "runnerprobe", bridge, home, mode], cwd=home,
                                        env={"HOME": str(home), "TMPDIR": str(home), "PATH": str(home / "bin")},
                                        stdin=subprocess.DEVNULL, timeout=10, check=False)
                if result.returncode != (0 if kind == "ok" else 3):
                    raise AssertionError(f"{mode}: Blood exit {result.returncode}")
                receipt = home / "receipt"  # Missing receipt also catches a zero-test harness run.
                if not receipt.exists() or receipt.read_bytes() != want:
                    raise AssertionError(f"{mode}: expected {kind} ({len(want)} bytes)")
                if mode in ("unread", "tree-ok", "tree-timeout") and not (home / "ready").is_file():
                    raise AssertionError(f"{mode}: fixture never became ready")
                if mode.startswith("tree-"):
                    check_dead(home / "lease")
            finally:
                live.unlink()


if __name__ == "__main__":
    if sys.argv[1] == "--fake":
        sys.exit(model(sys.argv[2]))
    check(str(Path(sys.argv[1]).resolve()))
