"""Isolated authored-metadata Wiki plan tests; no actual Wiki or database access."""
from pathlib import Path
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit("wiki plan checks require assertions enabled")
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parents[1]
NAMES = (
    "wiki plan unchanged repeat",
    "wiki plan changed stamp or size needs hash",
    "wiki plan same content metadata refresh",
    "wiki plan changed content only authored dependents",
    "wiki plan periodic check same metadata",
    "wiki plan new source requires supplied digest",
    "wiki plan confirmed missing only proposes removal",
    "wiki plan incomplete or unknown keeps last good",
    "wiki plan supplied eligibility precedence",
    "wiki plan supplied digest used even outside periodic check",
)


def invoke(args, root, env, timeout):
    result = subprocess.run(args, cwd=root, env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=timeout)
    output = result.stdout.decode("utf-8") + result.stderr.decode("utf-8")
    print(output, end="" if output.endswith("\n") else "\n", flush=True)
    if result.returncode != 0:
        raise AssertionError(f"independent Wiki plan command exited {result.returncode}")
    return output


def check():
    blood = shutil.which("blood")
    if blood is None:
        raise RuntimeError("installed Blood 0.0.30 required; no install performed")
    blood = str(Path(blood).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="forge-wiki-plan-", dir="/tmp") as name:
        root = Path(name).resolve(strict=True)
        st = root.lstat()
        assert root.parent == Path("/tmp").resolve(strict=True)
        assert stat.S_ISDIR(st.st_mode) and stat.S_IMODE(st.st_mode) == 0o700 and st.st_uid == os.getuid()
        package = root / "package"
        package.mkdir(mode=0o700)
        for filename, dest in (("wiki_plan.blood.in", "planner.blood"),
                               ("wiki_plan_tests.blood.in", "main.blood")):
            shutil.copyfile(REPO / "blood" / "m4" / filename, package / dest)
        (package / "package.blood").write_text(
            'Package {\n    name: "skillforge_wiki"\n    version: "0.1.0"\n'
            '    entry: "skillforge_wiki.main"\n    deps: []\n}\n', encoding="utf-8")
        store = root / "blood-db"
        store.mkdir(mode=0o700)
        env = {"HOME": str(root), "TMPDIR": str(root), "PATH": os.defpath,
               "BLOOD_NO_VERDICT_CACHE": "1"}
        version = invoke([blood, "--version"], package, env, 10)
        assert version.split()[:2] == ["blood", "0.0.30"], "Blood 0.0.30 required"
        command = [blood, "--db", str(store), "test", "--offline"]
        listed = invoke(command + ["--list"], package, env, 120)
        assert all(test in listed for test in NAMES), "missing authored Wiki plan test"
        assert re.search(r"listed=10 picked=10 executed=0 passed=0 failed=0 skipped=0 refused=0", listed)
        output = invoke(command + ["--engine", "vm"], package, env, 180)
        assert re.search(r"listed=0 picked=10 executed=10 passed=10 failed=0 skipped=0 refused=0", output), "expected ten measured tests"
    assert not Path(name).exists(), "private temporary package cleanup failed"
    print("Wiki metadata plan: 10 focused synthetic tests; private package cleaned")


if __name__ == "__main__":
    if len(sys.argv) != 1:
        raise SystemExit("test-wiki-plan takes no arguments")
    check()
