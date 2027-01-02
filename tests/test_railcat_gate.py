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
        ]:
            result = subprocess.run(
                [sys.executable, "-B", GATE, HEAD], input=json.dumps({
                    "headRefOid": HEAD, "baseRefName": "main", "state": "OPEN",
                    "body": "\n".join(lines),
                }).encode(), capture_output=True, timeout=10,
            )
            self.assertEqual(result.returncode, expected, result.stderr)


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
            def verify(run_id, *args):
                return subprocess.run(["bash", VERIFY, *args], cwd=cwd,
                                      env=dict(env, RAILCAT_VERIFY_RUN_ID=run_id),
                                      capture_output=True, timeout=10)
            git("init", "-q")
            git("-c", "user.name=Fixture", "-c", "user.email=x@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", "a")
            a = "run-a-1234567890123456"
            b = "run-b-1234567890123456"
            self.assertEqual(verify(a, "begin").returncode, 0)
            self.assertEqual(verify(b, "begin").returncode, 75)
            git("-c", "user.name=Fixture", "-c", "user.email=x@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", "b")
            head = git("rev-parse", "HEAD")
            self.assertNotEqual(verify(a, "end", "통과").returncode, 0)
            self.assertEqual(verify(b, "begin").returncode, 0)
            self.assertNotEqual(verify(a, "end", "통과").returncode, 0)
            self.assertNotEqual(verify(b, "gate", head).returncode, 0)
            self.assertEqual(verify(b, "end", "통과").returncode, 0)
            self.assertEqual(verify(b, "gate", head).returncode, 0)


if __name__ == "__main__":
    unittest.main()
