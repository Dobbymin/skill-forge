"""Private M1 rehearsal coordinator. There is no command accepting a live registry."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import stat
import subprocess
import sys
import tomllib
from contextlib import contextmanager

HERE = Path(__file__).resolve().parent
SHELVES = ("drafts", "active", "retired", "replaced")
SCOPES = (".claude", ".agents")
J = lambda x: json.dumps(x, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)
H = lambda b: hashlib.sha256(b).hexdigest()


def need(ok, why):
    if not ok:
        raise ValueError(why)


def data(path):
    def unique(pairs):
        d = dict(pairs)
        need(len(d) == len(pairs), "duplicate key")
        return d
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def tree(directory):
    out = {}
    def visit(p):
        m = p.lstat()
        k = str(p.relative_to(directory))
        if stat.S_ISLNK(m.st_mode):
            out[k] = ("link", os.readlink(p))
        elif stat.S_ISDIR(m.st_mode):
            out[k] = ("dir",)
            for child in p.iterdir():
                visit(child)
        else:
            need(stat.S_ISREG(m.st_mode) and m.st_nlink == 1, "not a private regular file")
            out[k] = ("file", H(p.read_bytes()))
    visit(directory)
    return out


def config(global_=None, project=None, cli=None):
    out = {"learning": {"enabled": False, "auto_apply": False, "max_sessions_per_day": 10},
           "memory": {"context_tokens": 5000, "evidence_retention_days": 180},
           "runtimes": {"claude_code": False, "codex": False, "antigravity": False},
           "wiki": {"incremental": True},
           "privacy": {"allow_cross_provider": False, "allow_paid_api": False},
           "allow": []}
    for pos, layer in enumerate((global_, project, cli)):
        if layer is None:
            continue
        need(type(layer) is dict and layer.keys() <= out.keys(), "unknown config section")
        for section, values in layer.items():
            if section == "allow":
                need(type(values) is list and all(type(x) is str and x for x in values), "allow type")
                out["allow"] = sorted(set(values) if pos == 0 else set(out["allow"]).intersection(values))
                continue
            current = out[section]
            need(type(values) is dict and values.keys() <= current.keys(), "unknown config key")
            for key, value in values.items():
                limit = current[key]
                need(type(value) is type(limit), "config value type")
                if type(value) is bool:
                    current[key] = value if pos == 0 else limit and value
                else:
                    need(value >= 0, "negative config limit")
                    current[key] = min(limit, value)
    return out


def preflight(idx):
    need(type(idx) is dict and idx.get("version") == 1 and type(idx["version"]) is int, "unknown v1")
    for e in idx["sessions"].values():
        need(set(e) == {"offset", "decision"}, "unknown session")
        keys = {"skip": {"reason"}, "create": {"name", "description", "content"},
                "patch": {"target_skill", "diff_summary", "updated_content"}, "reinforce": {"draft"}}
        d = e["decision"]
        need(set(d) == {"action"} | keys[d["action"]], "unknown decision")
    for shelf in SHELVES:
        for d in idx.get(shelf, {}).values():
            need(len(d["evidence"]) == len(set(d["evidence"])), "duplicate vote")
    q = idx.get("quarantined_legacy", [])
    need(len(q) == len(set(q)), "duplicate quarantine")


@contextmanager
def locked(p):
    fd = os.open(p, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def env(root):
    return {"PATH": os.defpath, "HOME": str(root), "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull, "TMPDIR": str(root)}


def oracle(root, rust, mode):
    subprocess.run([rust, "--exact", "m1_tests::rehearsal", "--ignored"], cwd=root,
                   env=dict(env(root), FORGE_M1_STORE=mode), stdout=subprocess.DEVNULL,
                   timeout=20, check=True)
    return data(root / "oracle.json")


def syncdir(p):
    fd = os.open(p, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def pause(want, now):
    if want == now:
        print("READY", flush=True)
        sys.stdin.buffer.read(1)
        raise RuntimeError("unexpected resume")


def rows(idx, views, src, copy, settings):
    result = {t: [] for t in ("project","session","event","evidence","item","version","support","install","setting","search")}
    result["project"].append(("v1", idx["version"]))
    result["setting"] = [("v1", k, J(v)) for k,v in settings.items()]
    for id_, e in idx["sessions"].items():
        result["session"].append((id_, "v1", str(e["offset"]), int(id_ in idx.get("quarantined_legacy", []))))
        result["event"].append((id_, J(e["decision"])))
    bodies, evidence = {}, set()
    valid_files = {"store/state.json"} | ({"global/config.toml", "repo/config.toml"} & copy.keys())
    for shelf in SHELVES:
        for name,d in idx.get(shelf, {}).items():
            key = shelf + "/" + name
            body = views[key].encode()
            digest = H(body)
            path = "versions/" + digest + ".md"
            bodies[path] = body
            result["item"].append((key, "v1", shelf, name))
            result["version"].append((key,key,path,digest,d["description"],d["content"],J(d.get("patch"))))
            result["search"].append((key, d["content"]))
            for sid in d["evidence"]:
                evidence.add(sid)
                result["support"].append((key,sid))
            if shelf not in ("drafts","active"):
                continue
            area = "skills" if shelf == "active" else "_drafts"
            rel = f"store/{area}/{name}"
            valid_files.add(rel + "/SKILL.md")
            if shelf == "active" and name in idx.get("installed", {}):
                location = idx["installed"][name]
                need(location == str(src / "repo"), "unexpected installed project")
                for scope in SCOPES:
                    link = f"repo/{scope}/skills/{name}"
                    target = str(src / rel)
                    need(copy.get(link) == ("link", target), "installed link mismatch")
                    result["install"].append((key,scope,location,target))
                    valid_files.add(link)
            need(copy.get(rel + "/SKILL.md") == ("file",digest), "missing/edited view")
    result["evidence"] = [(i,) for i in evidence]
    need({p for p,x in copy.items() if x != ("dir",)} == valid_files, "unknown/missing source file")
    return result, bodies


def verify(stage, tables, bodies):
    listing = tree(stage)
    need(set(listing) == {".","versions","m1.sqlite",*bodies}, "unexpected published file")
    need(listing["m1.sqlite"][0] == "file" and listing["versions"] == ("dir",), "bad destination")
    for p,b in bodies.items():
        need(listing[p] == ("file",H(b)), "version hash")
    with sqlite3.connect((stage / "m1.sqlite").as_uri()+"?mode=ro", uri=True) as db:
        need(db.execute("pragma integrity_check").fetchall() == [("ok",)], "integrity")
        need(not db.execute("pragma foreign_key_check").fetchall(), "foreign keys")
        for t, expected in tables.items():
            actual = db.execute("select * from "+t).fetchall()
            need(sorted(actual) == sorted(expected), t + " mismatch")
        need(not db.execute("select id from job").fetchall(), "unexpected job")
        # Independent native SQLite tokenization, not substring or Python word splitting.
        with sqlite3.connect(":memory:") as ref:
            ref.execute("create virtual table search using fts5(version_id,body)")
            ref.executemany("insert into search values(?,?)", tables["search"])
            query = "select version_id from search where body match '배포' order by version_id"
            need(db.execute(query).fetchall() == ref.execute(query).fetchall(), "FTS mismatch")


def migrate(root, rust, point="", cli=None):
    need(root.parent == Path("/tmp").resolve() and root.name.startswith("forge-m1-") and
         stat.S_IMODE(root.lstat().st_mode) == 0o700 and root.resolve() == root, "not isolated")
    m = root.stat()
    need((root/"guard").read_text() == f"{m.st_dev}:{m.st_ino}", "guard")
    src, clone, stage, dest = (root/n for n in ("source","copy","stage","v2"))
    need(stat.S_ISDIR(src.lstat().st_mode), "indirect fixture root")
    with locked(root), locked(src/"store"):
        before = tree(src)
        for p in (clone,stage):
            if p.exists():
                shutil.rmtree(p)
        for p in ("store","repo","global"):
            need(before.get(p) == ("dir",), "bad source directory")
        for p,kind in before.items():
            if kind[0] == "link":
                parts = Path(p).parts
                need(len(parts)==4 and parts[:1]==("repo",) and parts[1] in SCOPES and parts[2]=="skills", "unexpected symlink")
        shutil.copytree(src, clone, symlinks=True)
        ix = clone/"store/state.json"
        preflight(data(ix))
        pending = clone/"store/draft-transaction.json"
        if pending.exists():
            j = data(pending)
            need(set(j)=={"before","after"}, "unknown pending")
            for v in j.values():
                preflight(v)
        result = oracle(root, rust, "recover")
        recovered = tree(clone)
        layers = []
        for p in ("global/config.toml","repo/config.toml"):
            if p in recovered:
                need(recovered[p][0] == "file", "invalid config")
                layers.append(tomllib.loads((clone/p).read_text()))
            else:
                layers.append({})
        settings = config(*layers, cli)
        tables,bodies = rows(result["index"],result["views"],src,recovered,settings)
        pause(point,"recovered")
        if dest.exists():
            verify(dest,tables,bodies)
            return
        stage.mkdir(mode=0o700)
        (stage/"versions").mkdir()
        for p,b in bodies.items():
            with (stage/p).open("xb") as f:
                f.write(b); f.flush(); os.fsync(f.fileno())
        syncdir(stage/"versions")
        pause(point,"files")
        # All SQL names are constants. Encode UTF-8 text, including newlines, as one literal.
        def literal(v):
            return str(v) if type(v) is int else "CAST(X'"+v.encode().hex()+"' AS TEXT)"
        sql = (HERE/"schema.sql").read_text()
        for t,entries in tables.items():
            for row in entries:
                sql += "INSERT INTO "+t+" VALUES("+",".join(map(literal,row))+");\n"
        (stage/"plan.sql").write_text(sql)
        (stage/"m1.fixture").write_text("synthetic M1\n")
        mode = "transaction" if point=="transaction" else "import"
        subprocess.run([root/"driver",mode],cwd=stage,env=env(root),timeout=30,check=True)
        (stage/"plan.sql").unlink()
        (stage/"m1.fixture").unlink()
        pause(point,"committed")
        verify(stage,tables,bodies)
        with (stage/"m1.sqlite").open("rb") as f:
            os.fsync(f.fileno())
        syncdir(stage)
        need(tree(src)==before, "source changed")
        os.rename(stage,dest)
        syncdir(root)
        pause(point,"published")
