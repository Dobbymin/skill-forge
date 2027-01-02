"""Standalone authored due-plan metadata tests; no inherited queue or scheduler."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('due plan checks require assertions enabled')
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parent.parent
SUMMARY = b'ok listed=0 picked=8 executed=8 passed=8 failed=0 skipped=0 refused=0'
EXPECTED = '\n'.join((
    'due-plan/1',
    'scope\tsynthetic_only',
    'execution\tdisabled',
    'case\tsleep\tpreview',
    'group\t1\tanalysis\tdue_candidate\t3\t30',
    'group\t1\tcleanup\tdue_candidate\t5\t15',
    'group\t2\tanalysis\tinactive\t-\t-',
    'case\tcompleted\tpreview',
    'group\t1\tanalysis\tinactive\t-\t-',
    'case\tactive\tpreview',
    'group\t1\tanalysis\tinactive\t-\t-',
    'case\texpired\tpreview',
    'group\t1\tanalysis\thold_unknown\t-\t-',
    'case\tregressed\thold_unknown',
    'case\ttie\tpreview',
    'group\t1\tanalysis\thold_unknown\t-\t-',
)).encode('ascii')


def summary_ok(stdout, stderr):
    found = [line for line in (stdout + b'\n' + stderr).splitlines()
             if b'picked=' in line and b'executed=' in line and b'passed=' in line]
    return found == [SUMMARY]


def private_environment(root, path):
    root.mkdir(mode=0o700)
    dirs = {
        'HOME': root / 'home',
        'TMPDIR': root / 'tmp',
        'XDG_CONFIG_HOME': root / 'xdg-config',
        'XDG_DATA_HOME': root / 'xdg-data',
        'XDG_CACHE_HOME': root / 'xdg-cache',
        'XDG_STATE_HOME': root / 'xdg-state',
        'XDG_RUNTIME_DIR': root / 'xdg-runtime',
    }
    for directory in dirs.values():
        directory.mkdir(mode=0o700)
    env = {key: str(directory) for key, directory in dirs.items()}
    env['PATH'] = path
    return env


def check():
    assert summary_ok(SUMMARY, b'')
    assert not summary_ok(b'', b'') and not summary_ok(SUMMARY.replace(b'picked=8', b'picked=7'), b'')
    for field in (b'failed', b'skipped', b'refused'):
        assert not summary_ok(SUMMARY.replace(field+b'=0', field+b'=1'), b'')
    assert not summary_ok(SUMMARY, SUMMARY)
    found = shutil.which('blood')
    assert found is not None, 'installed Blood toolchain required'
    compiler = str(Path(found).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='forge-due-plan-', dir='/tmp') as raw:
        root = Path(raw).resolve(strict=True)
        info = root.lstat()
        assert root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700 and info.st_uid == os.getuid(), 'not a private fixture package'
        package = root / 'package'
        store = root / 'blood-db'
        for directory in (package, store):
            directory.mkdir(mode=0o700)
        compiler_env = private_environment(root / 'compiler-env', os.defpath)
        compiler_env['BLOOD_NO_VERDICT_CACHE'] = '1'
        command = [compiler, '--db', str(store)]
        for stem in ('due_plan', 'due_plan_fixture'):
            shutil.copyfile(REPO / 'blood' / 'm6' / (stem + '.blood.in'), package / (stem + '.blood'))
        (package / 'package.blood').write_text('Package { name: "skillforge_due", version: "0.1.0", entry: "skillforge_due.main", deps: [] }\n', encoding='utf-8')
        (package / 'package.lock').write_text('Lock { deps: [] }\n', encoding='utf-8')
        version = subprocess.run(command+['--version'],cwd=package,env=compiler_env,stdin=subprocess.DEVNULL,capture_output=True,timeout=10)
        assert version.returncode == 0 and version.stdout.split()[:2] == [b'blood',b'0.0.30'] and not version.stderr
        for _ in range(2):
            tested = subprocess.run(command+['test','--frozen','--offline','--engine','vm'],cwd=package,env=compiler_env,stdin=subprocess.DEVNULL,capture_output=True,timeout=120)
            print(tested.stdout.decode('utf-8'),end='',flush=True)
            print(tested.stderr.decode('utf-8'),end='',file=sys.stderr,flush=True)
            assert tested.returncode == 0 and summary_ok(tested.stdout,tested.stderr), 'expected eight executed/passed authored tests'
        binary=root/'due-fixture'
        subprocess.run(command+['build','--frozen','--offline','-o',str(binary)],cwd=package,env=compiler_env,check=True,stdin=subprocess.DEVNULL,timeout=120)
        file_info=binary.lstat()
        assert stat.S_ISREG(file_info.st_mode) and file_info.st_uid==os.getuid() and file_info.st_nlink==1 and os.access(binary,os.X_OK)
        fixture_root = root / 'fixture-env'
        env = private_environment(fixture_root, str(fixture_root / 'home'))
        home = Path(env['HOME'])
        for args,code,stdout,stderr in (((),0,EXPECTED,b''),((),0,EXPECTED,b''),(('extra',),2,b'',b'due plan fixture takes no arguments\n')):
            result=subprocess.run([str(binary),*args],cwd=home,env=env,stdin=subprocess.DEVNULL,capture_output=True,timeout=10)
            assert (result.returncode,result.stdout,result.stderr)==(code,stdout,stderr), 'unexpected authored due plan'
            assert all(not any(directory.iterdir()) for directory in fixture_root.iterdir()), 'fixture left private environment files'
    assert not Path(raw).exists(), 'private fixture cleanup failed'
    print('Eight authored pure tests twice, two exact plan outputs, arity guard and cleanup verified; no scheduling or execution verdict.')


if __name__=='__main__':
    if len(sys.argv)!=1:
        raise SystemExit('due plan harness takes no arguments')
    check()
