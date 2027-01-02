"""Build and exercise the M2 model in a fresh synthetic directory only."""
from contextlib import closing
import hashlib
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import tempfile

REPO = Path(__file__).resolve().parents[1]
A, B, C, D = (f"00000000-0000-4000-8000-{n:012x}" for n in range(1, 5))
DIGEST = hashlib.sha256(b"fixture body").hexdigest()


def build(root):
    source = REPO / "blood"
    for name, target in (("model.blood.in", "model.blood"), ("driver.blood.in", "main.blood"),
                         ("activation.blood.in", "activation.blood"), ("lifecycle.blood.in", "lifecycle.blood"), ("schema.sql", "schema.sql")):
        shutil.copyfile(source / "m2" / name, root / target)
    manifest = (source / "package.blood").read_text().replace(
        'deps: [Dep { name: "regex", source: .Blood }]',
        'deps: [Dep { name: "regex", source: .Blood }, Dep { name: "bsqlite", source: .Blood, caps: [.Clock, .Fs, .Random, .Stdio] }]', 1
    )
    (root / "package.blood").write_text("\n".join(
        line for line in manifest.splitlines() if "test_deps:" not in line) + "\n")
    (root / "package.lock").write_text((source / "package.lock").read_text().replace(
        "      test_only: true\n", ""))
    subprocess.run(["blood", "build", "--frozen"], cwd=root, check=True, timeout=900)
    (root / "m2.fixture").write_text("synthetic M2\n")


