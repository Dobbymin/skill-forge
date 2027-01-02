"""Standalone synthetic search-quality comparison; no inherited test suite."""
import os
from pathlib import Path
import runpy
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('search quality checks require assertions enabled')
sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parents[1]
LANES = ('baseline', 'tags', 'normalized')


def build(root):
    source = REPO / 'blood'
    for name, dest in (('search_quality_corpus', 'corpus.blood'),
                       ('search_quality_fts', 'fts.blood'),
                       ('search_quality_main', 'main.blood')):
        shutil.copyfile(source / 'm4' / (name + '.blood.in'), root / dest)
    manifest = (source / 'package.blood').read_text(encoding='utf-8')
    entry = 'entry: "skillforge.main"'
    deps = 'deps: [Dep { name: "regex", source: .Blood }]'
    test_deps = '    test_deps: [Dep { name: "bsqlite", source: .Blood, caps: [.Clock, .Fs, .Random, .Stdio] }]\n'
    assert manifest.count(entry) == manifest.count(deps) == manifest.count(test_deps) == 1, 'unexpected Blood manifest'
    manifest = manifest.replace(entry, 'entry: "skillforge_quality.main"', 1)
    manifest = manifest.replace(deps, 'deps: [Dep { name: "regex", source: .Blood }, Dep { name: "bsqlite", source: .Blood, caps: [.Clock, .Fs, .Random, .Stdio] }]', 1)
    manifest = manifest.replace(test_deps, '', 1)
    (root / 'package.blood').write_text(manifest, encoding='utf-8')
    lock = (source / 'package.lock').read_text(encoding='utf-8')
    assert lock.count('      test_only: true\n') == 1 and 'name: "bsqlite"' in lock, 'unexpected Blood lock'
    # Preserve dependency version, ref, commit, checksum and capabilities.
    (root / 'package.lock').write_text(lock.replace('      test_only: true\n', '', 1), encoding='utf-8')
    blood = shutil.which('blood')
    assert blood is not None, 'installed Blood toolchain required'
    version = subprocess.run([blood, '--version'], cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    assert version.returncode == 0 and version.stdout.split()[:2] == [b'blood', b'0.0.30'] and version.stderr == b'', 'Blood 0.0.30 required'
    binary = root / 'skillforge'
    subprocess.run([blood, 'build', '--frozen', '--offline', '-o', str(binary)], cwd=root, check=True, timeout=900, stdin=subprocess.DEVNULL)
    info = binary.lstat()
    assert stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.getuid() and os.access(binary, os.X_OK), 'missing independent fixture executable'
    return binary


def report(metrics, label):
    print(label)
    for lane in LANES:
        data = metrics[lane]
        print(f"{lane}: {data['hits']}/{data['total']} ({100 * data['hits'] / data['total']:.0f}%)")
        for q in data['queries']:
            print(f"  {q['id']}: expected={q['expected']} actual={','.join(q['actual']) or '-'} {'HIT' if q['hit'] else 'MISS'}")
    print('path:')
    for q in metrics['path']:
        print(f"  {q['id']}: expected={q['expected'] or '-'} actual={','.join(q['actual']) or '-'} {'HIT' if q['hit'] else 'MISS'}")
    sys.stdout.flush()


def check():
    ref = runpy.run_path(str(REPO / 'scripts' / 'search_quality_reference.py'))
    case = runpy.run_path(str(REPO / 'scripts' / 'search_quality_cases.py'))
    case['check_metric_oracle']()
    expected, expected_metrics = ref['reference']()
    report(expected_metrics, 'SQLite measured synthetic reference:')
    case['check_reference'](expected, expected_metrics)
    with tempfile.TemporaryDirectory(prefix='forge-search-quality-', dir='/tmp') as name:
        root = Path(name).resolve(strict=True)
        info = root.lstat()
        assert root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700 and info.st_uid == os.getuid(), 'not a private fixture package'
        binary = build(root)
        env = {'HOME': str(root), 'TMPDIR': str(root), 'PATH': str(root)}
        results = []
        for _ in range(2):
            result = subprocess.run([str(binary)], cwd=root, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
            assert result.returncode == 0, f'Blood search-quality fixture exited {result.returncode}'
            assert result.stderr == b'', 'unexpected Blood search-quality diagnostic'
            results.append(result.stdout)
        actual_metrics = case['observed_metrics'](results[0])
        report(actual_metrics, 'Blood measured synthetic retrieval:')
        if results[1] != results[0]:
            report(case['observed_metrics'](results[1]), 'Repeated Blood run differs:')
        case['check_reference'](results[0], actual_metrics)
        assert results[1] == results[0], 'Blood repeated output differed'
        assert results[0] == expected and actual_metrics == expected_metrics, 'Blood and Python synthetic retrieval differed'
    assert not Path(name).exists(), 'private fixture cleanup failed'
    print('Blood/Python exact comparison and repeated Blood output PASS')


if __name__ == '__main__':
    if len(sys.argv) != 1:
        raise SystemExit('search quality harness takes no arguments')
    check()
