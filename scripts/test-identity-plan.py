"""Ordinary authored identity decision preview; standalone Blood package."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit('identity preview requires assertions enabled')

REPO = Path(__file__).resolve().parents[1]
# Independent expected outcomes: no imported runtime, project, or task registry.
ROWS = (
    ('current', 'mapped', 'project-a', 'verified_common'),
    ('worktree', 'mapped', 'project-a', 'verified_common'),
    ('duplicate-binding', 'mapped', 'project-a', 'verified_common'),
    ('clone-unconfirmed', 'ambiguous', '-', 'same_remote'),
    ('clone-separate', 'new_identity_required', 'project-clone', 'confirmed_separate'),
    ('clone-confirmed', 'mapped', 'project-a', 'confirmed_clone'),
    ('fork-distinct', 'new_identity_required', 'project-fork', 'fork'),
    ('fork-common-existing-id', 'ambiguous', '-', 'conflicting_binding'),
    ('fork-common-new-id', 'ambiguous', '-', 'conflicting_binding'),
    ('fork-root-conflict', 'ambiguous', '-', 'conflicting_binding'),
    ('local-distinct', 'new_identity_required', 'project-new', 'local_only'),
    ('local-worktree', 'mapped', 'project-local', 'verified_common'),
    ('move-confirmed', 'mapped', 'project-a', 'confirmed_move'),
    ('move-unconfirmed', 'pending', '-', 'move_confirmation'),
    ('root-identity-changed', 'pending', '-', 'move_confirmation'),
    ('mixed-root-common-local-a', 'ambiguous', '-', 'conflicting_binding'),
    ('mixed-root-common-local-b', 'ambiguous', '-', 'conflicting_binding'),
    ('mixed-root-common-no-local', 'ambiguous', '-', 'conflicting_binding'),
    ('mixed-move-confirmation', 'ambiguous', '-', 'conflicting_binding'),
    ('known-root-other-local', 'ambiguous', '-', 'conflicting_binding'),
    ('root-move-confirmed', 'mapped', 'project-a', 'confirmed_move'),
    ('deleted', 'pending', '-', 'observation'),
    ('missing', 'pending', '-', 'observation'),
    ('error', 'pending', '-', 'observation'),
    ('mixed', 'pending', '-', 'observation'),
    ('unknown', 'pending', '-', 'observation'),
    ('missing-common', 'pending', '-', 'missing_identity'),
    ('identity-conflict', 'ambiguous', '-', 'conflicting_binding'),
    ('common-ambiguity', 'ambiguous', '-', 'conflicting_binding'),
    ('task-railcat', 'mapped', 'task-one', 'railcat'),
    ('task-issue', 'mapped', 'task-one', 'repository_issue'),
    ('task-issue-repository', 'mapped', 'task-three', 'repository_issue'),
    ('task-railcat-conflict', 'ambiguous', '-', 'conflicting_task'),
    ('task-unknown-railcat', 'pending', '-', 'railcat_unconfirmed'),
    ('task-branch-only', 'pending', '-', 'branch_hint_only'),
    ('task-session-one', 'mapped', 'task-one', 'session'),
    ('task-session-two', 'mapped', 'task-two', 'session'),
    ('task-runtime-session', 'mapped', 'task-three', 'session'),
    ('task-project-session', 'mapped', 'task-other', 'session'),
    ('task-runtime-unknown', 'pending', '-', 'task_unconfirmed'),
    ('task-partial-issue', 'pending', '-', 'issue_unconfirmed'),
    ('task-ambiguous', 'ambiguous', '-', 'conflicting_task'),
    ('task-mixed', 'pending', '-', 'observation'),
)
EXPECTED = ('identity-plan/1' + ''.join('\ncase\t' + '\t'.join(row) for row in ROWS)).encode('ascii')


def main():
    if len(sys.argv) != 1:
        raise SystemExit('identity preview takes no arguments')
    blood = shutil.which('blood')
    assert blood, 'installed Blood 0.0.30 required'
    with tempfile.TemporaryDirectory(prefix='forge-identity-preview-', dir='/tmp') as name:
        root = Path(name).resolve(strict=True)
        meta = root.lstat()
        assert root.parent == Path('/tmp').resolve(strict=True) and stat.S_ISDIR(meta.st_mode)
        assert stat.S_IMODE(meta.st_mode) == 0o700 and meta.st_uid == os.getuid()
        source = REPO / 'blood'
        for template, dest in (('identity_plan.blood.in', 'identity.blood'),
                               ('identity_plan_main.blood.in', 'main.blood')):
            shutil.copyfile(source / 'm5' / template, root / dest)
        manifest = (source / 'package.blood').read_text(encoding='utf-8')
        entry = 'entry: "skillforge.main"'
        assert manifest.count(entry) == 1
        (root / 'package.blood').write_text(
            manifest.replace(entry, 'entry: "skillforge_identity.main"', 1), encoding='utf-8')
        shutil.copyfile(source / 'package.lock', root / 'package.lock')
        version = subprocess.run([blood, '--version'], cwd=root, stdin=subprocess.DEVNULL,
                                 capture_output=True, timeout=10, check=True)
        assert version.stdout.split()[:2] == [b'blood', b'0.0.30'] and version.stderr == b'', 'Blood 0.0.30 required'
        subprocess.run([blood, 'build', '--frozen', '--offline'], cwd=root, stdin=subprocess.DEVNULL,
                       timeout=900, check=True)
        binary = root / 'skillforge_identity'
        info = binary.lstat()
        assert stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.getuid()
        assert os.access(binary, os.X_OK)
        # A private ordinary fixture, not evidence of OS isolation.
        env = {'HOME': str(root), 'TMPDIR': str(root), 'PATH': str(root)}
        before_names = set(os.listdir(root))
        for _ in range(2):
            result = subprocess.run([str(binary)], cwd=root, env=env, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=30)
            assert result.returncode == 0, f'identity fixture exited {result.returncode}'
            assert result.stderr == b'', 'unexpected identity fixture diagnostic'
            assert result.stdout == EXPECTED, 'identity fixture differs from authored ordinary expected rows'
            assert set(os.listdir(root)) == before_names, 'identity fixture left additional files'
    assert not Path(name).exists(), 'private fixture cleanup failed'
    print(f'identity preview: {len(ROWS)} exact authored decisions twice; temporary package cleaned')


if __name__ == '__main__':
    main()