def check_activation(path, run):
    """T04: exact version facts and session/incident matching, no model calls."""
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        for sid in ("s2", "s3", "s4"):
            db.execute("INSERT INTO session VALUES(?,?,'codex',?,'00000000000000000005','done')",
                       (sid, A, sid))
        for eid in ("e2", "e3", "e4"):
            db.execute("INSERT INTO event VALUES(?,?,'task',?)", (eid, A, eid))
        for eid, sid, event in [
            ("a2", "sa", "e2"), ("a3", "s2", "ea"), ("a4", "s2", "e2"),
            ("a5", "s3", "e3"), ("a6", "sa", "e3"), ("a7", "s3", "ea"),
            ("a8", "s4", "e4"),
        ]:
            db.execute("INSERT INTO evidence VALUES(?,?,?,?, 'synthetic fact',1)",
                       (eid, A, sid, event))

        def fact(eid, origin="user", category="ordinary", verified=1, known=1, generalized=1, polarity="for"):
            return (eid, origin, category, verified, known, generalized, polarity)

        def version(name, number, verdict="pass"):
            db.execute("INSERT INTO version VALUES(?,?,?,?,'reason','fixture',?,'user',1)",
                       (name, number, f"versions/{name}-{number}.md", DIGEST, verdict))

        def attach(name, number, facts):
            for eid, origin, category, verified, known, generalized, polarity in facts:
                db.execute("INSERT INTO support VALUES(?,?,?,?)", (name, number, eid, polarity))
                db.execute("INSERT INTO support_fact VALUES(?,?,?,?,?,?,?,?)",
                           (name, number, eid, origin, category, verified, known, generalized))

        cases = []
        def case(name, kind, facts, result, number=1, scope="project", approved=0, verdict="pass", prior=()):
            db.execute("INSERT INTO item(id,scope,project_id,runtime,kind,global_approved) VALUES(?,?,?,'shared',?,?)",
                       (name, scope, A if scope == "project" else None, kind, approved))
            if number > 1:
                version(name, 1)
                attach(name, 1, prior)
            version(name, number, verdict)
            attach(name, number, facts)
            cases.append((name, str(number), result))

        case("p-standing", "principle", [fact("a", category="standing", verified=0)], "eligible")
        case("p-two", "principle", [fact("a"), fact("a4")], "candidate")
        case("p-three", "principle", [fact("a"), fact("a4"), fact("a5")], "eligible")
        case("p-unverified", "principle", [fact("a"), fact("a4"), fact("a5", verified=0)], "candidate")
        # Three distinct sessions and events but maximum matching is only two.
        case("p-hall", "principle", [fact(i) for i in ("a","a2","a6","a3","a7")], "candidate")
        case("pref-persistent", "preference", [fact("a", category="persistent")], "eligible")
        case("pref-two", "preference", [fact("a"), fact("a4")], "eligible")
        case("pref-handoff", "preference", [fact("a"), fact("c"), fact("a3")], "candidate")
        case("pref-resume", "preference", [fact("a"), fact("a2")], "candidate")
        case("pref-inferred", "preference", [fact("a", category="inferred"), fact("a4", origin="model")], "candidate")
        case("pref-temporary", "preference", [fact("a", category="one_time")], "candidate")
        case("correction", "correction", [fact("a", category="direct_correction")], "eligible")
        case("quoted", "correction", [fact("a", category="quotation")], "candidate")
        case("failure", "failure", [fact("a", category="resolved_failure")], "eligible")
        case("failure-unverified", "failure", [fact("a", category="resolved_failure", verified=0)], "candidate")
        case("failure-unconfirmed", "failure", [fact("a", category="unconfirmed")], "candidate")
        case("decision", "decision", [fact("a", category="confirmed_decision")], "eligible")
        case("decision-design", "decision", [fact("a", origin="wiki", category="design_source")], "eligible")
        case("decision-model", "decision", [fact("a", origin="model", category="confirmed_decision")], "candidate")
        case("procedure", "procedure", [fact("a"), fact("a4")], "eligible")
        case("procedure-resume", "procedure", [fact("a"), fact("a2")], "candidate")
        case("procedure-unverified", "procedure", [fact("a"), fact("a4", verified=0)], "candidate")
        case("new-skill", "skill", [fact("a"), fact("a4")], "eligible")
        case("patch-two", "skill", [fact("a"), fact("a4")], "candidate", number=2)
        case("patch-three", "skill", [fact("a"), fact("a4"), fact("a5")], "eligible", number=2)
        case("patch-old", "skill", [fact("a3"), fact("a4"), fact("a5")], "candidate",
             number=2, prior=[fact("a")])
        case("patch-prior-negative", "skill", [fact("a4"), fact("a5"), fact("a8"), fact("a3", polarity="against")], "pending",
             number=2, prior=[fact("a")])
        case("patch-prior-unknown", "skill", [fact("a4"), fact("a5"), fact("a8"), fact("a3", known=0)], "pending",
             number=2, prior=[fact("a")])
        case("global-unverified-project", "procedure", [fact("a"), fact("a4"), fact("b", verified=0)], "candidate",
             scope="global", approved=1)
        case("global-verified-project", "procedure", [fact("a"), fact("a4"), fact("b")], "eligible",
             scope="global", approved=1)
        case("global-correction-irrelevant", "correction", [fact("a", category="direct_correction"), fact("b")], "candidate", scope="global", approved=1)
        case("global-correction-direct", "correction", [fact("a", category="direct_correction"), fact("b", category="direct_correction")], "eligible", scope="global", approved=1)
        case("global-failure-unverified", "failure", [fact("a", category="resolved_failure"), fact("b", category="resolved_failure", verified=0)], "candidate", scope="global", approved=1)
        case("global-decision-irrelevant", "decision", [fact("a", category="confirmed_decision"), fact("b")], "candidate", scope="global", approved=1)
        case("global-standing", "principle", [fact("a", category="standing", verified=0), fact("b")], "eligible", scope="global", approved=1)
        case("identity-unknown", "preference", [fact("a"), fact("a4", known=0)], "pending")
        case("negative", "preference", [fact("a"), fact("a4"), fact("a5", polarity="against")], "pending")
        case("rejected", "preference", [fact("a"), fact("a4", category="rejected")], "candidate")
        case("validation-pending", "preference", [fact("a", category="persistent")], "pending", verdict="pending")
        case("global-unapproved", "preference", [fact("a"), fact("b")], "candidate", scope="global")
        case("global-approved", "preference", [fact("a"), fact("b")], "eligible", scope="global", approved=1)
        case("global-one-project", "preference", [fact("a"), fact("a4")], "candidate", scope="global", approved=1)
        case("global-private", "preference", [fact("a"), fact("b", generalized=0)], "candidate", scope="global", approved=1)
        # Actual Blood record operation used by both collection paths.
        case("record-repeat", "preference", [], "eligible")
        case("missing-fact", "preference", [], "pending")
        db.execute("INSERT INTO support VALUES('missing-fact',1,'a','for')")
        db.commit()
        try:
            db.execute("INSERT OR REPLACE INTO support_fact VALUES('p-standing',1,'a','model','ordinary',0,1,1)")
            db.commit()
        except sqlite3.IntegrityError:
            db.rollback()
        else:
            raise AssertionError("support fact overwritten")
    assert run("record-fact", A, "codex", "record-repeat", "1", "a", "persistent") == "created"
    assert run("record-fact", A, "codex", "record-repeat", "1", "a", "persistent") == "existing"
    run("record-fact", A, "codex", "record-repeat", "1", "a", "ordinary", okay=False)
    run("record-fact", A, "codex", "record-repeat", "1", "b", "persistent", okay=False)
    run("record-fact", B, "codex", "record-repeat", "1", "a", "persistent", okay=False)
    run("record-fact", A, "claude_code", "record-repeat", "1", "a", "persistent", okay=False)
    with closing(sqlite3.connect(path)) as db:
        assert db.execute("SELECT evidence_id,category FROM support_fact WHERE item_id='record-repeat'").fetchall() == [("a", "persistent")]
        assert db.execute("SELECT evidence_id FROM support WHERE item_id='record-repeat'").fetchall() == [("a",)]
    before = hashlib.sha256(path.read_bytes()).digest()
    for name, number, result in cases:
        assert run("activation", A, "codex", name, number) == result, name
        assert run("activation", A, "codex", name, number) == result, name
    run("activation", B, "codex", "pref-two", "1", okay=False)
    assert hashlib.sha256(path.read_bytes()).digest() == before
    print(f"T04: {len(cases)} activation cases; repeated decisions preserved storage")


