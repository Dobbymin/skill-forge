#!/usr/bin/env python3
"""Isolated M0 crash-recovery and Rust directory-lock interoperability tests."""
import contextlib
import os
from pathlib import Path
import resource
import selectors
import signal
import subprocess as sp
import tempfile
import time

BLOOD = Path(__file__).resolve().parents[1] / "blood" / "skillforge"
TMP = Path("/tmp").resolve()
BEFORE = b"m0-before\n"
AFTER = b"m0-after\n"
REDO = b"M0-REDO/1\nbefore=m0-before\nafter=m0-after\n"
TIMEOUT = 8

RUST = r'''
use std::{env, fs::File, io::{self, Read, Write}, process::ExitCode};

fn main() -> io::Result<ExitCode> {
    let f = File::open(".")?;
    if env::args().nth(1).as_deref() == Some("hold") {
        f.lock()?;
        let mut out = io::stdout().lock();
        out.write_all(b"READY\n")?;
        out.flush()?;
        let mut byte = [0; 1];
        let _ = io::stdin().read(&mut byte)?;
    } else {
        match f.try_lock() {
            Ok(()) => (),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(4.into()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(ExitCode::SUCCESS)
}
'''


def require(ok, message):
    if not ok:
        raise AssertionError(message)


@contextlib.contextmanager
def fixture():
    with tempfile.TemporaryDirectory(prefix="skillforge-m0-", dir=TMP) as name:
        d = Path(name)
        st = d.stat()
        (d / "m0.marker").write_bytes(
            f"skillforge-recovery-m0:{st.st_dev}:{st.st_ino}\n".encode()
        )
        (d / "m0.body").write_bytes(BEFORE)
        yield d


def probe(d, phase="run"):
    return [BLOOD, "--m0-recovery", d, phase]


def run(d, args, expected=0, **kwargs):
    result = sp.run(args, cwd=d, stdin=sp.DEVNULL, capture_output=True,
                    timeout=TIMEOUT, **kwargs)
    require(result.returncode == expected, f"{args}: exit={result.returncode}, stderr={result.stderr!r}")
    return result


@contextlib.contextmanager
def holding(d, args):
    child = sp.Popen(args, cwd=d, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE)
    try:
        with selectors.DefaultSelector() as selector:
            selector.register(child.stdout, selectors.EVENT_READ)
            deadline = time.monotonic() + TIMEOUT
            received = b""
            while received != b"READY\n":
                require(selector.select(max(0, deadline - time.monotonic())), "READY timed out")
                chunk = os.read(child.stdout.fileno(), 6 - len(received))
                require(chunk and b"READY\n".startswith(received + chunk),
                        f"unexpected READY {received + chunk!r}")
                received += chunk
        yield child
    finally:
        if child.poll() is None:
            child.kill()
        child.communicate(timeout=TIMEOUT)


def kill(child):
    child.kill()
    require(child.wait(timeout=TIMEOUT) == -signal.SIGKILL, "expected SIGKILL")


def snapshot(d):
    return {p.name: p.read_bytes() for p in d.iterdir()}


def contend(helper):
    with fixture() as d:
        initial = snapshot(d)
        with holding(d, [helper, "hold"]):
            run(d, probe(d), 4)
            require(snapshot(d) == initial, "Blood wrote while Rust held the lock")
        with holding(d, probe(d, "hold")) as child:
            run(d, [helper, "try"], 4)
            kill(child)
            run(d, [helper, "try"])
        require(snapshot(d) == initial, "lock-only probe modified fixture")


def crash(phase, wanted):
    with fixture() as d:
        body, redo = d / "m0.body", d / "m0.redo"
        with holding(d, probe(d, phase)) as child:
            require(body.read_bytes() == wanted and redo.read_bytes() == REDO, phase)
            kill(child)
        run(d, probe(d))
        require(body.read_bytes() == AFTER and not redo.exists(), "replay failed")
        stable = snapshot(d), body.stat().st_ino, body.stat().st_mtime_ns
        run(d, probe(d))
        require(stable == (snapshot(d), body.stat().st_ino, body.stat().st_mtime_ns),
                "completed replay rewrote body")


def invalid():
    for name in ("m0.marker", "m0.body", "m0.redo"):
        for damaged, expected in ((b"manual change\n", 3), (b"\xff", 1)):
            with fixture() as d:
                (d / "m0.redo").write_bytes(REDO)
                (d / name).write_bytes(damaged)
                initial = snapshot(d)
                run(d, probe(d), expected)
                require(snapshot(d) == initial, f"overwrote {name}")
        with fixture() as d, tempfile.TemporaryDirectory(dir=TMP) as other:
            (d / "m0.redo").write_bytes(REDO)
            f = d / name
            target = Path(other) / "synthetic"
            initial = snapshot(d)
            target.write_bytes(initial[name])
            f.unlink()
            f.symlink_to(target)
            run(d, probe(d), 3)
            require(f.is_symlink() and target.read_bytes() == initial[name], f"followed {name}")
            require(snapshot(d) == initial, "discarded or modified evidence")
    with fixture() as d:
        initial = snapshot(d)
        d.chmod(0o755)
        try:
            run(d, probe(d), 3)
            require(snapshot(d) == initial, "non-private directory modified")
        finally:
            d.chmod(0o700)


def limit_child():
    signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
    resource.setrlimit(resource.RLIMIT_FSIZE, (0, 0))


def io_failure():
    # Child-local EFBIG models a failed write without filling the disk.
    for pending in (False, True):
        with fixture() as d:
            if pending:
                (d / "m0.redo").write_bytes(REDO)
            initial = snapshot(d)
            result = run(d, probe(d), 1, preexec_fn=limit_child)
            require(b"std.sys.IoError" in result.stderr, f"not a write error: {result.stderr!r}")
            require(snapshot(d) == initial, "failed durable write changed fixture")
            run(d, probe(d))
            require((d / "m0.body").read_bytes() == AFTER and not (d / "m0.redo").exists(),
                    "retry failed")


def main():
    with tempfile.TemporaryDirectory(prefix="forge-lock-helper-", dir=TMP) as work:
        helper = Path(work) / "lock-helper"
        sp.run(["rustc", "--edition=2021", "-", "-o", helper], cwd=work,
               input=RUST.encode(), timeout=60, check=True)
        contend(helper)
    crash("journal", BEFORE)
    crash("body", AFTER)
    invalid()
    io_failure()


if __name__ == "__main__":
    main()
