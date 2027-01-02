"""Build and run only authored pure M8-01 context contract fixtures."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('context preview requires assertions enabled')
ROOT = Path(__file__).resolve().parents[1]
COUNT = 8
EXPECTED_SUMMARY = f'ok listed=0 picked={COUNT} executed={COUNT} passed={COUNT} failed=0 skipped=0 refused=0'.encode()


def passed_summary(output: bytes) -> bool:
    return [line for line in output.splitlines() if b'listed=' in line] == [EXPECTED_SUMMARY]


def main():
    assert len(sys.argv) == 1, 'context preview harness accepts no arguments'
    assert passed_summary(EXPECTED_SUMMARY + b'\n')
    assert not passed_summary(b'') and not passed_summary(EXPECTED_SUMMARY + b'\n' + EXPECTED_SUMMARY)
    assert not passed_summary(EXPECTED_SUMMARY.replace(b'executed=8', b'executed=0'))
    blood = shutil.which('blood')
    assert blood, 'installed Blood 0.0.30 required'
    version = subprocess.run([blood, '--version'], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    assert version.returncode == 0 and version.stdout.split()[:2] == [b'blood', b'0.0.30'] and not version.stderr
    with tempfile.TemporaryDirectory(prefix='forge-context-contract-', dir='/tmp') as name:
        root = Path(name).resolve(strict=True)
        info = root.lstat()
        assert root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700 and info.st_uid == os.getuid()
        for src, dest in [('context_contract', 'context_contract.blood'), ('context_contract_tests', 'context_contract_tests.blood')]:
            shutil.copyfile(ROOT / 'blood' / 'm8' / (src + '.blood.in'), root / dest)
        (root / 'package.blood').write_text('Package { name: "context_contract_preview", version: "0.1.0", entry: "skillforge_context_preview.main", deps: [] }\n', encoding='utf-8')
        (root / 'package.lock').write_text('Lock { deps: [] }\n', encoding='utf-8')
        binary = root / 'context-preview'
        build = subprocess.run([blood, 'build', '--frozen', '--offline', '-o', str(binary)], cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=900)
        sys.stdout.buffer.write(build.stdout)
        sys.stderr.buffer.write(build.stderr)
        assert build.returncode == 0 and binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK), 'fixture build failed'
        test_env = dict(os.environ, BLOOD_NO_VERDICT_CACHE='1')
        for _ in range(2):
            tests = subprocess.run([blood, 'test', '--frozen', '--offline', '--no-color'], cwd=root, env=test_env, stdin=subprocess.DEVNULL, capture_output=True, timeout=900)
            sys.stdout.buffer.write(tests.stdout)
            sys.stderr.buffer.write(tests.stderr)
            assert tests.returncode == 0 and passed_summary(tests.stdout + tests.stderr), 'exact fixture execution count mismatch'
    assert not Path(name).exists(), 'fixture cleanup failed'
    print(f'context contract preview: {COUNT}/{COUNT} twice, private package removed')


if __name__ == '__main__':
    main()
