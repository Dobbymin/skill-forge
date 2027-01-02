"""Isolated authored status-plan checks, not a receipt, transport or store test."""
from pathlib import Path
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit("receipt plan checks require assertions enabled")
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parents[1]
NAMES = (
    "receipt transient ordinary candidate",
    "receipt retry exhausted and zero cap",
    "receipt lowered and global cap",
    "receipt missing retry inputs",
    "receipt budget not eligible",
    "receipt uncertain transient not candidate",
    "receipt user action and rejection",
    "receipt unknown confirmation needed and pending",
    "receipt confirmed not sent review only",
    "receipt confirmed received local proposal",
    "receipt confirmed terminal observations",
    "receipt unstored needs verification",
    "receipt repeated inactive plans",
    "receipt unknown lifecycle pending",
)
SUMMARY = r"listed=\d+ picked=\d+ executed=\d+ passed=\d+ failed=\d+ skipped=\d+ refused=\d+"


def invoke(args, root, env, timeout):
    result = subprocess.run(args, cwd=root, env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=timeout)
    output = result.stdout.decode("utf-8") + result.stderr.decode("utf-8")
    print(output, end="" if output.endswith("\n") else "\n", flush=True)
    assert result.returncode == 0, f"independent status-plan command exited {result.returncode}"
    return output


def summary(output, expected):
    assert re.findall(SUMMARY, output) == [expected], "unexpected focused-test summary"


def check():
    blood = shutil.which("blood")
    if blood is None:
        raise RuntimeError("installed Blood 0.0.30 required; no install performed")
    blood = str(Path(blood).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="forge-receipt-plan-", dir="/tmp") as name:
        root = Path(name).resolve(strict=True)
        st = root.lstat()
        assert root.parent == Path("/tmp").resolve(strict=True)
        assert stat.S_ISDIR(st.st_mode) and stat.S_IMODE(st.st_mode) == 0o700 and st.st_uid == os.getuid()
        package = root / "package"
        package.mkdir(mode=0o700)
        for filename, dest in (("receipt_plan.blood.in", "planner.blood"),
                               ("receipt_plan_tests.blood.in", "main.blood")):
            shutil.copyfile(REPO / "blood" / "m6" / filename, package / dest)
        (package / "package.blood").write_text(
            'Package {\n    name: "skillforge_receipt_preview"\n    version: "0.1.0"\n'
            '    entry: "skillforge_receipt_preview.main"\n    deps: []\n}\n', encoding="utf-8")
        (package / "package.lock").write_text("Lock {\n  deps: []\n}\n", encoding="utf-8")
        store = root / "blood-cache"
        store.mkdir(mode=0o700)
        env = {"HOME": str(root), "TMPDIR": str(root), "PATH": os.defpath,
               "BLOOD_NO_VERDICT_CACHE": "1"}
        version = invoke([blood, "--version"], package, env, 10)
        assert version.split()[:2] == ["blood", "0.0.30"], "Blood 0.0.30 required"
        command = [blood, "--db", str(store), "--frozen", "test", "--offline"]
        listed = invoke(command + ["--list"], package, env, 120)
        found = re.findall(r"^skillforge_receipt_preview\.(.+) \(depth 0, Direct\)$", listed, re.MULTILINE)
        assert sorted(found) == sorted(NAMES), "unexpected authored status-plan test names"
        count = len(NAMES)
        summary(listed, f"listed={count} picked={count} executed=0 passed=0 failed=0 skipped=0 refused=0")
        output = invoke(command + ["--engine", "vm"], package, env, 180)
        summary(output, f"listed=0 picked={count} executed={count} passed={count} failed=0 skipped=0 refused=0")
    assert not Path(name).exists(), "private temporary package cleanup failed"
    print(f"Receipt lifecycle plan: {count} focused synthetic tests; private package cleaned")


if __name__ == "__main__":
    if len(sys.argv) != 1:
        raise SystemExit("test-receipt-plan-preview takes no arguments")
    check()
