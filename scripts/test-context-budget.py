"""Standalone numeric synthetic budget preview; no inherited retrieval or DB tests."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit("context-budget checks require assertions enabled")
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parents[1]
EXPECTED = """context-budget-preview/1
boundary_4999	planned	4999	1	500,500,1000,2998	1@1,2@1,3@1,4@1
boundary_5000	planned	5000	1	500,500,1000,2999	1@1,2@1,3@1,4@1
boundary_5001	planned	4991	1	500,500,1000,2990	1@1,2@1,3@1,4@1
band_caps	planned	4653	3	450,400,900,2900	1@1,2@1,3@1,4@1
envelope_global_low	planned	4991	1	490,500,1000,3000	1@1,2@1,3@1,4@1
item_framing	planned	1	1	0,0,0,0	-
tie	planned	500	0	500,0,0,0	7@1,7@2
dedup_resume	planned	357	5	300,0,0,52	1@2,1@1,3@1
permuted	planned	357	5	300,0,0,52	1@2,1@1,3@1
missing_body	manual_pending	-	-	-	-
missing_frame	manual_pending	-	-	-	-
missing_envelope	manual_pending	-	-	-	-
conflicting_duplicate	pending	-	-	-	-
overflow	pending	-	-	-	-
overhead_only	planned	5000	5000	0,0,0,0	-
overhead_too_big	pending	-	-	-	-
empty	planned	0	0	0,0,0,0	-
retained_global_full	planned	501	1	500,0,0,0	-
retained_all_caps	planned	5000	0	500,500,1000,3000	-
retained_sum_excess	pending	-	-	-	-
retained_band_excess	pending	-	-	-	-
retained_unknown	manual_pending	-	-	-	-
retained_partial	planned	4901	1	500,500,1000,2900	1@1,2@1,3@1
retained_seen	planned	501	1	500,0,0,0	1@2
retained_shape	pending	-	-	-	-""".encode("ascii")


def check():
    blood = shutil.which("blood")
    assert blood is not None, "installed Blood required"
    with tempfile.TemporaryDirectory(prefix="forge-context-budget-", dir="/tmp") as name:
        root = Path(name).resolve(strict=True)
        st = root.lstat()
        assert root.parent == Path("/tmp").resolve(strict=True) and stat.S_ISDIR(st.st_mode)
        assert st.st_uid == os.getuid() and stat.S_IMODE(st.st_mode) == 0o700
        for src, dest in (("context_budget", "budget.blood"), ("context_budget_cases", "main.blood")):
            shutil.copyfile(REPO / "blood" / "m4" / (src + ".blood.in"), root / dest)
        # Dependency-free private package. No production manifest changes.
        (root / "package.blood").write_text(
            'Package { name: "skillforge_budget", version: "0.0.0", entry: "skillforge_budget.main", deps: [] }\n',
            encoding="utf-8",
        )
        (root / "package.lock").write_text("Lock { deps: [] }\n", encoding="utf-8")
        version = subprocess.run(
            [blood, "--version"], cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=10
        )
        assert version.returncode == 0 and version.stdout.split()[:2] == [b"blood", b"0.0.30"]
        assert not version.stderr
        binary = root / "budget-preview"
        subprocess.run(
            [blood, "build", "--frozen", "--offline", "-o", str(binary)],
            cwd=root, stdin=subprocess.DEVNULL, check=True, timeout=180,
        )
        info = binary.lstat()
        assert stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.getuid()
        assert os.access(binary, os.X_OK)
        # Execution itself uses a separate empty private HOME. Nothing is read
        # from or left in it by the authored numeric preview.
        home = root / "empty-home"
        home.mkdir(mode=0o700)
        env = {"HOME": str(home), "PATH": str(home), "TMPDIR": str(home)}
        for _ in range(2):
            result = subprocess.run(
                [str(binary)], cwd=home, env=env, stdin=subprocess.DEVNULL,
                capture_output=True, timeout=10,
            )
            assert (result.returncode, result.stderr) == (0, b""), "unexpected fixture status"
            if result.stdout != EXPECTED:
                print(result.stdout.decode("ascii", errors="replace"))
                raise AssertionError("synthetic whole-item budget plan differs from exact expectation")
            assert not any(home.iterdir()), "preview left synthetic HOME files"
        print(result.stdout.decode("ascii"))
    assert not Path(name).exists(), "private fixture package cleanup failed"
    print("25 exact numeric cases x2, isolated fixture cleanup, PASS")


if __name__ == "__main__":
    if len(sys.argv) != 1:
        raise SystemExit("context budget preview takes no arguments")
    check()
