"""M3-03: exact, read-only audit on authored private M2 fixtures."""
import hashlib
import os
from pathlib import Path
import runpy
import stat

_M = runpy.run_path(str(Path(__file__).with_name('m3_reflect_cases.py')))
P, Q = ('42000000-0000-4000-8000-000000000001',
        '42000000-0000-4000-8000-000000000002')
RT, CTX = 'claude_code', 'synthetic-meditate-42'
DAY, NOW = 1000, 1000*86400+123
PRIVATE = 'SYNTHETIC_M342_PRIVATE_BODY'


def ident(name):
    return 'm342-' + name


def digest(value):
    return hashlib.sha256(value.encode('ascii')).hexdigest()


def expected(*rows):
    out = ['meditate/1', 'status\tready']
    for kind, item, target, refs in rows:
        ids = ','.join(ident(x) for x in refs) if refs else '-'
        out.append('\t'.join(("finding", kind, ident(item), ident(target) if target else '-', ids)))
    return '\n'.join(out)


def member(path):
    st = path.lstat()
    base = (st.st_dev, st.st_ino, st.st_mode, st.st_nlink, st.st_size, st.st_mtime_ns)
    if stat.S_ISLNK(st.st_mode):
        return base, os.readlink(path)
    assert stat.S_ISREG(st.st_mode) and st.st_nlink == 1
    return base, hashlib.sha256(path.read_bytes()).digest()


