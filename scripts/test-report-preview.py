"""Standalone authored Korean report formatting preview."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('report preview requires assertions enabled')

REPO = Path(__file__).resolve().parents[1]

# Independent expected Markdown text; no imported formatter or derived metrics.
QUALITY = """## 품질 지표 (제공값)
- 재발률: 1 / 8 (측정)
- 재교정률: 0 / 4 (측정)
- 검색 상위 5개 적중률: 미측정 / 5 (미측정)
- 스킬 성공률: 0 / 0 (미측정)
- 복구율: 미측정 / 미측정 (미측정)
- 중복 비율: 0 / 미측정 (미측정)"""
WEEK_QUALITY = QUALITY.replace('재발률: 1 / 8', '재발률: 0 / 8')
UNKNOWN_QUALITY = """## 품질 지표 (제공값)
- 재발률: 미측정 / 미측정 (미측정)
- 재교정률: 미측정 / 미측정 (미측정)
- 검색 상위 5개 적중률: 미측정 / 미측정 (미측정)
- 스킬 성공률: 미측정 / 미측정 (미측정)
- 복구율: 미측정 / 미측정 (미측정)
- 중복 비율: 미측정 / 미측정 (미측정)"""
TASKS = """## 작업별 토큰 및 호출
- 작업 T3: 주입 토큰 0, 호출 0
- 작업 T9: 주입 토큰 미측정, 호출 2"""
EMPTY_TASKS = "## 작업별 토큰 및 호출\n- 관측된 작업 없음"
UNKNOWN_TASKS = "## 작업별 토큰 및 호출\n- 미측정"

DAILY = '\n'.join((
    '# 일별 합성 리포트\n- 기간: P101\n- 출처: S1\n- 구간: [10, 11)',
    '## 일별 처리\n- 처리 건수: 8\n- 실패 건수: 0',
    QUALITY, TASKS,
))
WEEKLY = '\n'.join((
    '# 주별 합성 리포트\n- 기간: P201\n- 출처: S1\n- 구간: [7, 14)',
    '## 주별 재발과 충돌\n- 충돌 건수: 2',
    WEEK_QUALITY, EMPTY_TASKS,
))
MONTHLY = '\n'.join((
    '# 월별 합성 리포트\n- 기간: P301\n- 출처: S1\n- 구간: [1, 32)',
    '## 월별 활용도\n- 실제 사용 횟수: 0\n- 조회 노출 횟수 (사용과 별도): 12',
    QUALITY, TASKS,
))
MONTHLY_NO_USE = '\n'.join((
    '# 월별 합성 리포트\n- 기간: P301\n- 출처: S1\n- 구간: [1, 32)',
    '## 월별 활용도\n- 실제 사용 횟수: 미측정\n- 조회 노출 횟수 (사용과 별도): 0',
    QUALITY, UNKNOWN_TASKS,
))
DAILY_UNMEASURED = '\n'.join((
    '# 일별 합성 리포트\n- 기간: P102\n- 출처: S1\n- 구간: [11, 12)',
    '## 일별 처리\n- 처리 건수: 미측정\n- 실패 건수: 0',
    UNKNOWN_QUALITY, UNKNOWN_TASKS,
))


def held(reason):
    return '# 합성 보고 보류\n- 이유: ' + reason


CASES = (
    ('daily', DAILY),
    ('daily-repeat', DAILY),
    ('daily-filtered', DAILY),
    ('daily-reordered-tasks', DAILY),
    ('weekly', WEEKLY),
    ('monthly', MONTHLY),
    ('monthly-more-views', MONTHLY.replace('(사용과 별도): 12', '(사용과 별도): 24')),
    ('monthly-unmeasured-use', MONTHLY_NO_USE),
    ('daily-unmeasured', DAILY_UNMEASURED),
    ('duplicate-period', held('동일 기간 자료 중복')),
    ('conflicting-period', held('기간 구간 불일치')),
    ('conflict-permuted', held('기간 구간 불일치')),
    ('missing-period', held('요청 기간 자료 없음')),
    ('invalid-period', held('기간 식별 불일치')),
    ('invalid-kind', held('기간 식별 불일치')),
    ('invalid-fraction', held('잘못된 분자 또는 분모')),
    ('duplicate-task', held('작업별 관측 식별 불일치')),
    ('zero-task-id', held('작업별 관측 식별 불일치')),
    ('invalid-zero-denominator', held('잘못된 분자 또는 분모')),
)
EXPECTED = ('report-preview/1' + ''.join('\n=== ' + name + ' ===\n' + value
                                         for name, value in CASES)).encode('utf-8')


def main():
    if len(sys.argv) != 1:
        raise SystemExit('report preview takes no arguments')
    blood = shutil.which('blood')
    assert blood, 'installed Blood 0.0.30 required'
    with tempfile.TemporaryDirectory(prefix='forge-report-preview-', dir='/tmp') as name:
        root = Path(name).resolve(strict=True)
        meta = root.lstat()
        assert root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(meta.st_mode)
        assert stat.S_IMODE(meta.st_mode) == 0o700 and meta.st_uid == os.getuid()
        source = REPO / 'blood' / 'm7'
        for template, dest in (('report_preview.blood.in', 'report.blood'),
                               ('report_preview_main.blood.in', 'main.blood')):
            shutil.copyfile(source / template, root / dest)
        (root / 'package.blood').write_text(
            'Package { name: "skillforge_report", version: "0.1.0", entry: "skillforge_report.main", deps: [] }\n',
            encoding='utf-8')
        (root / 'package.lock').write_text('Lock { deps: [] }\n', encoding='utf-8')
        version = subprocess.run([blood, '--version'], cwd=root, stdin=subprocess.DEVNULL,
                                 capture_output=True, timeout=10)
        assert version.returncode == 0 and version.stdout.split()[:2] == [b'blood', b'0.0.30']
        assert version.stderr == b'', 'unexpected Blood version diagnostic'
        binary = root / 'report-fixture'
        subprocess.run([blood, 'build', '--frozen', '--offline', '-o', str(binary)],
                       cwd=root, stdin=subprocess.DEVNULL, timeout=180, check=True)
        info = binary.lstat()
        assert stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.getuid()
        assert os.access(binary, os.X_OK)
        home = root / 'fixture-home'
        home.mkdir(mode=0o700)
        env = {'HOME': str(home), 'TMPDIR': str(home), 'PATH': str(home)}
        for args, code, expected_out, expected_err in (
            ((), 0, EXPECTED, b''), ((), 0, EXPECTED, b''),
            (('extra',), 2, b'', b'report preview takes no arguments\n'),
        ):
            result = subprocess.run([str(binary), *args], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=30)
            assert (result.returncode, result.stderr) == (code, expected_err), 'unexpected report fixture status'
            if result.stdout != expected_out:
                print(result.stdout.decode('utf-8', errors='replace'))
                raise AssertionError('authored report output differs from exact Markdown')
            assert not any(home.iterdir()), 'report preview left fixture files'
    assert not Path(name).exists(), 'private fixture cleanup failed'
    print(f'report preview: {len(CASES)} exact Korean reports twice; arity and cleanup PASS')


if __name__ == '__main__':
    main()
