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
                         ("schema.sql", "schema.sql")):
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
        for table in ("project", "session", "event", "evidence", "item", "version", "support"):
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