def check_lifecycle(path, run):
    """T06: real Blood transitions, scope collisions, activity age and retention."""
    def db_read(sql, args=()):
        with closing(sqlite3.connect(path)) as db:
            return db.execute(sql,args).fetchall()

    def state(item):
        return db_read("SELECT state,current_version,last_used FROM item WHERE id=?", (item,))[0]

    def visible(project=A, runtime="codex", flag="yes"):
        return set(run("visible", project, runtime, flag).splitlines())

    def prepare_version(item, number, evidence, category="persistent"):
        with closing(sqlite3.connect(path)) as db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("INSERT INTO version VALUES(?,?,?,?,'reason','fixture','pass','user',1)",
                       (item, number, f"versions/{item}-{number}.md", DIGEST))
            db.execute("INSERT INTO support VALUES(?,?,?,'for')", (item,number,evidence))
            db.execute("INSERT INTO support_fact VALUES(?,?,?,'user',?,1,1,1)",
                       (item,number,evidence,category))
            db.commit()

    # Current request beats remembered Project/Global defaults; fixed safety and
    # authoritative Wiki beat lower-level memory. Same level disagreement is withheld.
    assert run("priority","4","bun","yes","5","pnpm","yes") == "bun"
    assert run("priority","1","npm","yes","4","bun","yes","5","pnpm","yes") == "npm"
    assert run("priority","0","deny","yes","1","npm","yes") == "deny"
    assert run("priority","2","project-guidance","yes","3","wiki","yes","4","old","yes") == "project-guidance"
    assert run("priority","3","wiki","yes","4","stale","yes") == "wiki"
    assert run("priority","4","bun","yes","4","npm","yes","5","pnpm","yes") == ""
    assert run("priority","4","candidate","no","5","pnpm","yes") == "pnpm"
    assert run("priority","4","inactive","no") == ""
    assert run("priority","4","bun","yes","4","bun","yes") == "bun"

    before = visible()
    for item in ("pref-persistent","pref-two","global-approved","correction","procedure","failure","p-standing","decision"):
        assert item not in before
        assert run("activate",A,"codex",item,"1","10") == "changed"
        assert run("activate",A,"codex",item,"1","10") == "same"
    assert run("activate",A,"codex","validation-pending","1","10") == "same"
    assert run("activate",A,"codex","global-unapproved","1","10") == "same"
    assert "global-approved" in visible()
    assert "global-approved" not in visible(flag="no")
    assert "pref-persistent" not in visible(project=B)
    run("activate",B,"codex","pref-persistent","1","10",okay=False)

    assert state("pref-persistent") == ("active",1,None)
    visible()
    assert state("pref-persistent") == ("active",1,None)
    run("use",A,"codex","pref-persistent","11",okay=False)
    assert run("activity",A,"11") == "changed"
    assert run("activity",A,"11") == "same"
    assert run("use",A,"codex","pref-persistent","11") == "changed"
    assert run("use",A,"codex","pref-persistent","11") == "same"
    assert state("pref-persistent") == ("active",1,11)

    assert run("conflict",A,"codex","exception","pref-persistent","global-approved","12") == "same"
    assert run("conflict",A,"codex","runtime-exception","pref-persistent","a","12") == "same"
    assert run("conflict",A,"codex","same-scope","pref-persistent","pref-two","12") == "changed"
    assert run("conflict",A,"codex","same-scope","pref-two","pref-persistent","12") == "same"
    assert state("pref-persistent")[0] == state("pref-two")[0] == "conflicted"
    assert not {"pref-persistent","pref-two"} & visible()
    # A conflicted version cannot be activated again; new votes must not be
    # attached to it and thereby consumed before the selected new candidate.
    run("record-fact",A,"codex","pref-persistent","1","a5","persistent",okay=False)
    assert run("record-fact",A,"codex","pref-persistent","1","a","persistent") == "existing"
    prepare_version("pref-persistent",2,"a5")
    prepare_version("pref-persistent",3,"a8")
    run("restore",A,"codex","pref-persistent","2","13","yes",okay=False)
    run("resolve",A,"codex","same-scope","pref-persistent","2","13","no",okay=False)
    assert run("resolve",A,"codex","same-scope","pref-persistent","2","13","yes") == "changed"
    assert run("resolve",A,"codex","same-scope","pref-persistent","2","13","yes") == "same"
    assert state("pref-persistent")[:2] == ("candidate",2)
    assert state("pref-two")[0] == "superseded"
    assert not {"pref-persistent","pref-two"} & visible()
    run("activate",A,"codex","pref-persistent","1","14",okay=False)
    run("activate",A,"codex","pref-persistent","3","14",okay=False)
    assert state("pref-persistent")[:2] == ("candidate",2)
    assert "pref-persistent" not in visible()
    assert run("activate",A,"codex","pref-persistent","2","14") == "changed"
    # Later writes to an activated historical version may not change the
    # exact current version's eligibility or its persisted visible state.
    for _ in range(2):
        run("record-fact",A,"codex","pref-persistent","1","a5","persistent",okay=False)
    assert run("record-fact",A,"codex","pref-persistent","1","a","persistent") == "existing"
    assert run("activation",A,"codex","pref-persistent","2") == "eligible"
    assert "pref-persistent" in visible()
    assert db_read("SELECT evidence_id FROM support WHERE item_id='pref-persistent' AND number=1") == [("a",)]
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        for sql in (
            "UPDATE item SET current_version=1 WHERE id='pref-persistent'",
            "UPDATE item SET current_version=NULL WHERE id='pref-persistent'",
            "INSERT INTO support VALUES('pref-persistent',1,'a8','for')",
        ):
            try:
                db.execute(sql)
                db.commit()
            except sqlite3.IntegrityError:
                db.rollback()
            else:
                raise AssertionError("historical pointer or support changed")

    prepare_version("pref-two",2,"a5")
    prepare_version("pref-two",3,"a8")
    assert run("restore",A,"codex","pref-two","2","14","yes") == "changed"
    assert "pref-two" not in visible()
    run("activate",A,"codex","pref-two","3","15",okay=False)
    assert state("pref-two")[:2] == ("candidate",2)
    assert run("activate",A,"codex","pref-two","2","15") == "changed"
    run("supersede",A,"codex","pref-two","16","no",okay=False)
    assert run("supersede",A,"codex","pref-two","16","yes") == "changed"
    assert state("pref-two")[0] == "superseded"

    # A linked third opposition is suppressed too; a partial group approval
    # cannot reactivate a winner while a connected conflict remains unresolved.
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        for item,eid in (("multi1","a"),("multi2","a4"),("multi3","a5")):
            db.execute("INSERT INTO item(id,project_id,runtime,kind) VALUES(?,?,'shared','preference')",(item,A))
            db.execute("INSERT INTO version VALUES(?,1,?,?,'reason','fixture','pass','user',1)",(item,f"versions/{item}.md",DIGEST))
            db.execute("INSERT INTO support VALUES(?,1,?,'for')",(item,eid))
            db.execute("INSERT INTO support_fact VALUES(?,1,?,'user','persistent',1,1,1)",(item,eid))
        db.commit()
    for item in ("multi1","multi2","multi3"):
        assert run("activate",A,"codex",item,"1","20") == "changed"
    assert run("conflict",A,"codex","multi-a","multi1","multi2","21") == "changed"
    assert run("conflict",A,"codex","multi-b","multi2","multi3","22") == "changed"
    assert not {"multi1","multi2","multi3"} & visible()
    prepare_version("multi1",2,"a8")
    run("resolve",A,"codex","multi-a","multi1","2","23","yes",okay=False)
    assert run("resolve-group",A,"codex","multi1","2","23","yes","multi-a","multi-b") == "changed"
    assert run("resolve-group",A,"codex","multi1","2","23","yes","multi-a","multi-b") == "same"
    assert state("multi1")[:2] == ("candidate",2)
    assert state("multi2")[0] == state("multi3")[0] == "superseded"
    assert run("activate",A,"codex","multi1","2","24") == "changed"
    assert "multi1" in visible()

    # Only projects whose generalized facts actually qualify can age a Global memory.
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        db.execute("INSERT INTO support VALUES('global-verified-project',1,'d','for')")
        db.execute("INSERT INTO support_fact VALUES('global-verified-project',1,'d','model','ordinary',1,1,1)")
        db.executemany("INSERT INTO project_day VALUES(?,?)", [(C,d) for d in range(11,111)])
        db.commit()
    assert run("activate",A,"codex","global-verified-project","1","10") == "changed"
    assert run("archive-idle",A,"codex","global-verified-project","500") == "same"

    # Inactivity measures observed project days, not calendar gaps.
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        db.executemany("INSERT INTO project_day VALUES(?,?)",[(A,d) for d in range(12,100)])
        db.commit()
    assert run("use",A,"codex","procedure","90") == "changed"
    assert run("archive-idle",A,"codex","correction","500") == "same"  # 89 activity days
    assert run("archive-idle",A,"codex","procedure","500") == "same"
    assert run("activity",A,"501") == "changed"
    assert run("archive-idle",A,"codex","correction","501") == "changed" # 90
    assert run("archive-idle",A,"codex","global-verified-project","501") == "changed"
    assert "correction" not in visible()
    assert run("archive-idle",A,"codex","procedure","501") == "same"   # last actual use reset
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        db.executemany("INSERT INTO project_day VALUES(?,?)",[(A,d) for d in range(502,582)])
        db.commit()
    assert run("archive-idle",A,"codex","procedure","581") == "changed"
    assert run("archive-idle",A,"codex","failure","581") == "same"     # 170 days
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        db.executemany("INSERT INTO project_day VALUES(?,?)",[(A,d) for d in range(582,591)])
        db.commit()
    assert run("archive-idle",A,"codex","failure","590") == "same"     # 179
    assert run("activity",A,"591") == "changed"
    assert run("archive-idle",A,"codex","failure","591") == "changed"  # 180
    for item in ("pref-persistent","p-standing","decision"):
        assert run("archive-idle",A,"codex",item,"900") == "same"
        assert state(item)[0] == "active"
    # Explicit restoration creates a new candidate and never silently injects.
    prepare_version("correction",2,"a5",category="direct_correction")
    assert run("restore",A,"codex","correction","2","592","yes") == "changed"
    assert "correction" not in visible()
    assert run("activate",A,"codex","correction","2","593") == "changed"

    # Opposing evidence arriving in an old incident immediately suppresses injection.
    assert run("opposition",A,"codex","pref-persistent","2","a3","700") == "changed"
    assert state("pref-persistent")[0] == "conflicted"
    assert "pref-persistent" not in visible()
    # Loss of a qualifying vote demotes to candidate, preserving all history.
    assert run("invalidate",A,"codex","a5",str(701*86400),"incorrect") == "changed"
    assert run("invalidate",A,"codex","a5",str(701*86400),"incorrect") == "same"
    assert state("correction")[0] == "candidate"
    assert "correction" not in visible()
    assert db_read("SELECT summary FROM evidence WHERE id='a5'") == [("synthetic fact",)]
    run("invalidate",B,"codex","a5",str(701*86400),"incorrect",okay=False)

    # Calendar retention is separate from activity-based item archiving.
    since=86400
    run("model-error",A,"err-fixture","1","timeout")
    run("retention",A,str(30*since))
    assert db_read("SELECT error_id FROM model_error_archive") == []
    run("retention",A,str(30*since+1))
    assert db_read("SELECT error_id FROM model_error_archive") == [("err-fixture",)]
    run("retention",A,str(180*since))
    assert db_read("SELECT evidence_id FROM evidence_archive") == []
    run("retention",A,str(180*since+1))
    archived=db_read("SELECT evidence_id FROM evidence_archive ORDER BY evidence_id")
    assert archived and ("b",) not in archived and ("a",) in archived
    run("retention",A,str(181*since))
    assert db_read("SELECT evidence_id FROM evidence_archive ORDER BY evidence_id") == archived
    assert run("evidence",A,"codex") == ""
    assert run("evidence",B,"codex") == "b\n"
    assert db_read("SELECT summary FROM evidence WHERE id='a'") == [("A private",)]
    assert db_read("SELECT category FROM model_error WHERE id='err-fixture'") == [("timeout",)]
    print("T06: priority, scoped conflict, candidate revalidation, activity age, invalidation, retention verified")


