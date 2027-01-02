"""Standalone authored Alpha arithmetic rehearsal; no inherited suite or data."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('alpha metric checks require assertions enabled')
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parent.parent
EXPECTED = '\n'.join((
    'alpha-measurement/1',
    'scope\tsynthetic_only',
    'comparison\tcomparable_pending',
    'window\tthreshold_met_not_pass',
    'shadow\tpending_approval',
    'operational_apply\tdisabled',
    'run\tbaseline\tpending\talpha-authored-1\tpaired-input-1\tpolicy-1\tsynthetic-model-label\tprompt-1',
    'rate\tbaseline\trecurrence\tmeasured\t2\t8',
    'rate\tbaseline\trecorrection\tmeasured\t0\t4',
    'rate\tbaseline\ttop5\tmeasured\t3\t5',
    'rate\tbaseline\tduplicates\tmeasured\t1\t6',
    'rate\tbaseline\tskill_success\tmeasured\t2\t3',
    'rate\tbaseline\trollback\tunmeasured\t0\t0',
    'usage\tbaseline\ttask-a\t0\t0',
    'usage\tbaseline\ttask-b\t-\t2',
    'run\tcandidate\tpending\talpha-authored-1\tpaired-input-1\tpolicy-1\tsynthetic-model-label\tprompt-1',
    'rate\tcandidate\trecurrence\tmeasured\t1\t8',
    'rate\tcandidate\trecorrection\tmeasured\t1\t4',
    'rate\tcandidate\ttop5\tmeasured\t4\t5',
    'rate\tcandidate\tduplicates\tmeasured\t0\t6',
    'rate\tcandidate\tskill_success\tmeasured\t3\t3',
    'rate\tcandidate\trollback\tmeasured\t0\t1',
    'usage\tcandidate\ttask-a\t22\t1',
    'usage\tcandidate\ttask-b\t30\t-',
)).encode('ascii')


UNIT_SUMMARY = b'ok listed=0 picked=4 executed=4 passed=4 failed=0 skipped=0 refused=0'


def unit_summary_ok(stdout, stderr):
    summaries = [line for line in (stdout + b'\n' + stderr).splitlines()
                 if b'picked=' in line and b'executed=' in line and b'passed=' in line]
    return summaries == [UNIT_SUMMARY]


def check_summary_guard():
    assert unit_summary_ok(UNIT_SUMMARY + b'\n', b'')
    assert unit_summary_ok(b'', UNIT_SUMMARY + b'\n')
    for incomplete in (b'',
                       b'ok listed=0 picked=3 executed=3 passed=3 failed=0 skipped=0 refused=0',
                       b'ok listed=0 picked=4 executed=3 passed=3 failed=0 skipped=1 refused=0',
                       b'ok listed=0 picked=4 executed=3 passed=3 failed=0 skipped=0 refused=1',
                       UNIT_SUMMARY + b'\n' + UNIT_SUMMARY):
        assert not unit_summary_ok(incomplete, b''), 'incomplete or ambiguous test count accepted'


def check():
    check_summary_guard()
    compiler = shutil.which('blood')
    assert compiler is not None, 'installed Blood toolchain required'
    with tempfile.TemporaryDirectory(prefix='forge-alpha-metrics-', dir='/tmp') as raw:
        root = Path(raw).resolve(strict=True)
        info = root.lstat()
        assert root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700 and info.st_uid == os.getuid(), 'not a private fixture package'
        for stem in ('alpha_metrics', 'alpha_metrics_fixture'):
            shutil.copyfile(REPO / 'blood' / 'm4' / (stem + '.blood.in'), root / (stem + '.blood'))
        # This pure package has no dependencies; leave repository manifests unchanged.
        (root / 'package.blood').write_text('Package { name: "skillforge_alpha", version: "0.1.0", entry: "skillforge_alpha.main", deps: [] }\n', encoding='utf-8')
        (root / 'package.lock').write_text('Lock { deps: [] }\n', encoding='utf-8')
        version = subprocess.run([compiler, '--version'], cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
        assert version.returncode == 0 and version.stdout.split()[:2] == [b'blood', b'0.0.30'] and not version.stderr, 'Blood 0.0.30 required'
        tested = subprocess.run([compiler,'test','--frozen','--offline'], cwd=root,
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
        print(tested.stdout.decode('utf-8'), end='', flush=True)
        print(tested.stderr.decode('utf-8'), end='', file=sys.stderr, flush=True)
        assert tested.returncode == 0 and unit_summary_ok(tested.stdout, tested.stderr), 'expected exactly four executed/passed unit tests without skips or refusals'
        binary = root / 'alpha-fixture'
        subprocess.run([compiler,'build','--frozen','--offline','-o',str(binary)], cwd=root, check=True, stdin=subprocess.DEVNULL, timeout=120)
        file_info = binary.lstat()
        assert stat.S_ISREG(file_info.st_mode) and file_info.st_uid == os.getuid() and file_info.st_nlink == 1 and os.access(binary, os.X_OK), 'missing fixture binary'
        home = root / 'fixture-home'
        home.mkdir(mode=0o700)
        env = {'HOME': str(home), 'TMPDIR': str(home), 'PATH': str(home)}
        for args, code, stdout, stderr in (((),0,EXPECTED,b''),((),0,EXPECTED,b''),(('extra',),2,b'',b'alpha metrics fixture takes no arguments\n')):
            result = subprocess.run([str(binary),*args],cwd=home,env=env,stdin=subprocess.DEVNULL,capture_output=True,timeout=10)
            assert (result.returncode,result.stdout,result.stderr)==(code,stdout,stderr), 'unexpected synthetic measurement wire'
            assert not any(home.iterdir()), 'fixture left files in its synthetic home'
    assert not Path(raw).exists(), 'private fixture cleanup failed'
    print('Alpha authored arithmetic unit checks, two exact fixture outputs, and arity guard verified; no release or Shadow verdict.')


if __name__ == '__main__':
    if len(sys.argv) != 1:
        raise SystemExit('alpha metrics harness takes no arguments')
    check()
