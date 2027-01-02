"""Q26/Q27 integration cases for the synthetic M2 driver. Never scans a user store."""

from contextlib import closing, contextmanager
import base64
import hashlib
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import tempfile

P = "00000000-0000-4000-8000-000000000038"
Q = "00000000-0000-4000-8000-000000000039"
R = "codex"
LOST = "lost38"
PRIVATE = "SYNTHETIC_M2_BODY_CANARY_13865"


def key(value):
    return hashlib.sha256(value.encode("utf-8")).hexdigest()


def _guard(root, path):
    root, path = Path(root), Path(path)
    if (root.is_symlink() or root != root.resolve(strict=True)
            or root.parent != Path("/tmp").resolve() or not root.name.startswith("forge-m2-")
            or root.stat().st_mode & 0o077 or root.stat().st_uid != os.getuid()
            or path != root / "m2.sqlite" or path.is_symlink() or not path.is_file()
            or path.stat().st_nlink != 1):
        raise ValueError("expected a private forge-m2 synthetic root")
    marker = root / "m2.fixture"
    if marker.is_symlink() or marker.read_bytes() != b"synthetic M2\n":
        raise ValueError("missing synthetic M2 marker")


@contextmanager
def connect(path):
    # mode=rw: a typo may not create an empty database and mask a fixture error.
    with closing(sqlite3.connect(path.as_uri() + "?mode=rw", uri=True)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        assert db.execute("PRAGMA foreign_keys").fetchone() == (1,)
        yield db


def snapshot(path, files):
    # All fixture connections have been closed. Also cover any unexpected WAL
    # changes, not just the DB header or a row count.
    members = (path, Path(str(path) + "-wal"), Path(str(path) + "-journal"), *files)
    def stamp(p):
        if p.parent.is_symlink() or p.is_symlink():
            return (p.name, "link")
        if not p.is_file():
            return (p.name, None)
        if p.stat().st_nlink != 1:
            return (p.name, "link")
        return (p.name, hashlib.sha256(p.read_bytes()).digest())
    # The child itself is owned by this suite; do not traverse links to count outputs.
    owned = path.parent / "m238"
    names = tuple(sorted(p.name for p in owned.iterdir())) if not owned.is_symlink() else ("link",)
    return (tuple(stamp(p) for p in members), names)


def unchanged(path, files, function):
    before = snapshot(path, files)
    result = function()
    assert snapshot(path, files) == before, "a dry run/check changed the synthetic store or an original"
    return result


def add_evidence(db, eid, sid, event, *, project=P, runtime=R, observed=2):
    sid = f"m238-{runtime}-{project[-3:]}-s{sid}"
    event = f"m238-{project[-3:]}-e{event}"
    if not db.execute("SELECT 1 FROM session WHERE id=?", (sid,)).fetchone():
        db.execute("INSERT INTO session VALUES(?,?,?,?,?,?)",
                   (sid, project, runtime, "fixture-source-" + sid, "00000000000000000001", "done"))
    if not db.execute("SELECT 1 FROM event WHERE id=?", (event,)).fetchone():
        db.execute("INSERT INTO event VALUES(?,?,?,?)", (event, project, "m238-task", event))
    db.execute("INSERT INTO evidence VALUES(?,?,?,?,?,?)",
               (eid, project, sid, event, PRIVATE, observed))


def new_item(db, name, kind="correction", *, project=P, runtime=R, approved=0):
    scope = "global" if project is None else "project"
    db.execute("INSERT INTO item(id,scope,project_id,runtime,kind,global_approved) VALUES(?,?,?,?,?,?)",
               (name, scope, project, runtime, kind, approved))


def version(db, name, number, *, verdict="pass"):
    db.execute("INSERT INTO version VALUES(?,?,?,?,?,?,?,?,1)",
               (name, number, f"m238/{name}-{number}.md", key(f"fixture:{name}:{number}"),
                "fixture reason", "fixture model", verdict, "fixture actor"))


def fact(db, name, n, eid, category="ordinary", *, polarity="for", origin="user", verified=1, known=1):
    db.execute("INSERT INTO support VALUES(?,?,?,?)", (name, n, eid, polarity))
    db.execute("INSERT INTO support_fact VALUES(?,?,?,?,?,?,?,1)",
               (name, n, eid, origin, category, verified, known))


def seed(path):
    with connect(path) as db:
        for e, s, v in [(LOST, 0, 0), ("h11",1,1), ("h12",1,2), ("h13",1,3),
                        ("h21",2,1), ("h31",3,1), ("h33",3,3), ("k4",4,4), ("k5",5,5),
                        ("u6",6,6), ("u7",7,7), ("f8",8,8), ("f9",9,9),
                        ("hnew",10,10), ("protected38",11,11)]:
            add_evidence(db, e, s, v)
        add_evidence(db, "privateQ38", 80, 80, project=Q)

        for name, kind, n_versions in [
                ("hall38","principle",2), ("keep38","preference",1), ("match38","principle",1),
                ("four38","principle",1), ("uncertain38","correction",1),
                ("skill38","skill",2), ("neveractive38","skill",2),
                ("oldonly38","correction",2), ("left38","decision",1),
                ("right38","decision",1), ("leaf38","procedure",2),
                ("tail38","preference",1), ("separate38","correction",1), ("ancestor38","decision",1),
                ("chooser38","preference",2),
                ("both38","correction",1), ("protectedlocal38","correction",1)]:
            new_item(db, name, kind)
            for n in range(1, n_versions + 1):
                version(db, name, n)
        new_item(db, "privateglobal38", project=None, runtime="shared")
        version(db, "privateglobal38", 1)
        new_item(db, "foreign38", project=Q)
        version(db, "foreign38", 1)
        new_item(db, "otherRT38", runtime="claude_code")
        version(db, "otherRT38", 1)

        # Removing LOST leaves five links from three sessions to three events.
        # Their maximum disjoint matching is two: a three-vote principle fails.
        for eid in (LOST,"h11","h12","h13","h21","h31"):
            fact(db, "hall38", 1, eid)
        for eid in (LOST, "h11", "h12", "h21", "h33"):
            fact(db, "match38", 1, eid)
        for eid in (LOST, "u6", "u7", "f8", "f9"):
            fact(db, "four38", 1, eid)
        for eid in (LOST, "u6"):
            fact(db, "uncertain38", 1, eid, "direct_correction")
        for eid in (LOST, "k4", "k5"):
            fact(db, "keep38", 1, eid)
        for name in ("skill38", "neveractive38"):
            for eid in ("u6", "u7"):
                fact(db, name, 1, eid)
            for eid in (LOST, "f8", "f9"):
                fact(db, name, 2, eid)
        fact(db, "chooser38", 1, "u6", "persistent")
        fact(db, "chooser38", 2, "u7", "persistent")
        fact(db, "oldonly38", 1, LOST, "direct_correction")
        fact(db, "oldonly38", 2, "k5", "direct_correction")
        fact(db, "both38", 1, LOST, "direct_correction")
        fact(db, "protectedlocal38", 1, "protected38", "direct_correction")
        fact(db, "privateglobal38", 1, "protected38", "direct_correction")
        fact(db, "privateglobal38", 1, "privateQ38", "direct_correction")


def prepare(path, run):
    for name in ("hall38", "keep38", "both38", "protectedlocal38", "skill38", "oldonly38",
                 "match38", "four38", "uncertain38"):
        assert run("activate", P, R, name, "1", "10") == "changed", name
    for name in ("skill38", "oldonly38"):
        assert run("supersede", P, R, name, "11", "yes") == "changed"
        assert run("restore", P, R, name, "2", "12", "yes") == "changed"
        assert run("activate", P, R, name, "2", "13") == "changed"
    # V1 passed validation but was never activated. It is not a rollback target.
    assert run("activate", P, R, "neveractive38", "2", "13") == "changed"
    # A migrated/partial fact has no authority to keep an item active.
    with connect(path) as db:
        db.execute("INSERT INTO support VALUES('uncertain38',1,'hnew','for')")


def graph(path, run):
    # Build in non-topological order. The mutual reach of a diamond must not
    # multiply its versions, and adding a second edge label must not create a cycle.
    edges = [("leaf38","tail38","adapted"), ("left38","leaf38","summary"),
             ("keep38","left38","derived"), ("keep38","right38","derived"),
             ("right38","leaf38","reference"), ("keep38","left38","adapted"),
             ("right38","both38","derived"), ("ancestor38","keep38","derived"),
             ("ancestor38","separate38","derived"), ("keep38","chooser38","adapted")]
    for src, dst, rel in edges:
        assert run("derived-add", P, R, src, dst, rel) == "created"
    assert run("derived-add", P, R, *edges[0]) == "existing"
    for args in [(P,R,"tail38","keep38","derived"), (P,R,"left38","left38","derived"),
                 (P,R,"missing38","keep38","derived"), (P,R,"keep38","foreign38","derived"),
                 (P,R,"keep38","otherRT38","derived"), (P,R,"keep38","privateglobal38","promotion"),
                 (Q,R,"keep38","right38","derived")]:
        run("derived-add", *args, okay=False)
    with connect(path) as db:
        db.execute("PRAGMA recursive_triggers=OFF")
        assert db.execute("PRAGMA recursive_triggers").fetchone() == (0,)
        assert {(x[3],x[2],x[4]) for x in db.execute("PRAGMA foreign_key_list(derived)")} >= {
            ("source_id","item","id"), ("target_id","item","id")}
        names = [r[1] for r in db.execute("PRAGMA index_list(derived)")]
        assert any(tuple(r[2] for r in db.execute("SELECT * FROM pragma_index_info(?) ORDER BY seqno", (n,)))[:2]
                   == ("target_id","source_id") for n in names), "missing reverse index"
        before = db.execute("SELECT * FROM derived ORDER BY 1,2,3").fetchall()
        for sql, args in [
            ("INSERT INTO derived VALUES(?,?,?)", ("keep38","missing38","reference")),
            ("INSERT INTO derived VALUES(?,?,?)", ("missing38","keep38","reference")),
            ("INSERT INTO derived VALUES(?,?,?)", ("right38","right38","adapted")),
            ("INSERT INTO derived VALUES(?,?,?)", ("tail38","keep38","adapted")),
            ("INSERT OR REPLACE INTO derived VALUES(?,?,?)", edges[0]),
            ("INSERT OR REPLACE INTO derived VALUES(?,?,?)", ("leaf38","keep38","reference")),
            ("UPDATE OR REPLACE derived SET source_id=? WHERE source_id=? AND target_id=?",
             ("leaf38", "left38", "leaf38")),
            ("UPDATE derived SET target_id=? WHERE source_id=? AND target_id=?",
             ("keep38", "left38", "leaf38")),
            ("DELETE FROM derived WHERE source_id=? AND target_id=?", ("right38","leaf38")),
            ("INSERT INTO derived_reference VALUES(?,?,?,?)", ("missing38",1,"wiki",key("missing"))),
            ("INSERT INTO derived_reference VALUES(?,?,?,?)", ("keep38",999,"index",key("missing v"))),
        ]:
            try:
                db.execute(sql, args)
                db.commit()
            except sqlite3.IntegrityError:
                db.rollback()
            else:
                raise AssertionError(f"invalid derived relation accepted: {sql}")
        assert db.execute("SELECT * FROM derived ORDER BY 1,2,3").fetchall() == before
        assert not db.execute("PRAGMA foreign_key_check").fetchall()


def ref(run, name, n, kind, label, expected="created"):
    value = key(label)
    assert run("derived-ref", P, R, name, str(n), kind, value) == expected
    return value


def plan(run, eid=LOST):
    raw = run("impact-plan", P, R, eid)
    assert raw and not raw.endswith("\n")
    assert PRIVATE not in raw and PRIVATE.encode().hex() not in raw.lower()
    assert base64.b64encode(PRIVATE.encode()).decode().rstrip("=") not in raw
    return raw


def recheck(run, raw, expected, eid=LOST):
    assert run("impact-recheck", P, R, eid, input=raw.encode("utf-8")) == expected


def records(raw, tag):
    return [tuple(parts[1:]) for line in raw.split("\n")
            if (parts := line.split("\t"))[0] == tag]


def no_duplicate(rows):
    assert len(set(rows)) == len(rows), "duplicate rows for a diamond/parallel edge"


@contextmanager
def fork_fixture(root, path):
    """Two independent legitimate change histories; never amend sealed evidence/refs."""
    with tempfile.TemporaryDirectory(prefix="m238-alt-", dir=root) as directory:
        other = Path(directory)
        for name in ("schema.sql", "m2.fixture"):
            shutil.copyfile(root / name, other / name)
        # Mirror only our known synthetic version files; copy no parent HOME data.
        dst_files = other / "m238"
        dst_files.mkdir(mode=0o700)
        for file in (root / "m238").iterdir():
            assert not file.is_symlink() and file.is_file() and file.stat().st_nlink == 1
            shutil.copyfile(file, dst_files / file.name)
        with closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as src:
            with closing(sqlite3.connect(other / "m2.sqlite")) as dst:
                src.backup(dst)
        def call(*args, input=None):
            result = subprocess.run([str(root / "skillforge"), *args], cwd=other,
                                    env={"HOME": str(other), "PATH": os.defpath},
                                    capture_output=True, input=input, timeout=10)
            assert result.returncode == 0, (args[0], result.returncode, result.stderr)
            return result.stdout.decode("utf-8")
        yield call


def impacts(root, path, files, run):
    r1 = ref(run, "leaf38", 1, "report", "leaf version one")
    r2 = ref(run, "leaf38", 2, "index", "leaf version two")
    a1 = ref(run, "hall38", 1, "artifact", "hall version one")
    a2 = ref(run, "hall38", 2, "artifact", "hall version two must not bleed backwards")
    twins = ref(run, "leaf38", 1, "artifact", "stable shared locator")
    assert ref(run, "leaf38", 2, "artifact", "stable shared locator") == twins
    ref(run, "leaf38", 1, "report", "leaf version one", expected="existing")
    for item, n, kind, value in [("keep38","0","wiki",key("bad version")),
                                  ("keep38","1","file",key("bad kind")),
                                  ("keep38","1","wiki","raw/path"),
                                  ("privateglobal38","1","wiki",key("out of scope")),
                                  ("foreign38","1","wiki",key("other project"))]:
        run("derived-ref", P, R, item, n, kind, value, okay=False)

    def initial():
        raw = plan(run)
        assert plan(run) == raw
        recheck(run, raw, "same")
        for altered in (raw + "\n", raw.replace("disable","rollback",1), ""):
            assert raw != altered
            recheck(run, altered, "stale")
        for bad_bytes in (b"\xff", b"x" * (4 * 1024 * 1024 + 1)):
            run("impact-recheck", P, R, LOST, input=bad_bytes, okay=False)
        for project, runtime in ((Q,R),(P,"claude_code"),(P,"shared")):
            run("impact-plan", project, runtime, LOST, okay=False)
            run("impact-recheck", project, runtime, LOST, input=raw.encode(), okay=False)

        rows = records(raw, "version")
        no_duplicate([(item, n) for item,n,act,left,roll in rows])
        indexed = {(item,int(n)):(act,int(left),int(roll)) for item,n,act,left,roll in rows}
        for k, v in {
            ("hall38",1):("disable",5,0), ("keep38",1):("unlink-only",2,0),
            ("match38",1):("unlink-only",4,0), ("four38",1):("unlink-only",4,0),
            ("uncertain38",1):("disable",2,0), ("oldonly38",1):("reanalyze",0,0), ("both38",1):("disable",0,0),
            ("skill38",2):("rollback",2,1), ("neveractive38",2):("disable",2,0),
        }.items():
            assert indexed.get(k) == v, (k, indexed.get(k), v)
        votes = records(raw,"votes")
        no_duplicate([(item,n) for item,n,d,c in votes])
        result = {(item,int(n)):(d,int(c)) for item,n,d,c in votes}
        for name, expected in [("hall38",("candidate",2)), ("match38",("eligible",3)),
                               ("four38",("eligible",4)), ("uncertain38",("pending",-1))]:
            assert result.get((name,1)) == expected, (name,result.get((name,1)),expected)
        assert ("oldonly38",2) not in indexed
        assert ("hall38",2) not in indexed
        for item, n in (("left38",1), ("right38",1), ("leaf38",1),
                        ("leaf38",2), ("tail38",1)):
            assert indexed[(item,n)] == ("reanalyze",0,0), (item,n,indexed[(item,n)])
        assert not any(i in ("ancestor38","separate38","foreign38","otherRT38","privateglobal38") for i,n in indexed)
        refs = records(raw,"reference")
        no_duplicate([row[:4] for row in refs])
        assert {("leaf38","1","report",r1,"reanalyze"), ("leaf38","2","index",r2,"reanalyze"),
                ("hall38","1","artifact",a1,"reanalyze"),
                ("leaf38","1","artifact",twins,"reanalyze"), ("leaf38","2","artifact",twins,"reanalyze")} <= set(refs)
        assert not any(a2 in row for row in refs)
        assert sorted(records(raw,"approval")) == [("global",),("wiki",)]
        return raw
    old = unchanged(path, files, initial)

    # Rollback targets bind their original version references, not just their number.
    roll_ref = ref(run, "skill38", 1, "artifact", "historical rollback target")
    updated = unchanged(path, files, lambda: plan(run))
    assert records(old, "version") == records(updated, "version")
    assert records(old, "reference") == records(updated, "reference")
    assert ("skill38", "1", "artifact", roll_ref) in records(updated, "rollback-reference")
    unchanged(path, files, lambda: recheck(run, old, "stale"))
    unchanged(path, files, lambda: recheck(run, updated, "same"))
    old = updated

    # Same counts, same actions, same threshold: replacing one remaining valid
    # vote with a different witness is a new approval, not a row-count check.
    with connect(path) as db:
        db.execute("INSERT INTO evidence_invalid VALUES('k4',30,'incorrect')")
        fact(db, "keep38", 1, "hnew")
    after = unchanged(path,files,lambda: plan(run))
    assert sorted(records(old,"version")) == sorted(records(after,"version"))
    assert sorted(records(old,"reference")) == sorted(records(after,"reference"))
    assert old != after
    unchanged(path,files,lambda: recheck(run,old,"stale"))
    unchanged(path,files,lambda: recheck(run,after,"same"))

    # A changed key on one of two equally large valid branches must not replay.
    with fork_fixture(root,path) as other:
        assert plan(other) == after, "fork differs before the deliberate reference change"
        k = ref(run, "keep38", 1, "wiki", "wiki A")
        k_alt = ref(other, "keep38", 1, "wiki", "wiki B")
        current = unchanged(path,files,lambda: plan(run))
        alternate = plan(other)
        ra, rb = set(records(current,"reference")), set(records(alternate,"reference"))
        assert ra-rb == {("keep38","1","wiki",k,"separate-approval")}
        assert rb-ra == {("keep38","1","wiki",k_alt,"separate-approval")}
        assert sorted(records(current,"version")) == sorted(records(alternate,"version"))
        unchanged(path,files,lambda: recheck(run,alternate,"stale"))
        recheck(other,current,"stale")

    # A new hidden promotion, foreign version or foreign support cannot create
    # an existence oracle in the local bytes or recheck status.
    protected = unchanged(path,files,lambda: plan(run,"protected38"))
    assert sorted(records(protected,"approval")) == [("global",),("wiki",)]
    for hidden in ("privateglobal38", "privateQ38", Q, PRIVATE):
        assert hidden not in protected and hidden.encode().hex() not in protected.lower()
    with connect(path) as db:
        new_item(db,"bridge38",project=None,runtime=R)
        version(db,"bridge38",1)
        fact(db,"bridge38",1,"protected38","direct_correction")
        db.execute("INSERT INTO derived VALUES('protectedlocal38','bridge38','promotion')")
        db.execute("INSERT INTO derived_reference VALUES('bridge38',1,'report',?)",(key("hidden bridge status"),))
        version(db,"foreign38",2)
    def projected_only():
        run("derived-add",P,R,"protectedlocal38","bridge38","promotion",okay=False)
        run("derived-ref",P,R,"bridge38","1","report",key("hidden bridge status"),okay=False)
        assert plan(run,"protected38") == protected
        recheck(run,protected,"same",eid="protected38")
        assert plan(run) == current
        recheck(run,current,"same")
    unchanged(path, files, projected_only)
    # Once a private synthetic Global has separately been approved, even its
    # return edge into the local scope cannot smuggle a local descendant across
    # the hidden intermediary. The SQL is fixture setup, not a plan command.
    with connect(path) as db:
        db.execute("UPDATE item SET global_approved=1,state='active',current_version=1 WHERE id='bridge38'")
        db.execute("INSERT INTO derived VALUES('bridge38','separate38','reference')")
    unchanged(path, files, projected_only)

    # Select a different valid version on each equal-sized, individually legal
    # history. Both descendants still need review; approval cannot cross versions.
    with fork_fixture(root,path) as other:
        assert plan(other) == current, "fork differs before the deliberate version change"
        assert run("activate",P,R,"chooser38","1","40") == "changed"
        assert other("activate",P,R,"chooser38","2","40") == "changed"
        first = unchanged(path,files,lambda: plan(run))
        second = plan(other)
        assert len(records(first,"version")) == len(records(second,"version"))
        assert set(records(first,"reference")) == set(records(second,"reference"))
        assert first != second
        unchanged(path,files,lambda: recheck(run,second,"stale"))
        recheck(other,first,"stale")


def shared_impact(path, files, run):
    before = unchanged(path, files, lambda: plan(run))
    with connect(path) as db:
        for name in ("shared-loss38", "shared-keep38"):
            new_item(db, name, runtime="shared")
            version(db, name, 1)
            fact(db, name, 1, LOST, "direct_correction")
        fact(db,"shared-keep38",1,"u6","direct_correction")
        new_item(db,"shared-skill38","skill",runtime="shared")
        for n in (1,2):
            version(db,"shared-skill38",n)
        for eid in ("u6","u7"):
            fact(db,"shared-skill38",1,eid)
        for eid in (LOST,"f8","f9"):
            fact(db,"shared-skill38",2,eid)
    for name in ("shared-loss38", "shared-keep38", "shared-skill38"):
        assert run("activate",P,R,name,"1","50") == "changed"
    assert run("supersede",P,R,"shared-skill38","51","yes") == "changed"
    assert run("restore",P,R,"shared-skill38","2","52","yes") == "changed"
    assert run("activate",P,R,"shared-skill38","2","53") == "changed"
    projected = unchanged(path, files, lambda: plan(run))
    shared = {("shared-loss38","1","reanalyze","0","0"),
              ("shared-keep38","1","reanalyze","1","0"),
              ("shared-skill38","2","reanalyze","2","0")}
    rows = set(records(projected,"version"))
    assert shared <= rows
    assert all(row[2] == "reanalyze" and row[4] == "0"
               for row in rows if row[0].startswith("shared-"))
    assert {row for row in rows if not row[0].startswith("shared-")} == set(records(before,"version"))
    assert not any(row[0].startswith("shared-") for row in records(projected,"rollback-reference"))
    with connect(path) as db:
        add_evidence(db,"other-runtime-proof38",90,90,runtime="claude_code",observed=60)
        fact(db,"shared-loss38",1,"other-runtime-proof38","direct_correction")
        fact(db,"shared-skill38",2,"other-runtime-proof38")
    def projected_only():
        assert plan(run) == projected
        assert "other-runtime-proof38" not in projected
        recheck(run,projected,"same")
        with connect(path) as db:
            assert db.execute("SELECT id,state,current_version FROM item WHERE id LIKE 'shared-%38' ORDER BY id").fetchall() == [
                ("shared-keep38","active",1),("shared-loss38","active",1),("shared-skill38","active",2)]
    unchanged(path,files,projected_only)


def vote_bound(path, files, run):
    source = "cap-source38"
    item = "cap38"
    with connect(path) as db:
        add_evidence(db,source,"cap-session","cap-root")
        new_item(db,item)
        version(db,item,1)
        fact(db,item,1,source,"direct_correction")
    assert run("activate",P,R,item,"1","60") == "changed"
    def append(db, start, end):
        for n in range(start,end):
            eid = f"cap38-proof-{n}"
            add_evidence(db,eid,"cap-session",f"cap-event-{n}")
            fact(db,item,1,eid,"direct_correction")
    with connect(path) as db:
        append(db,0,512)  # total 513 links; 512 remain after exclusion
    old = unchanged(path,files,lambda: plan(run,source))
    assert records(old,"version") == [(item,"1","unlink-only","512","0")]
    assert records(old,"votes") == [(item,"1","eligible","1")]
    unchanged(path,files,lambda: recheck(run,old,"same",eid=source))
    with connect(path) as db:
        append(db,512,513)  # total 514 links; now beyond scoped bound
    def rejected():
        run("impact-plan",P,R,source,okay=False)
        run("impact-recheck",P,R,source,input=old.encode("utf-8"),okay=False)
    unchanged(path,files,rejected)


def suppression_seed(path):
    with connect(path) as db:
        new_item(db, "stale38")
        version(db, "stale38", 1)
        version(db, "stale38", 2)
        for name, seen in [("s-old",90),("s-now",100),("s-good",120),("s-other",121),
                           ("s-history",140),("s-invalid",140),("s-archive",140),
                           ("s-model",140),("s-weak",140),("s-future",999),
                           ("s-negative",140),("s-unknown",140)]:
            add_evidence(db, name, name, name, observed=seen)
        # A handoff records the *same* pre-suppression incident in another session.
        add_evidence(db,"s-handoff","sfresh","s-old",observed=130)
        # A previously observed incident is not new just because it first
        # reaches this item later, or had no earlier support attachment.
        add_evidence(db,"s-elsewhere-old","other-old","other-event",observed=90)
        fact(db,"separate38",1,"s-elsewhere-old","direct_correction")
        add_evidence(db,"s-elsewhere-new","other-new","other-event",observed=130)
        add_evidence(db,"s-unlinked-old","unlinked-old","unlinked-event",observed=100)
        add_evidence(db,"s-unlinked-new","unlinked-new","unlinked-event",observed=130)
        add_evidence(db,"s-runtime-new","runtime-new","hidden-event",observed=130)
        for proof in ("s-elsewhere-new","s-unlinked-new","s-runtime-new"):
            fact(db,"stale38",2,proof,"direct_correction")
        fact(db,"stale38",1,"s-history","direct_correction")
        fact(db,"separate38",1,"s-other","direct_correction")
        for name in ("s-old","s-now","s-good","s-handoff","s-invalid","s-archive","s-future"):
            fact(db,"stale38",2,name,"direct_correction")
        fact(db,"stale38",2,"s-model","direct_correction",origin="model")
        fact(db,"stale38",2,"s-weak","direct_correction",verified=0)
        fact(db,"stale38",2,"s-negative","direct_correction",polarity="against")
        fact(db,"stale38",2,"s-unknown","direct_correction",known=0)
        db.execute("UPDATE item SET current_version=2 WHERE id='stale38'")
        db.execute("INSERT INTO evidence_invalid VALUES('s-invalid',145,'incorrect')")
        db.execute("INSERT INTO evidence_archive VALUES('s-archive',145)")
        new_item(db,"arch38")
        version(db,"arch38",1)
        version(db,"arch38",2)
        fact(db,"arch38",1,"s-old","direct_correction")
        fact(db,"arch38",2,"s-good","direct_correction")
        db.execute("UPDATE item SET current_version=1,state='archived' WHERE id='arch38'")


def suppression(path, files, run):
    suppression_seed(path)
    a,b,c,d = (key(name) for name in ("event38","candidate38","item38","stale38"))
    def add(kind, source, reason, start=100, end="-", *tail):
        args = ("suppress-add",P,R,kind,source,reason,str(start),str(end),"yes",*tail)
        wanted = f"sp:{P}:{R}:{kind}:{source}:{reason}:{start}"
        result = run(*args)
        assert result == wanted
        return result

    def lookup(kind, source, at, expected, *evidence, project=P, runtime=R):
        actual = run("suppress-check", project, runtime, kind, source, str(at), *evidence)
        assert actual == expected, (kind, at, evidence, actual, expected)

    bad = [
        (P,R,"event",a,"incorrect_event","100","120","no"),
        (P,R,"item",a,"incorrect_event","100","120","yes"),
        (P,R,"candidate",b,"one_time_candidate","100","100","yes"),
        (P,R,"item",c,"duplicate","100","110","maybe"),
        (P,R,"item","raw unsafe source","duplicate","100","110","yes"),
        (P,R,"item",c.upper(),"duplicate","100","110","yes"),
        (P,R,"item",d,"stale","100","-","yes"),
        (P,R,"item",d,"stale","100","200","yes","stale38"),
        (P,R,"item",d,"stale","100","-","yes","foreign38"),
        (P,R,"item",c,"explicit_ban","100","109","yes"),
        (P,"shared","item",c,"explicit_ban","100","-","yes"),
    ]
    def bad_input():
        for args in bad:
            run("suppress-add", *args, okay=False)
    unchanged(path, files, bad_input)
    bad_event = add("event",a,"incorrect_event",100,120)
    one = add("candidate",b,"one_time_candidate",100,130)
    dup = add("item",c,"duplicate",100)
    stale = add("item",d,"stale",100,"-","stale38")
    assert len({bad_event,one,dup,stale}) == 4
    # Idempotency does not consume an extra slot or change expiry.
    assert unchanged(path,files,lambda: add("event",a,"incorrect_event",100,120)) == bad_event
    unchanged(path,files,lambda: run("suppress-add",P,R,"event",a,"incorrect_event",
                                     "100","121","yes",okay=False))
    def ordinary():
        for at,expected in [(99,"allow"),(100,"blocked"),(119,"blocked"),(120,"allow")]:
            lookup("event",a,at,expected)
        lookup("event",key("later unrelated event"),110,"allow")
        lookup("candidate",a,110,"allow")
        lookup("event",a,110,"allow",project=Q)
        lookup("event",a,110,"allow",runtime="claude_code")
        lookup("candidate",b,110,"blocked")
        lookup("candidate",b,130,"allow")
        lookup("candidate",key("a different candidate"),110,"allow")
        lookup("item",c,110,"merge_only")
        lookup("item",d,150,"blocked")
        for e in ("s-old","s-now","s-handoff","s-elsewhere-new","s-unlinked-new",
                  "s-other","s-history","s-archive","s-invalid",
                  "s-model","s-weak","s-unknown","s-negative","s-future","privateQ38","missing38"):
            lookup("item",d,150,"blocked",e)
        lookup("item",d,150,"review","s-good")
        lookup("item",d,150,"review","s-runtime-new")
        lookup("item",d,150,"allow","s-good",project=Q)
    unchanged(path, files, ordinary)
    # Importing an earlier observation from another concrete runtime must not
    # alter the caller-local outcome for this otherwise fresh incident.
    with connect(path) as db:
        add_evidence(db,"s-runtime-old","runtime-old","hidden-event",
                     runtime="claude_code",observed=90)
        fact(db,"otherRT38",1,"s-runtime-old","direct_correction")
    unchanged(path,files,ordinary)
    # Stale cannot be rebound to another item, and an ordinary suppression may
    # not be "unignored" using the ban-only release action.
    def no_release():
        run("suppress-add",P,R,"item",d,"stale","101","-","yes","separate38",okay=False)
        for rid in (bad_event, one, dup, stale):
            run("suppress-release",P,R,rid,"180","yes",okay=False)
    unchanged(path, files, no_release)

    ban = add("item",c,"explicit_ban",151)
    stale_ban = add("item",d,"explicit_ban",151)
    def denied():
        lookup("item",c,150,"merge_only")
        lookup("item",c,151,"blocked")
        lookup("item",c,100000,"blocked")
        lookup("item",d,152,"blocked","s-good")
        for pid,rt,now,approved in ((Q,R,152,"yes"),(P,"claude_code",152,"yes"),
                                    (P,R,150,"yes"),(P,R,152,"no")):
            run("suppress-release",pid,rt,ban,str(now),approved,okay=False)
        lookup("item",c,152,"blocked")
    unchanged(path, files, denied)
    assert run("suppress-release",P,R,ban,"160","yes") == "released"
    def released():
        assert run("suppress-release",P,R,ban,"160","yes") == "released"
        run("suppress-release",P,R,ban,"161","yes",okay=False)
        lookup("item",c,159,"blocked")
        lookup("item",c,160,"merge_only")
        assert add("item",c,"explicit_ban",151) == ban
        lookup("item",c,100000,"merge_only")
        lookup("item",d,160,"blocked","s-good")
    unchanged(path, files, released)
    assert run("suppress-release",P,R,stale_ban,"165","yes") == "released"
    unchanged(path, files, lambda: lookup("item",d,165,"review","s-good"))

    archived_key = key("archived stale38")
    add("item",archived_key,"stale",100,"-","arch38")
    unchanged(path,files,lambda: lookup("item",archived_key,165,"review","s-good"))
    with connect(path) as db:
        version(db,"arch38",3,verdict="pending")
    unchanged(path,files,lambda: lookup("item",archived_key,165,"blocked","s-good"))

    # Imported Global and shared markers belong to other approval scopes.
    isolated = key("same bytes, different scope")
    with connect(path) as db:
        db.executemany("INSERT INTO suppression(id,scope,project_id,runtime,key_kind,source_key,"
                       "reason,created_at,expires_at) VALUES(?,?,?,?,'item',?,'explicit_ban',100,NULL)",
                       [("global-ban38","global",None,"shared",isolated),
                        ("shared-ban38","project",P,"shared",isolated)])
    def isolated_scope():
        lookup("item",isolated,200,"allow")
        for banned in ("global-ban38","shared-ban38"):
            run("suppress-release",P,R,banned,"200","yes",okay=False)
    unchanged(path, files, isolated_scope)


def check(root, path, run):
    """Run using the compiled Blood fixture; SQLite only seeds/inspects synthetic data."""
    _guard(root,path)
    run("register",P,"/fixture/impact-38")
    run("register",Q,"/fixture/impact-39")
    seed(path)
    folder = root / "m238"
    folder.mkdir(mode=0o700)
    files = []
    with connect(path) as db:
        for name, n, rel in db.execute("SELECT item_id,number,path FROM version WHERE path LIKE 'm238/%'"):
            file = root / rel
            assert file.parent == folder and not file.exists()
            file.write_text(f"fixture:{name}:{n}", encoding="utf-8")
            files.append(file)
    original = folder / "wiki-original.md"
    original.write_text(PRIVATE, encoding="utf-8")
    files.append(original)
    contents = [(p, p.read_bytes()) for p in files]
    prepare(path,run)
    graph(path,run)
    impacts(root,path,files,run)
    shared_impact(path,files,run)
    vote_bound(path,files,run)
    suppression(path,files,run)
    assert all(not p.is_symlink() and p.is_file() and p.stat().st_nlink == 1
               and p.read_bytes() == saved for p,saved in contents)
    with connect(path) as db:
        assert not db.execute("PRAGMA foreign_key_check").fetchall()
    print("M2-05: scoped graph, exact post-removal votes, rollback, version refs, stale recheck, "
          "hidden-scope noninterference and reason-specific suppression verified on synthetic data")
