"""Build and test only the independent #58 pure budget arithmetic preview."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('budget preview checks require assertions enabled')

REPO = Path(__file__).resolve().parents[1]
SUMMARY = b'ok listed=0 picked=7 executed=7 passed=7 failed=0 skipped=0 refused=0'
MANIFEST = 'Package {\n name: "skillforge_budget"\n version: "0.1.0"\n entry: "skillforge_budget.main"\n deps: []\n}\n'
MAIN = '''namespace skillforge_budget
pub fn main() -> u8 {
    let plan=budget_plan(.Some(50),budget_unmeasured_counts(),budget_empty_layer(),budget_empty_layer(),budget_empty_layer(),.None)
    if plan.mode is .Normal { 0 } else { 1 }
}
'''


def checked(condition, message):
    if not condition:
        raise AssertionError(message)


def check():
    found = shutil.which('blood')
    checked(found is not None, 'installed Blood 0.0.30 required')
    blood = str(Path(found).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='forge-budget58-', dir='/tmp') as raw:
        root = Path(raw).resolve(strict=True)
        info = root.lstat()
        checked(root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(info.st_mode)
                and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700,
                'private fixture root required')
        pkg, home, temp = (root / name for name in ('package', 'home', 'tmp'))
        for directory in (pkg, home, temp):
            directory.mkdir(mode=0o700)
        for name in ('budget_policy', 'budget_policy_tests'):
            shutil.copyfile(REPO / 'blood' / 'm6' / (name + '.blood.in'), pkg / (name + '.blood'))
        (pkg / 'main.blood').write_text(MAIN, encoding='utf-8')
        (pkg / 'package.blood').write_text(MANIFEST, encoding='utf-8')
        (pkg / 'package.lock').write_text('Lock { deps: [] }\n', encoding='utf-8')
        env = {'HOME':str(home), 'TMPDIR':str(temp), 'PATH':'/usr/bin:/bin:/opt/homebrew/bin',
               'BLOOD_JOBS':'1', 'BLOOD_NO_VERDICT_CACHE':'1'}

        def call(args, timeout):
            return subprocess.run([blood, *args], cwd=pkg, env=env, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=timeout)

        version = call(['--version'], 10)
        checked(version.returncode == 0 and version.stdout.split()[:2] == [b'blood', b'0.0.30']
                and version.stderr == b'', 'Blood 0.0.30 required')
        print(version.stdout.decode('utf-8'), end='')
        binary = pkg / 'skillforge-budget'
        build = call(['build', '--frozen', '--offline', '-o', str(binary)], 180)
        print(build.stdout.decode(errors='replace'), end='')
        print(build.stderr.decode(errors='replace'), end='', file=sys.stderr)
        checked(build.returncode == 0, 'pure policy compile failed')
        info = binary.lstat()
        checked(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.getuid()
                and os.access(binary, os.X_OK), 'missing fixture executable')
        # The generated executable is not run; only these seven isolated tests run.
        result = call(['test', '--frozen', '--offline', '--timeout', '60'], 180)
        print(result.stdout.decode(errors='replace'), end='')
        print(result.stderr.decode(errors='replace'), end='', file=sys.stderr)
        checked(result.returncode == 0 and (result.stdout + result.stderr).splitlines().count(SUMMARY) == 1,
                'pure policy test count or result differed')
    checked(not Path(raw).exists(), 'private fixture cleanup failed')
    print('M6-02 pure preview build and 7 selected tests PASS; private fixture cleaned')


if __name__ == '__main__':
    if len(sys.argv) != 1:
        raise SystemExit('budget preview harness takes no arguments')
    check()
