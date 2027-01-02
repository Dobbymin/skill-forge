"""Actual CLI smoke test using only a disposable synthetic HOME."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def main():
    rust, blood = (Path(p).resolve(strict=True) for p in sys.argv[1:])
    with tempfile.TemporaryDirectory(prefix="forge-verify-") as tmp:
        root = Path(tmp).resolve()
        logs = root / "claude" / "projects" / "bucket"
        logs.mkdir(parents=True)
        env = {
            "PATH": os.defpath,
            "HOME": str(root),
            "SKILL_FORGE_HOME": str(root / "forge"),
            "CLAUDE_CONFIG_DIR": str(root / "claude"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_TERMINAL_PROMPT": "0",
        }

        def run(args, cwd=root, input=None, expected=0):
            result = subprocess.run(
                args, cwd=cwd, env=env, input=input, capture_output=True,
                timeout=30, check=False,
            )
            check(result.returncode == expected, f"unexpected exit {result.returncode}")
            return result.stdout

        def repository(name):
            p = root / name
            p.mkdir()
            run(["git", "init", "-q"], p)
            run(["git", "-c", "user.name=Fixture", "-c",
                 "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false",
                 "commit", "--allow-empty", "-qm", "fixture"], p)
            return p

        def turn(cwd, text):
            return json.dumps({"type": "user", "turnOrigin": "human",
                               "cwd": str(cwd), "message": {"content": text}},
                              ensure_ascii=False).encode()

        def log(name, *turns):
            path = logs / (name + ".jsonl")
            path.write_bytes(b"\n".join(turns))
            age = time.time() - 25000
            os.utime(path, (age, age))

        project = repository("registered repo")
        other = repository("unregistered")
        marker = "합성 등록 프로젝트 확인"
        secret = "sk-" + "A" * 24
        good = turn(project, marker + " " + secret)
        bad = turn(other, "OUTSIDE_MARKER")
        log("a", good)
        log("b", bad)
        log("c", turn(project, "MIXED_MARKER"), bad)
        run([rust, "init"], project)
        registered = root / "forge" / "projects"
        check(len(list(registered.iterdir())) == 1, "registered project count mismatch")
        run([rust, "list"], project)
        shown = run([rust, "run", "--show-input"], project).decode()
        check(marker in shown and "[TOKEN]" in shown, "Rust registered session/mask mismatch")
        check(all(s not in shown for s in (secret, "OUTSIDE_MARKER", "MIXED_MARKER")),
              "Rust scope or redaction mismatch")
        check(not list(registered.rglob("state.json")), "preview wrote state")
        print("Rust init/list/show-input: 등록 1, 격리·마스킹·상태 보존 확인")

        transcript = run([blood, "--session", project], input=good).decode()
        check(transcript == "USER: " + marker + " [TOKEN]", "Blood transcript mismatch")
        check(run([blood, "--session", project], input=bad, expected=3) == b"",
              "Blood rejected session produced output")
        masked = run([blood, "--mask"], input=(str(root) + "/x " + secret).encode())
        check(masked == b"~/x [TOKEN]", "Blood mask mismatch")
        print("Blood session/mask: 정상 바이트·미등록 거절·HOME 마스킹 확인")


if __name__ == "__main__":
    main()
