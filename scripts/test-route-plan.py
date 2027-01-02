"""Standalone normal route-plan fixture checks; never builds or registers anything."""
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('route-plan checks require assertions enabled')

REPO = Path(__file__).resolve().parent.parent
SOURCES = ('skill-forge','skill-forge-reflect','skill-forge-ruminate','skill-forge-meditate',
           'skill-forge-recall','skill-forge-manage','skill-forge-status')
CANON = (('reflect','proposal_only'),('ruminate','proposal_only'),('meditate','proposal_only'),
         ('recall','read_only'),('manage','read_only'),('status','read_only'))
KOREAN = (
    ('이번 실수를 기억해 달라','reflect','proposal_only'),
    ('지난달 반복 실수를 찾고 싶다','ruminate','proposal_only'),
    ('지난주 실수를 찾아줘','ruminate','proposal_only'),
    ('낡은 절차를 찾아 달라','meditate','proposal_only'),
    ('인증 문제를 전에는 어떻게 해결했는가','recall','read_only'),
    ('지난주에 기록한 배포 실수 보여줘','recall','read_only'),
    ('무엇을 기억하고 있는지 궁금하다','recall','read_only'),
    ('변경 사항을 승인하거나 되돌리고 싶다','manage','read_only'),
    ('학습이 멈춘 이유를 알고 싶다','status','read_only'),
)
RAILCAT = ('prd','issues','scaffold','implement','review','deploy')


def wire(status, purpose, boundary):
    return f'route/1\nstatus\t{status}\npurpose\t{purpose}\nboundary\t{boundary}\ndispatch\tdisabled'.encode('ascii')


def fixture_binary(value):
    # An explicit built fixture binary only, not an installed executable or PATH lookup.
    binary = Path(value).resolve(strict=True)
    tmp = Path('/tmp').resolve(strict=True)
    try:
        parts = binary.relative_to(tmp).parts
    except ValueError:
        raise ValueError('expected a built binary inside a private forge-route-* fixture root') from None
    if len(parts)<2 or not parts[0].startswith('forge-route-'):
        raise ValueError('expected a private forge-route-* fixture root')
    root = tmp / parts[0]
    st = root.lstat()
    if not stat.S_ISDIR(st.st_mode) or st.st_uid!=os.getuid() or st.st_mode & 0o077:
        raise ValueError('fixture root must be owner-only')
    st = binary.lstat()
    if not stat.S_ISREG(st.st_mode) or st.st_nlink!=1:
        raise ValueError('expected a single fixture executable')
    return binary


def check_documents():
    # Exactly the seven repository source locations; no runtime discovery or install.
    for source in SOURCES:
        path=REPO/'skills'/source/'SKILL.md'
        assert path.resolve(strict=True)==path and path.is_file(), 'missing or linked skill document'
        lines=path.read_text(encoding='utf-8').splitlines()
        assert lines and lines[0]=='---', 'missing skill frontmatter'
        end=lines.index('---',1)
        names=[line for line in lines[1:end] if line.startswith('name:')]
        assert names==[f'name: {source}'], 'unexpected skill name or duplicate name'


def cases():
    for role,boundary in CANON:
        for source in ('skill-forge','skill-forge-'+role):
            yield (source,role),wire('planned',role,boundary)
    for intent,role,boundary in KOREAN:
        for source in ('skill-forge','skill-forge-'+role):
            yield (source,intent),wire('planned',role,boundary)
    ambiguous=wire('ambiguous','none','read_only')
    for args in (
        ('skill-forge',''), ('','reflect'), ('other-skill','reflect'),
        ('skill-forge-other','status'), ('skill-forge-reflect','recall'),
        ('skill-forge-recall','이번 실수를 기억해 달라'),
        ('skill-forge','reflect recall'), ('skill-forge','reflect,recall'),
        ('skill-forge','reflect\nrecall'), ('skill-forge','not reflect'),
        ('skill-forge',' reflect'), ('skill-forge','reflect '),
        ('skill-forge','Reflect'), ('skill-forge ','reflect'),
        ('skill-forge','이번 실수를 기억해 달라 '),
        ('skill-forge','이번 실수를 기억해 달라 그리고 지난주 실수를 찾아줘'),
    ):
        yield args,ambiguous
    excluded=wire('excluded','none','read_only')
    for intent in RAILCAT:
        for source in SOURCES:
            yield (source,intent),excluded
        yield ('other-skill',intent),ambiguous


def check(binary):
    check_documents()
    count=0
    with tempfile.TemporaryDirectory(prefix='forge-route-fixture-',dir='/tmp') as raw:
        home=Path(raw).resolve(strict=True)
        env={'HOME':str(home),'TMPDIR':str(home),'PATH':str(home)}
        def call(args,rc,out,err):
            result=subprocess.run([str(binary),'--route-plan',*args],cwd=home,env=env,
                                  stdin=subprocess.DEVNULL,capture_output=True,timeout=5)
            assert (result.returncode,result.stdout,result.stderr)==(rc,out,err), 'unexpected route-plan protocol'
            assert not any(home.iterdir()), 'route-plan left fixture files'
        for args,expected in cases():
            call(args,0,expected,b'')
            call(args,0,expected,b'')
            count+=1
        diagnostic='사용법: skillforge --route-plan SOURCE INTENT\n'.encode('utf-8')
        for args in ((),('skill-forge',),('skill-forge','reflect','status')):
            call(args,2,b'',diagnostic)
    print(f'route-plan: {count} exact normal cases repeated; 3 arity errors; 7 source names')


if __name__=='__main__':
    if len(sys.argv)!=2:
        raise SystemExit('usage: test-route-plan.py /tmp/forge-route-.../skillforge')
    check(fixture_binary(sys.argv[1]))