def check(root):
    build(root)
    env = {"HOME": str(root), "PATH": os.defpath}

    def run(*args, okay=True, code=None):
        result = subprocess.run([root / "skillforge", *args], cwd=root, env=env,
                                capture_output=True, timeout=10)
        assert (result.returncode == 0) == okay, (args, result.returncode, result.stderr)
        if code is not None:
            assert result.returncode == code, (args, result.returncode, result.stderr)
        if not okay:
            assert not result.stdout, result.stdout
        return result.stdout.decode()

    run("init")
    assert run("offset", "0") == "00000000000000000000"
    assert run("offset", "18446744073709551615") == "18446744073709551615"
    run("offset", "18446744073709551616", okay=False)

    path = root / "m2.sqlite"
    run("register", A, "/fixture/a")
    run("register", B, "/fixture/b")
    run("register", C, "/fixture/a", okay=False)
    run("register", C, "/fixture/../b", okay=False)
    for sid, project, runtime in [("sa", A, "codex"), ("sb", B, "codex"), ("sc", A, "claude_code")]:
        run("session", sid, project, runtime, "same", "5")
    run("session", "dup", A, "codex", "same", "5", okay=False)
    body = root / "fixture.md"
    body.write_bytes(b"fixture body")
    before = hashlib.sha256(body.read_bytes()).digest()
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA foreign_keys=ON")
        db.executemany("INSERT INTO event VALUES(?,?, 'task','incident')",
                       [("ea", A), ("eb", B)])
        db.executemany("INSERT INTO evidence VALUES(?,?,?,?,?,1)", [
            ("a", A, "sa", "ea", "A private"),
            ("b", B, "sb", "eb", "B private"),
            ("c", A, "sc", "ea", "C private"),
        ])
        for item, scope, project, runtime, state, approval in [
            ("a", "project", A, "codex", "active", 0),
            ("b", "project", B, "shared", "active", 0),
            ("c", "project", A, "claude_code", "active", 0),
            ("s", "project", A, "shared", "active", 0),
            ("g", "global", None, "shared", "active", 1),
            ("p", "global", None, "shared", "candidate", 0),
        ]:
            db.execute("INSERT INTO item VALUES(?,?,?,?, 'principle','candidate',?,NULL,NULL)",
                       (item, scope, project, runtime, approval))
            db.execute("INSERT INTO version VALUES(?,1,?,?,'reason','fixture','pass','user',1)",
                       (item, f"versions/{item}.md", DIGEST))
            db.execute("UPDATE item SET state=?,current_version=1 WHERE id=?", (state, item))
        db.executemany("INSERT INTO support VALUES(?,1,?,?)",
                       [("a", "a", "for"), ("s", "c", "against"),
                        ("g", "a", "for"), ("g", "b", "for")])
        db.commit()

        def rejected(sql, args=()):
            try:
                db.execute(sql, args)
                db.commit()
            except sqlite3.IntegrityError:
                db.rollback()
                return
            raise AssertionError("invalid operation accepted")

        rejected("INSERT INTO project VALUES(?,?,NULL,1)", (C, "/fixture/a"))
        rejected("INSERT INTO session VALUES('dup',?,'codex','same','00000000000000000005','done')", (A,))
        rejected("INSERT INTO evidence VALUES('dup',?,'sa','ea','duplicate',1)", (A,))
        rejected("INSERT INTO evidence VALUES('cross',?,'sa','eb','cross',1)", (A,))
        rejected("INSERT INTO evidence VALUES('orphan',?,'missing','ea','orphan',1)", (A,))
        rejected("INSERT INTO support VALUES('a',1,'b','for')")
        rejected("INSERT INTO support VALUES('a',1,'c','for')")
        rejected("INSERT INTO support VALUES('a',1,'a','against')")
        rejected("UPDATE evidence SET project_id=?,session_id='sb',event_id='eb' WHERE id='a'", (B,))
        rejected("UPDATE event SET project_id=? WHERE id='ea'", (B,))
        rejected("UPDATE project SET common_dir='/fixture/new' WHERE id=?", (A,))
        db.execute("PRAGMA recursive_triggers=OFF")
        assert db.execute("PRAGMA recursive_triggers").fetchone() == (0,)
        rejected("INSERT OR REPLACE INTO project SELECT id,'/fixture/replaced',railcat_id,registered_at FROM project WHERE id=?", (A,))
        rejected("INSERT OR REPLACE INTO event SELECT id,project_id,'changed',incident_key FROM event WHERE id='ea'")
        rejected("DELETE FROM support WHERE item_id='a'")
        for sql in [
            "INSERT OR REPLACE INTO support(rowid,item_id,number,evidence_id,polarity) SELECT rowid,'s',1,'a','for' FROM support WHERE item_id='a'",
            "UPDATE OR REPLACE support SET rowid=(SELECT rowid FROM support WHERE item_id='a') WHERE item_id='s'",
        ]:
            try:
                db.execute(sql)
            except sqlite3.OperationalError as error:
                assert "rowid" in str(error), error
            else:
                db.rollback()
                raise AssertionError("implicit rowid operation accepted")
        for table in ("project", "session", "event", "evidence", "item", "version", "support", "support_fact"):
            try:
                db.execute(f"SELECT rowid FROM {table}")
            except sqlite3.OperationalError as error:
                assert "rowid" in str(error), error
            else:
                raise AssertionError("implicit rowid present")

        rejected("INSERT OR REPLACE INTO session SELECT id,project_id,runtime,source_id,'00000000000000000001',result FROM session WHERE id='sa'")
        rejected("INSERT OR REPLACE INTO session SELECT 'sa-replaced',project_id,runtime,source_id,'00000000000000000001',result FROM session WHERE id='sa'")
        rejected("INSERT OR REPLACE INTO version SELECT item_id,number,'changed.md',digest,reason,model,verdict,actor,created_at FROM version WHERE item_id='a'")
        rejected("INSERT OR REPLACE INTO item SELECT id,'global',NULL,runtime,kind,state,1,current_version,last_used FROM item WHERE id='a'")
        rejected("INSERT OR REPLACE INTO evidence SELECT id,project_id,session_id,event_id,'changed',observed_at FROM evidence WHERE id='a'")
        rejected("INSERT OR REPLACE INTO support SELECT item_id,number,evidence_id,'against' FROM support WHERE item_id='a'")
        rejected("UPDATE version SET digest=? WHERE item_id='a'", ("0" * 64,))
        rejected("DELETE FROM version WHERE item_id='a'")
        rejected("UPDATE item SET current_version=2 WHERE id='a'")
        rejected("UPDATE item SET state='active' WHERE id='p'")
        rejected("INSERT INTO version VALUES('a',2,'../escape',?,'reason','fixture','pass','user',1)", (DIGEST,))
        # Unreferenced identities cannot be deleted and reinserted either.
        db.execute("INSERT INTO project VALUES(?,?,NULL,1)", (C, "/fixture/c"))
        db.commit()
        rejected("DELETE FROM project WHERE id=?", (C,))
        db.execute("INSERT INTO session VALUES('sd',?,'codex','fresh','00000000000000000005','done')", (C,))
        db.execute("INSERT INTO event VALUES('ec',?,'task','incident')", (C,))
        db.execute("INSERT INTO item(id,project_id,runtime,kind) VALUES('orphan',?,'shared','principle')", (C,))
        db.commit()
        rejected("DELETE FROM session WHERE id='sd'")
        rejected("DELETE FROM event WHERE id='ec'")
        rejected("DELETE FROM item WHERE id='orphan'")
        db.execute("INSERT INTO evidence VALUES('d',?,'sd','ec','unreferenced',1)", (C,))
        db.commit()
        rejected("DELETE FROM evidence WHERE id='d'")
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []

    # Separate processes: no mixed SQLite/bsqlite handles for the same inode.
    run("replace-probe")
    run("init", okay=False)
    assert run("visible", A, "codex", "no") == "a\ns\n"
    assert run("visible", A, "codex", "yes") == "a\ng\ns\n"
    assert run("visible", A, "claude_code", "no") == "c\ns\n"
    assert run("visible", B, "codex", "yes") == "b\ng\n"
    assert run("evidence", A, "codex") == "a\n"
    assert run("evidence", A, "claude_code") == "c\n"
    assert run("evidence", B, "codex") == "b\n"
    run("visible", D, "codex", "yes", okay=False)
    run("evidence", A, "unknown", okay=False)
    run("advance", A, "codex", "same", "18446744073709551615")
    run("advance", A, "codex", "same", "18446744073709551615")
    run("advance", A, "codex", "same", "4", okay=False)
    with closing(sqlite3.connect(path)) as db:
        assert db.execute("SELECT path,digest FROM version WHERE item_id='a'").fetchall() == [("versions/a.md", DIGEST)]
        assert db.execute("SELECT scope,project_id FROM item WHERE id='a'").fetchall() == [("project", A)]
        assert db.execute("SELECT summary FROM evidence WHERE id='a'").fetchall() == [("A private",)]
        assert db.execute("SELECT polarity FROM support WHERE item_id='a'").fetchall() == [("for",)]
        assert db.execute("SELECT id,offset FROM session ORDER BY id").fetchall() == [
            ("sa", "18446744073709551615"), ("sb", "00000000000000000005"),
            ("sc", "00000000000000000005"), ("sd", "00000000000000000005"),
        ]
        for mode in ("IMMEDIATE", "EXCLUSIVE"):
            db.execute("BEGIN " + mode)
            run("advance", B, "codex", "same", "6", okay=False, code=4)
            db.rollback()
    check_activation(path, run)
    check_lifecycle(path, run)
    # Existing source and version file stay untouched. Incomplete schema rejects reads.
    with closing(sqlite3.connect(path)) as db:
        db.execute("DROP TRIGGER support_project_insert")
        db.commit()
    run("visible", A, "codex", "yes", okay=False)
    assert hashlib.sha256(body.read_bytes()).digest() == before
    # A corrupt database never reports access success or replaces the file.
    path.write_bytes(b"not a database")
    run("visible", A, "codex", "yes", okay=False)
    assert path.read_bytes() == b"not a database"
    print("M2 storage: scope/runtime isolation, FK, deduplication, offset, immutable versions, lock and schema guards verified")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-m2-", dir="/tmp") as tmp:
        check(Path(tmp).resolve())