def check(root, path, run):
    _M['guarded'](root, path)
    stage = root / 'm3-meditate'
    stage.mkdir(mode=0o700)
    repo, foreign = stage/'current', stage/'foreign'
    for project, folder in ((P, repo), (Q, foreign)):
        _M['git_repo'](root, folder)
        assert run('secure-register', project, str(folder), '1', 'yes') == 'created'
    original = stage/'original.fixture'
    original.write_text(PRIVATE, encoding='ascii')
    link = stage/'unchanged-link.fixture'
    link.symlink_to(original.name)
    tracked = (original, link, root/'fixture.md')
    def snapshot():
        with _M['connection'](path) as db:
            tables = [r[0] for r in db.execute("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name")]
            counts = tuple((t, db.execute('SELECT count(*) FROM "'+t.replace('"','""')+'"').fetchone()[0]) for t in tables)
        return (_M['db_state'](path), _M['names'](root), counts,
                tuple(member(p) for p in tracked))
    def audit(want, *, project=P, runtime=RT, context=CTX, now=NOW, home=root, rc=0):
        before = snapshot()
        got = run('meditate-audit', project, runtime, context, str(now), str(home), okay=rc==0, code=rc)
        assert got == want, 'audit output differs from independent exact oracle'
        assert PRIVATE not in got
        assert snapshot() == before, 'audit changed synthetic database, rows or originals'
    def grant(action='collect', target='local'):
        assert run('secure-grant', ident(action), P, RT, action, target, CTX,
                   '1', str(NOW+1), 'yes') == 'created'
    audit('pending')
    grant('transmit', RT)
    audit('pending')
    grant()
    audit(expected())
    audit('pending', context='other')
    audit('pending', project=Q)
    audit('pending', runtime='codex')
    audit('denied', runtime='unknown')
    audit('denied', project='42000000-0000-4000-8000-000000000099')
    audit('', home=stage, rc=1)
    audit('pending', now=NOW+1)

    serial = 0
    def uuid():
        nonlocal serial
        serial += 1
        return f'42000000-0000-4000-8000-{serial+100:012x}'
    with _M['connection'](path, write=True) as db:
        def proof(name, *, project=P, runtime=RT, observed=2, result='done', reflect=False):
            e, sid, event = (ident(name), ident('s-'+name), ident('v-'+name))
            db.execute('INSERT INTO session VALUES(?,?,?,?,?,?)', (sid, project, runtime, uuid(), '0'*20, result))
            db.execute('INSERT INTO event VALUES(?,?,?,?)', (event, project, digest(event+'task'), digest(event)))
            db.execute('INSERT INTO evidence VALUES(?,?,?,?,?,?)', (e, project, sid, event, PRIVATE, observed))
            if reflect:
                # Two real #40 receipts for one evidence ID are still one audit link.
                for _ in range(2):
                    db.execute('INSERT INTO reflect_candidate VALUES(?,?,?,?,?,?,?,?,?,?,?)',
                               (e, uuid(), 'resolved_failure', 'failure', 'user', 'unknown', 'project', uuid(), 1, 1, 'resolved_failure'))
            return name
        def item(name, kind='preference', *, project=P, runtime=RT, state='candidate',
                 same=None, refs=(), pointed=True, version=True, verdict='pass', activated=820, fact_origin='user'):
            i = ident(name)
            scope = 'project' if project is not None else 'global'
            db.execute('INSERT INTO item(id,scope,project_id,runtime,kind) VALUES(?,?,?,?,?)', (i, scope, project, runtime, kind))
            if not version:
                return
            db.execute('INSERT INTO version VALUES(?,?,?,?,?,?,?,?,?)',
                       (i,1,'m342-absent/'+name+'.md',digest(same or name),'synthetic reason','fixture',verdict,'fixture',1))
            for entry in refs:
                ref, polarity, known, category = entry if isinstance(entry, tuple) else (entry,'for',1,'ordinary')
                db.execute('INSERT INTO support VALUES(?,?,?,?)', (i,1,ident(ref),polarity))
                db.execute('INSERT INTO support_fact VALUES(?,?,?,?,?,?,?,?)', (i,1,ident(ref),fact_origin,category,1,known,1))
            if pointed or state!='candidate':
                db.execute('UPDATE item SET current_version=1,state=? WHERE id=?', (state,i))
            if state in ('active','conflicted'):
                db.execute('INSERT INTO state_history VALUES(?,?,?,?,?,?,?)', (i,1,1,'candidate','active',activated,'eligible'))
            if state=='conflicted':
                db.execute('INSERT INTO state_history VALUES(?,?,?,?,?,?,?)', (i,2,1,'active','conflicted',activated+1,'scope_conflict'))
        def active(name, kind, day, category='ordinary'):
            refs = tuple((proof(name+'-'+str(i)), 'for', 1, category) for i in range(3))
            item(name,kind,state='active',activated=day,refs=refs)
        def relation(left, right):
            db.execute('INSERT INTO derived VALUES(?,?,?)', (ident(left),ident(right),'adapted'))
        for name in ('dup-b','dup-a'):
            item(name,same='same-preference')
        item('foreign-dup',project=Q,same='same-preference')
        item('runtime-dup',runtime='codex',same='same-preference')
        item('shared-dup',runtime='shared',same='same-preference')
        item('global-dup',project=None,runtime='shared',same='same-preference')
        for name in ('conflict-a','conflict-b','resolved-a','resolved-b'):
            item(name,'decision',state='conflicted',refs=((proof(name+'-proof'),'for',1,'confirmed_decision'),))
        for name in ('conflict','resolved'):
            db.execute('INSERT INTO memory_conflict VALUES(?,?,?,?)', (ident(name),ident(name+'-a'),ident(name+'-b'),821))
        db.execute('INSERT INTO version VALUES(?,?,?,?,?,?,?,?,?)', (ident('resolved-a'),2,'m342-absent/resolved-a-v2.md',digest('resolved-a-v2'),'synthetic resolution','fixture','pass','fixture',2))
        resolved_proof = proof('resolved-next')
        db.execute('INSERT INTO support VALUES(?,?,?,?)',(ident('resolved-a'),2,ident(resolved_proof),'for'))
        db.execute('INSERT INTO support_fact VALUES(?,?,?,?,?,?,?,?)',(ident('resolved-a'),2,ident(resolved_proof),'user','confirmed_decision',1,1,1))
        db.execute('UPDATE item SET state=?,current_version=? WHERE id=?', ('active',2,ident('resolved-a')))
        db.execute('UPDATE item SET state=? WHERE id=?', ('superseded',ident('resolved-b')))
        db.execute('INSERT INTO state_history VALUES(?,?,?,?,?,?,?)',(ident('resolved-a'),3,2,'conflicted','active',822,'resolve'))
        db.execute('INSERT INTO state_history VALUES(?,?,?,?,?,?,?)',(ident('resolved-b'),3,1,'conflicted','superseded',822,'replacement'))
        db.execute('INSERT INTO conflict_resolution VALUES(?,?,?,?)', (ident('resolved'),ident('resolved-a'),2,822))
        db.executemany('INSERT INTO project_day VALUES(?,?)', ((P,d) for d in range(641,1000,2)))
        active('stale-c','correction',820,'direct_correction')
        active('stale-f','failure',640,'resolved_failure')
        active('dormant-p','procedure',821)
        active('dormant-f','failure',641,'resolved_failure')
        active('principle','principle',10,'standing')
        active('recent-use','correction',640,'direct_correction')
        db.execute('INSERT INTO memory_use VALUES(?,?,?,?,?)',(ident('recent-use'),1,P,RT,999))
        db.execute('UPDATE item SET last_used=999 WHERE id=?',(ident('recent-use'),))
        proof('unlinked',reflect=True)
        proof('unlinked-foreign',project=Q,reflect=True)
        proof('unlinked-future',observed=NOW+1,reflect=True)
        proof('unlinked-invalid',reflect=True)
        proof('unlinked-archive',reflect=True)
        proof('unlinked-rejected',result='rejected',reflect=True)
        proof('linked',reflect=True)
        item('linked-target',refs=('linked',))
        db.execute('INSERT INTO version VALUES(?,?,?,?,?,?,?,?,?)', (ident('linked-target'),2,'m342-absent/linked-v2.md',digest('linked-v2'),'synthetic update','fixture','pending','fixture',2))
        db.execute('UPDATE item SET current_version=2 WHERE id=?',(ident('linked-target'),))
        db.execute('INSERT INTO evidence_invalid VALUES(?,?,?)',(ident('unlinked-invalid'),NOW,'revoked'))
        db.execute('INSERT INTO evidence_archive VALUES(?,?)',(ident('unlinked-archive'),NOW))
        # Candidate draft without a current pointer is normal M2, not active.
        for n in ('c-z','c-a','c-bad','c-arch'):
            proof(n)
        proof('c-future', observed=NOW+1)
        db.execute('INSERT INTO evidence_invalid VALUES(?,?,?)',(ident('c-bad'),NOW,'incorrect'))
        db.execute('INSERT INTO evidence_archive VALUES(?,?)',(ident('c-arch'),NOW))
        item('c-create','procedure',pointed=False,refs=('c-z','c-bad','c-a','c-arch','c-future'))
        item('c-review','skill',refs=(proof('c-good'),(proof('c-unknown'),'for',0,'ordinary')))
        suppressed = proof('c-s-ban',reflect=True)
        item('c-suppressed','procedure',refs=(suppressed,proof('c-s-good')))
        db.execute('INSERT INTO suppression VALUES(?,?,?,?,?,?,?,?,?,?)',
                   (ident('c-suppression'),'project',P,RT,'event',digest(ident('v-'+suppressed)),
                    'incorrect_event',NOW,None,None))
        item('d-b','skill',same='draft-pair',refs=(proof('d-b-proof'),))
        item('d-a','skill',same='draft-pair',refs=(proof('d-a-proof'),))
        item('d-c-identical','skill',same='draft-pair',refs=('d-a-proof',))
        item('d-d-repeat','skill',same='draft-pair',refs=('d-b-proof',))
        item('d-e-partial','skill',same='draft-pair',refs=('d-a-proof','d-b-proof',proof('d-e-new')))
        item('k-target','skill',state='active',same='cross-kind-digest',refs=(proof('k-old-a'),proof('k-old-b')))
        item('k-create','procedure',same='cross-kind-digest',refs=(proof('k-proof'),))
        item('m-review','skill',refs=(proof('m-model-proof'),),fact_origin='model')
        p_old, p_other = proof('p-old'), proof('p-other')
        item('p-active','skill',state='active',refs=(p_old,p_other))
        db.execute('INSERT INTO version VALUES(?,?,?,?,?,?,?,?,?)',
                   (ident('p-active'),2,'m342-absent/p-active-v2.md',digest('p-active-v2'),
                    'synthetic update','fixture','pass','fixture',3))
        for n in ('p-current-a','p-current-b','p-current-c'):
            ref=proof(n, observed=822*86400)
            db.execute('INSERT INTO support VALUES(?,?,?,?)',(ident('p-active'),2,ident(ref),'for'))
            db.execute('INSERT INTO support_fact VALUES(?,?,?,?,?,?,?,?)',
                       (ident('p-active'),2,ident(ref),'user','ordinary',1,1,1))
        db.execute('UPDATE item SET state=?,current_version=? WHERE id=?',('active',2,ident('p-active')))
        db.executemany('INSERT INTO state_history VALUES(?,?,?,?,?,?,?)',(
            (ident('p-active'),2,1,'active','superseded',821,'replacement'),
            (ident('p-active'),3,2,'superseded','candidate',822,'restore'),
            (ident('p-active'),4,2,'candidate','active',823,'eligible')))
        item('p-patch','skill',refs=(p_old,proof('p-new-z'),proof('p-new-a')))
        relation('p-active','p-patch')
        item('p-review-old','skill',refs=(p_old,))
        relation('p-active','p-review-old')
        item('s-active','skill',state='active',same='same-active-skill',refs=(proof('s-old-a'),proof('s-old-b')))
        item('s-skip','skill',same='same-active-skill',refs=(proof('s-new'),))
        item('s-skip-b','skill',same='same-active-skill',refs=(proof('s-new-b'),))
        relation('s-active','s-skip-b')
        item('s-z-different','skill',same='same-active-skill',refs=(proof('s-different-proof'),))
        relation('p-active','s-z-different')
        item('v-review','skill',version=False)
        item('w-review','skill',verdict='fail',refs=(proof('w-valid'),))
        item('x-shared','skill',runtime='shared',state='active',refs=(proof('x-old-a'),proof('x-old-b')))
        item('x-review','skill',refs=(proof('x-proof'),))
        relation('x-shared','x-review')
        item('s-z-incompatible','skill',same='same-active-skill',refs=(proof('s-incompatible-proof'),))
        relation('x-shared','s-z-incompatible')
        item('z-review','skill',refs=(proof('z-good'),(proof('z-against'),'against',1,'ordinary')))
        # Independent second project keeps normal audit output under the existing bounds.
        def qp(name, **opts):
            return proof(name, project=Q, **opts)
        def qi(name, **opts):
            return item(name,'skill',project=Q,**opts)
        for stem, first, last in (('q-ca','create','review'),('q-cb','review','create')):
            for letter, role in (('z',last),('a',first)):
                n=f'{stem}-{letter}-{role}'
                qi(n,same=stem,refs=(qp(n+'-proof'),),verdict='fail' if role=='review' else 'pass')
        qi('q-p-target',state='active',refs=(qp('q-p-old-a'),qp('q-p-old-b')))
        for stem, first, last in (('q-pa','create','patch'),('q-pb','patch','create')):
            for letter, role in (('z',last),('a',first)):
                n=f'{stem}-{letter}-{role}'
                qi(n,same=stem,refs=(qp(n+'-proof'),))
                if role=='patch':
                    relation('q-p-target',n)
        for stem, first, last in (('q-sa','skip','review'),('q-sb','review','skip')):
            qi(stem+'-0-active',state='active',same=stem,
               refs=(qp(stem+'-old-a'),qp(stem+'-old-b')))
            for letter, role in (('z',last),('a',first)):
                n=f'{stem}-{letter}-{role}'
                qi(n,same=stem,refs=(qp(n+'-proof'),),verdict='fail' if role=='review' else 'pass')
        qi('q-shared',runtime='shared',refs=(qp('q-shared-local'),qp('q-shared-other',runtime='codex')))
        qi('q-opposition',refs=(qp('q-opposition-good'),
                                (qp('q-opposition-against'),'against',1,'one_time')))
        qi('q-global-local',refs=(qp('q-global-proof'),))
        item('q-global-hidden','skill',project=None,runtime=RT)
        assert not db.execute('PRAGMA foreign_key_check').fetchall()
    want = expected(
        ('duplicate','d-a','d-b',()),
        ('duplicate','d-a','d-c-identical',()),
        ('duplicate','d-a','d-d-repeat',()),
        ('duplicate','d-a','d-e-partial',()),
        ('duplicate','dup-a','dup-b',()),
        ('duplicate','s-active','s-skip',()),
        ('duplicate','s-active','s-skip-b',()),
        ('duplicate','s-active','s-z-different',()),
        ('duplicate','s-active','s-z-incompatible',()),
        ('conflict','conflict-a','conflict-b',()),
        ('stale','stale-c',None,()),
        ('stale','stale-f',None,()),
        ('dormant','dormant-f',None,()),
        ('dormant','dormant-p',None,()),
        ('unlinked','unlinked',None,('unlinked',)),
        ('create','c-create',None,('c-a','c-z')),
        ('review','c-review',None,('c-good',)),
        ('review','c-suppressed',None,('c-s-good',)),
        ('create','d-a',None,('d-a-proof',)),
        ('reinforce','d-b','d-a',('d-b-proof',)),
        ('review','d-c-identical',None,()),
        ('review','d-d-repeat',None,()),
        ('reinforce','d-e-partial','d-a',('d-e-new',)),
        ('create','k-create',None,('k-proof',)),
        ('review','m-review',None,()),
        ('patch','p-patch','p-active',('p-new-a','p-new-z')),
        ('review','p-review-old',None,('p-old',)),
        ('skip','s-skip','s-active',('s-new',)),
        ('skip','s-skip-b','s-active',('s-new-b',)),
        ('review','s-z-different',None,('s-different-proof',)),
        ('review','s-z-incompatible',None,('s-incompatible-proof',)),
        ('review','v-review',None,()),
        ('review','w-review',None,('w-valid',)),
        ('review','x-review',None,('x-proof',)),
        ('review','z-review',None,('z-good',)),
    )
    audit(want)
    audit(want)
    audit('pending', context='other')
    audit('pending', project=Q)
    audit('pending', runtime='codex')
    assert run('secure-grant',ident('q-collect'),Q,RT,'collect','local',CTX,
               '1',str(NOW+1),'yes')=='created'
    second = expected(
        ('duplicate','q-ca-a-create','q-ca-z-review',()),
        ('duplicate','q-cb-a-review','q-cb-z-create',()),
        ('duplicate','q-pa-a-create','q-pa-z-patch',()),
        ('duplicate','q-pb-a-patch','q-pb-z-create',()),
        ('duplicate','q-sa-0-active','q-sa-a-skip',()),
        ('duplicate','q-sa-0-active','q-sa-z-review',()),
        ('duplicate','q-sb-0-active','q-sb-a-review',()),
        ('duplicate','q-sb-0-active','q-sb-z-skip',()),
        ('unlinked','unlinked-foreign',None,('unlinked-foreign',)),
        ('review','q-ca-a-create',None,('q-ca-a-create-proof',)),
        ('review','q-ca-z-review',None,('q-ca-z-review-proof',)),
        ('review','q-cb-a-review',None,('q-cb-a-review-proof',)),
        ('review','q-cb-z-create',None,('q-cb-z-create-proof',)),
        ('create','q-global-local',None,('q-global-proof',)),
        ('review','q-opposition',None,('q-opposition-good',)),
        ('review','q-pa-a-create',None,('q-pa-a-create-proof',)),
        ('review','q-pa-z-patch',None,('q-pa-z-patch-proof',)),
        ('review','q-pb-a-patch',None,('q-pb-a-patch-proof',)),
        ('review','q-pb-z-create',None,('q-pb-z-create-proof',)),
        ('skip','q-sa-a-skip','q-sa-0-active',('q-sa-a-skip-proof',)),
        ('review','q-sa-z-review',None,('q-sa-z-review-proof',)),
        ('review','q-sb-a-review',None,('q-sb-a-review-proof',)),
        ('skip','q-sb-z-skip','q-sb-0-active',('q-sb-z-skip-proof',)),
        ('review','q-shared',None,('q-shared-local',)),
    )
    audit(second,project=Q)
    # The allowed synthetic promotion lives outside the local projection.
    # Adding it must not disclose its presence through a different local result.
    with _M['connection'](path,write=True) as db:
        db.execute('INSERT INTO derived VALUES(?,?,?)',
                   (ident('q-global-local'),ident('q-global-hidden'),'promotion'))
    audit(second,project=Q)
    assert run('secure-revoke',Q,ident('q-collect'),str(NOW),'yes')=='changed'
    audit('pending',project=Q)
    assert run('secure-revoke',P,ident('collect'),str(NOW),'yes') == 'changed'
    audit('pending')
    assert not _M['query'](path,'PRAGMA foreign_key_check')
    print('M3-03: exact scoped audit and proposal receipts; repeated bytes and synthetic store unchanged')
