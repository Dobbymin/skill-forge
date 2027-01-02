"""Independent authored provider-route plan tests, without actual provider use."""
from pathlib import Path
import os
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit("provider route checks require assertions enabled")
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parents[1]
NAMES = (
    "provider route Claude fixed label order",
    "provider route Codex fixed label order",
    "provider route Antigravity supplied labels only",
    "provider route independent supplied scope and budget facts",
    "provider route paid label needs separate explicit request",
    "provider route shared bridge busy label",
    "provider route unresolved attempt never plans automatic fallback",
    "provider route cross review label distinction only",
    "provider route fixed payload and scope labels",
    "provider route conflicting candidate and stable repeated plan",
    "provider route lower priority ambiguity precedes selection",
    "provider route static eligibility precedes candidate hold",
)
LISTED = "ok listed=12 picked=12 executed=0 passed=0 failed=0 skipped=0 refused=0"
PASSED = "ok listed=0 picked=12 executed=12 passed=12 failed=0 skipped=0 refused=0"


def invoke(args, cwd, env, timeout):
    result = subprocess.run(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=timeout)
    output = result.stdout.decode("utf-8") + result.stderr.decode("utf-8")
    print(output, end="" if output.endswith("\n") else "\n", flush=True)
    if result.returncode != 0:
        raise AssertionError(f"independent provider plan command exited {result.returncode}")
    return output


def check():
    found = shutil.which("blood")
    if found is None:
        raise RuntimeError("installed Blood 0.0.30 required; no install performed")
    blood = str(Path(found).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="forge-provider-plan-", dir="/tmp") as name:
        root = Path(name).resolve(strict=True)
        st = root.lstat()
        assert root.parent == Path("/tmp").resolve(strict=True)
        assert stat.S_ISDIR(st.st_mode) and stat.S_IMODE(st.st_mode) == 0o700 and st.st_uid == os.getuid()
        package, home, temp, store = (root / part for part in ("package", "home", "tmp", "blood-db"))
        for directory in (package, home, temp, store):
            directory.mkdir(mode=0o700)
        for filename, dest in (("provider_route.blood.in", "planner.blood"),
                               ("provider_route_tests.blood.in", "main.blood")):
            shutil.copyfile(REPO / "blood" / "m6" / filename, package / dest)
        (package / "package.blood").write_text(
            'Package {\n    name: "skillforge_provider"\n    version: "0.1.0"\n'
            '    entry: "skillforge_provider.main"\n    deps: []\n}\n', encoding="utf-8")
        (package / "package.lock").write_text("Lock { deps: [] }\n", encoding="utf-8")
        env = {"HOME": str(home), "TMPDIR": str(temp), "PATH": os.defpath,
               "BLOOD_NO_VERDICT_CACHE": "1"}
        version = invoke([blood, "--version"], package, env, 10)
        assert version.split()[:2] == ["blood", "0.0.30"], "Blood 0.0.30 required"
        command = [blood, "--db", str(store), "test", "--frozen", "--offline"]
        listed = invoke(command + ["--list"], package, env, 120)
        assert all(test in listed for test in NAMES), "missing authored provider route test"
        assert listed.splitlines().count(LISTED) == 1, "expected twelve authored selections"
        output = invoke(command + ["--engine", "vm"], package, env, 180)
        assert output.splitlines().count(PASSED) == 1, "expected twelve measured tests"
    assert not Path(name).exists(), "private temporary package cleanup failed"
    print("Provider route plan: 12 focused synthetic tests; private package cleaned")


if __name__ == "__main__":
    if len(sys.argv) != 1:
        raise SystemExit("test-provider-route takes no arguments")
    check()
