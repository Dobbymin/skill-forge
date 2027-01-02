"""Local synthetic regression for the project review and verify locks."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
GATE = ROOT / "scripts/railcat-review-gate.py"
VERIFY = ROOT / ".claude/skills/verify/verify.sh"
HEAD = "a" * 40


def marker(sha, role, family, model, effort, verdict="PASS"):
    return f"<!-- sf-review sha={sha} role={role} family={family} model={model} effort={effort} verdict={verdict} -->"


class ReviewGate(unittest.TestCase):
    def test_current_distinct_reviews(self):
        gpt = marker(HEAD, "cross", "gpt", "gpt-6.2-astra", "ultra")
        gemini = marker(HEAD, "cross", "gemini", "gemini-4-neon-high", "high")
        own = marker(HEAD, "self", "local", "self", "none")
        for lines, expected in [
            ([gpt, gemini, own], 0), ([gpt, own], 1),
            ([gpt, gpt, own], 1), ([gpt, gemini], 1),
            ([gpt, gemini.replace(HEAD, "b" * 40), own], 1),
            ([gpt, gemini.replace("PASS", "BLOCK"), own], 1),
            ([gpt, gemini, own, own], 1),
            ([gpt, gemini, own, "  " + gemini.replace("PASS", "BLOCK")], 1),
            ([gpt, gemini, own, "- " + gemini.replace("PASS", "BLOCK")], 1),
        ]:
            result = subprocess.run(
                [sys.executable, "-B", GATE, HEAD, "fix/99-fixture", "99"], input=json.dumps({
                    "headRefOid": HEAD, "baseRefName": "main", "state": "OPEN",
                    "number": 99, "headRefName": "fix/99-fixture",
                    "body": "\n".join(lines),
                }).encode(), capture_output=True, timeout=10,
            )
            self.assertEqual(result.returncode, expected, result.stderr)


class FinalMergeGate(unittest.TestCase):
    def test_changed_evidence_while_waiting(self):
        import shutil
        with tempfile.TemporaryDirectory(prefix="sf-merge-test-") as tmp:
            cwd = Path(tmp)
            base_env = {"HOME": tmp, "PATH": os.environ["PATH"],
                        "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull}
            def git(*args):
                return subprocess.run(["git", *args], cwd=cwd, env=base_env,
                                      check=True, capture_output=True, timeout=10).stdout.decode().strip()
            git("init", "-q")
            git("-c", "user.name=Fixture", "-c", "user.email=x@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", "fixture")
            git("switch", "-c", "fix/99-fixture")
            head = git("rev-parse", "HEAD")
            scripts = cwd / "scripts"
            scripts.mkdir()
            shutil.copyfile(ROOT / "scripts/railcat-merge.sh", scripts / "railcat-merge.sh")
            shutil.copyfile(GATE, scripts / GATE.name)
            fake = cwd / "fake"
            fake.mkdir()
            upstream = cwd / "railcat" / "scripts"
            upstream.mkdir(parents=True)
            (upstream / "pr.sh").write_text(
                '#!/usr/bin/env bash\nset -e\npr=$2\nhead=$(git rev-parse HEAD)\n'
                'if [ "$FAKE_MERGED" = yes ]; then printf "cleanup" > "$FAKE_STATE.cleanup"; else\n'
                'gh pr merge "$pr" --squash --match-head-commit "$head"\nfi\n')
            (fake / "gh").write_text(
                '#!/usr/bin/env python3\nimport os,sys,pathlib\n'
                'p=pathlib.Path(os.environ["FAKE_STATE"])\n'
                'if sys.argv[1:3] == ["pr","view"]:\n'
                '    n=int(p.read_text()) if p.exists() else 0\n'
                '    p.write_text(str(n+1))\n'
                '    print(os.environ["FIRST" if n == 0 else "FINAL"])\n'
                'elif sys.argv[1:3] == ["pr","merge"]:\n'
                '    p.with_suffix(".merged").write_text("merged")\n'
                'else: sys.exit(2)\n')
            (fake / "gh").chmod(0o700)
            gpt = marker(head, "cross", "gpt", "gpt-6.2-astra", "ultra")
            gemini = marker(head, "cross", "gemini", "gemini-4-neon-high", "high")
            own = marker(head, "self", "local", "self", "none")
            def pr(lines):
                return json.dumps({"headRefOid": head, "baseRefName": "main",
                                   "number": 99, "headRefName": "fix/99-fixture",
                                   "state": "OPEN", "body": "\n".join(lines)})
            for i, (lines, success) in enumerate((
                ([gpt, gemini, own], True),
                ([gpt, own], False),
                ([gpt, gemini.replace("PASS", "BLOCK"), own], False),
            )):
                state = cwd / f"state-{i}"
                env = dict(base_env, PATH=str(fake) + os.pathsep + base_env["PATH"],
                           RAILCAT_GITHUB_DIR=str(upstream.parent), FAKE_STATE=str(state),
                           FIRST=pr([gpt, gemini, own]), FINAL=pr(lines), FAKE_MERGED="no")
                result = subprocess.run(["bash", scripts / "railcat-merge.sh", "99"],
                                        cwd=cwd, env=env, capture_output=True, timeout=15)
                self.assertEqual(result.returncode == 0, success, result.stderr)
                self.assertEqual(state.with_suffix(".merged").exists(), success)
                self.assertEqual(state.read_text(), "2")
            # A confirmed same-PR merge may resume Railcat cleanup only; all actual
            # merge invocations are still subject to the OPEN evidence gate.
            for i, (overrides, success) in enumerate((
                ({"state": "MERGED"}, True),
                ({"state": "CLOSED"}, False),
                ({"state": "MERGED", "headRefOid": "b" * 40}, False),
                ({"state": "MERGED", "headRefName": "other"}, False),
                ({"state": "MERGED", "number": 100}, False),
            )):
                state = cwd / f"cleanup-{i}"
                initial = json.loads(pr([]))
                initial.update(overrides)
                env = dict(base_env, PATH=str(fake) + os.pathsep + base_env["PATH"],
                           RAILCAT_GITHUB_DIR=str(upstream.parent), FAKE_STATE=str(state),
                           FIRST=json.dumps(initial), FINAL=json.dumps(initial), FAKE_MERGED="yes")
                result = subprocess.run(["bash", scripts / "railcat-merge.sh", "99"],
                                        cwd=cwd, env=env, capture_output=True, timeout=15)
                self.assertEqual(result.returncode == 0, success, result.stderr)
                self.assertEqual(Path(str(state) + ".cleanup").exists(), success)
                self.assertFalse(state.with_suffix(".merged").exists())



class VerifyLock(unittest.TestCase):
    def test_same_checkout_and_late_end(self):
        with tempfile.TemporaryDirectory(prefix="sf-verify-test-") as tmp:
            cwd = Path(tmp)
            env = dict(os.environ, HOME=tmp, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
            for key in list(env):
                if key.startswith("GIT_") and key not in ("GIT_CONFIG_NOSYSTEM", "GIT_CONFIG_GLOBAL"):
                    env.pop(key)
            def git(*args):
                return subprocess.run(["git", *args], cwd=cwd, env=env, check=True,
                                      capture_output=True, timeout=10).stdout.decode().strip()
            def verify(run_id, *args, lease="1200"):
                return subprocess.run(["bash", VERIFY, *args], cwd=cwd,
                                      env=dict(env, RAILCAT_VERIFY_RUN_ID=run_id, RAILCAT_VERIFY_LEASE=lease),
                                      capture_output=True, timeout=10)
            git("init", "-q")
            git("-c", "user.name=Fixture", "-c", "user.email=x@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", "a")
            a = "run-a-1234567890123456"
            b = "run-b-1234567890123456"
            self.assertEqual(verify(a, "begin").returncode, 0)
            self.assertEqual(verify(b, "begin").returncode, 75)
            self.assertNotEqual(verify(b, "begin", lease="0").returncode, 0)
            # Simulate elapsed time in this test-only lock. A new caller's shorter
            # lease must not expire the current owner's still-valid lease.
            import time
            (cwd / ".git/railcat-verify/lock/renewed").write_text(str(int(time.time()) - 5))
            self.assertEqual(verify(b, "begin", lease="1").returncode, 75)
            git("-c", "user.name=Fixture", "-c", "user.email=x@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", "b")
            head = git("rev-parse", "HEAD")
            self.assertNotEqual(verify(a, "end", "통과").returncode, 0)
            self.assertNotEqual(verify(a, "begin").returncode, 0)
            self.assertEqual(verify(b, "begin").returncode, 0)
            self.assertNotEqual(verify(a, "end", "통과").returncode, 0)
            self.assertNotEqual(verify(b, "gate", head).returncode, 0)
            self.assertEqual(verify(b, "end", "통과").returncode, 0)
            self.assertEqual(verify(b, "gate", head).returncode, 0)


    def test_corrupt_index_never_passes_verification(self):
        with tempfile.TemporaryDirectory(prefix="sf-verify-index-") as tmp:
            cwd = Path(tmp)
            env = {"HOME": tmp, "PATH": os.environ["PATH"],
                   "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull}

            def git(*args):
                return subprocess.run(["git", *args], cwd=cwd, env=env,
                                      check=True, capture_output=True, timeout=10).stdout.decode().strip()

            def verify(*args):
                return subprocess.run(["bash", VERIFY, *args], cwd=cwd,
                                      env=dict(env, RAILCAT_VERIFY_RUN_ID="index-run-1234567890"),
                                      capture_output=True, timeout=10)

            git("init", "-q")
            (cwd / "tracked").write_text("original")
            git("add", "tracked")
            git("-c", "user.name=Fixture", "-c", "user.email=x@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "-qm", "fixture")
            head = git("rev-parse", "HEAD")
            index = cwd / ".git/index"
            saved = index.read_bytes()
            index.write_bytes(b"corrupt index")
            (cwd / "tracked").write_text("changed")
            self.assertNotEqual(verify("begin").returncode, 0)
            self.assertNotEqual(verify("skip", "fixture").returncode, 0)
            self.assertNotEqual(verify("gate", head).returncode, 0)
            index.write_bytes(saved)
            (cwd / "tracked").write_text("original")
            self.assertEqual(verify("begin").returncode, 0)
            index.write_bytes(b"corrupt index")
            (cwd / "tracked").write_text("changed")
            self.assertNotEqual(verify("end", "통과").returncode, 0)
            self.assertNotEqual(verify("gate", head).returncode, 0)
            index.write_bytes(saved)
            (cwd / "tracked").write_text("original")
            self.assertNotEqual(verify("gate", head).returncode, 0)


if __name__ == "__main__":
    unittest.main()
