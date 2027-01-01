"""Synthetic-only M1 gate; Python 3.11+ for tomllib. Never takes a real v1 store."""
import copy
import json
import stat
import os
from pathlib import Path
import selectors
import shutil
import signal
import sqlite3
import subprocess
import sys

if sys.version_info < (3, 11):
    sys.exit("M1 rehearsal requires Python 3.11+ (tomllib)")
REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO/"blood"/"m1"))
from rehearsal import H, J, SCOPES, SHELVES, config, data, env, locked, migrate, need, oracle, tree

ROOT = Path(sys.argv[1])
RUST = sys.argv[2]


def driver():
    pkg = ROOT/"package"
    pkg.mkdir()
    src = REPO/"blood"
    (pkg/"main.blood").write_bytes((src/"m1/driver.blood.in").read_bytes())
    manifest = (src/"package.blood").read_text().replace('deps: [Dep { name: "regex", source: .Blood }]', 'deps: [Dep { name: "regex", source: .Blood }, Dep { name: "bsqlite", source: .Blood, caps: [.Clock, .Fs, .Random, .Stdio] }]', 1)
    manifest = "\n".join(s for s in manifest.splitlines() if "test_deps:" not in s)
    (pkg/"package.blood").write_text(manifest+"\n")
    (pkg/"package.lock").write_text((src/"package.lock").read_text().replace("      test_only: true\n",""))
    subprocess.run(["blood","build","--frozen"],cwd=pkg,check=True,timeout=900)
    (pkg/"skillforge").rename(ROOT/"driver")


def fixture():
    src = ROOT/"source"
    if src.exists():
        shutil.rmtree(src)
    for d in ("store","repo","global"):
        (src/d).mkdir(parents=True)
    ids = [f"00000000-0000-4000-8000-{n:012x}" for n in range(5)]
    def draft(text, sid):
        return {"description":"합성 설명", "content":text, "patch":None, "evidence":[sid]}
    def md(d):
        return ('---\nname: "check"\ndescription: "합성 설명"\nevidence: '+J(d["evidence"])+"\n---\n"+d["content"]+"\n")
    active = draft("배포 전 점검",ids[0])
    old = draft("이전 절차",ids[0])
    proposed = draft("배포 후 점검",ids[1])
    proposed["patch"] = {"base":md(active),"summary":"점검 수정"}
    retired = draft("은퇴한 절차",ids[2])
    sessions = {sid:{"offset":i+1,"decision":{"action":"skip","reason":""}} for i,sid in enumerate(ids)}
    sessions[ids[0]]["decision"] = {"action":"create","name":"check","description":active["description"],"content":active["content"]}
    sessions[ids[1]]["decision"] = {"action":"patch","target_skill":"check","diff_summary":"점검 수정","updated_content":proposed["content"]}
    sessions[ids[3]]["offset"] = 2**64-1
    idx = {"version":1,"sessions":sessions,"quarantined_legacy":[ids[4]],"drafts":{"check":proposed},
           "active":{"check":active},"installed":{"check":str(src/"repo")},"retired":{"check~2":retired},
           "replaced":{"check":old}}
    (src/"store/state.json").write_text(J(idx))
    for area,d in (("skills",active),("_drafts",proposed)):
        dest = src/"store"/area/"check"
        dest.mkdir(parents=True)
        (dest/"SKILL.md").write_text(md(d))
    for scope in SCOPES:
        dest = src/"repo"/scope/"skills"
        dest.mkdir(parents=True)
        (dest/"check").symlink_to(src/"store/skills/check")
    return idx


def launch(phase="", code=0):
    cmd = [sys.executable,"-IB",__file__,ROOT,RUST,"child",phase]
    r = subprocess.run(cmd,env=env(ROOT),stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=40)
    if r.returncode != code:
        raise AssertionError(r.stderr.decode(errors="replace"))
    return r


def interrupt(phase):
    cmd = [sys.executable,"-IB",__file__,ROOT,RUST,"child",phase]
    with subprocess.Popen(cmd,env=env(ROOT),start_new_session=True,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as p:
        try:
            with selectors.DefaultSelector() as s:
                s.register(p.stdout,selectors.EVENT_READ)
                need(s.select(25) and p.stdout.readline()==b"READY\n", "missing checkpoint "+phase)
            if phase=="published":
                need((ROOT/"v2/m1.sqlite").is_file(),"missing commit")
            else:
                need(not (ROOT/"v2").exists(),"partial publication")
        finally:
            os.killpg(p.pid,signal.SIGKILL)
            p.wait(timeout=5)


def roundtrip(idx):
    db = sqlite3.connect((ROOT/"v2/m1.sqlite").as_uri()+"?mode=ro",uri=True)
    try:
        rebuilt = {s:{} for s in SHELVES}
        rebuilt.update(installed={},sessions={},quarantined_legacy=[])
        [(rebuilt["version"],)] = db.execute("select v1_version from project")
        for sid,off,q,decision in db.execute("select id,offset,quarantined,decision from session join event on session_id=id"):
            rebuilt["sessions"][sid] = {"offset":int(off),"decision":json.loads(decision)}
            if q:
                rebuilt["quarantined_legacy"].append(sid)
        for shelf,n,v,path,digest,desc,content,patch in db.execute("select shelf,name,version.id,path,digest,description,content,patch from item join version on item.id=item_id"):
            e = [r[0] for r in db.execute("select evidence_id from support where version_id=? order by evidence_id",(v,))]
            rebuilt[shelf][n] = {"description":desc,"content":content,"patch":json.loads(patch),"evidence":e}
            body = (ROOT/"v2"/path).read_bytes()
            assert path == f"versions/{H(body)}.md" and H(body)==digest
            if shelf=="active":
                links = list(db.execute("select scope,root,target from install where item_id=?",(v,)))
                assert {x[0] for x in links}==set(SCOPES)
                for scope,root,target in links:
                    link = Path(root)/scope/"skills"/n
                    assert link.readlink()==Path(target) and (link/"SKILL.md").read_bytes()==body
                    rebuilt["installed"][n] = root
        assert rebuilt==idx
    finally:
        db.close()


def interop():
    d = ROOT/"interop"
    d.mkdir()
    (d/"m1.fixture").write_text("synthetic M1\n")
    path = d/"m1.sqlite"
    w = sqlite3.connect(path, timeout=0)
    assert w.execute("pragma journal_mode=wal").fetchone()==("wal",)
    w.executescript("create table probe(id integer primary key,label text); create table child(id integer references probe);")
    w.close()
    # Exit with committed pages still in WAL and a second transaction uncommitted.
    code = ("import sqlite3,os; d=sqlite3.connect('m1.sqlite'); d.execute('pragma wal_autocheckpoint=0');"
            "d.execute(\"insert into probe values(7,'한글')\"); d.commit();"
            "d.execute(\"insert into probe values(8,'미커밋')\"); os._exit(23)")
    assert subprocess.run([sys.executable,"-I","-c",code],cwd=d,env=env(ROOT),timeout=10).returncode==23
    assert (d/"m1.sqlite-wal").stat().st_size>32
    def run():
        return subprocess.run([ROOT/"driver","interop"],cwd=d,env=env(ROOT),timeout=15).returncode
    assert run()==0
    db = sqlite3.connect(path)
    try:
        assert db.execute("select * from child").fetchall()==[(7,)]
        assert db.execute("select id from probe").fetchall()==[(7,)]
        db.execute("begin immediate")
        assert run()!=0
        db.rollback()
        assert db.execute("select * from child").fetchall()==[(7,)]
    finally:
        db.close()


def check():
    need(ROOT.resolve()==ROOT and ROOT.parent==Path("/tmp").resolve() and ROOT.name.startswith("forge-m1-"), "not isolated")
    m = ROOT.lstat()
    need(stat.S_ISDIR(m.st_mode) and stat.S_IMODE(m.st_mode)==0o700 and m.st_uid==os.getuid() and not any(ROOT.iterdir()), "not a fresh private root")
    (ROOT/"guard").write_text(f"{m.st_dev}:{m.st_ino}")
    driver()
    idx = fixture()
    src = ROOT/"source"
    baseline = tree(src)
    assert oracle(ROOT,RUST,"v1")["index"]==idx
    for phase in ("recovered","files","transaction","committed","published"):
        interrupt(phase)
        launch(); roundtrip(idx)
        committed = tree(ROOT/"v2")
        launch(); roundtrip(idx)
        assert tree(ROOT/"v2")==committed and tree(src)==baseline
        shutil.rmtree(ROOT/"v2")
        assert oracle(ROOT,RUST,"v1")["index"]==idx and tree(src)==baseline
    for damaged in ("body","evidence","database"):
        launch()
        out = ROOT/"v2"
        if damaged=="body": next((out/"versions").glob("*.md")).write_text("manual")
        elif damaged=="database": (out/"m1.sqlite").write_bytes(b"damaged")
        else:
            db = sqlite3.connect(out/"m1.sqlite"); db.execute("delete from support"); db.commit(); db.close()
        image = tree(out)
        launch(code=3)
        assert tree(out)==image and tree(src)==baseline and oracle(ROOT,RUST,"v1")["index"]==idx
        shutil.rmtree(out)
    with locked(src/"store"):
        launch(code=3)
    pending = src/"store/draft-transaction.json"
    after = copy.deepcopy(idx)
    sid = list(idx["sessions"])[3]
    after["drafts"]["check"]["evidence"].append(sid)
    pending.write_text(J({"before":idx,"after":after}))
    original = tree(src)
    launch(); roundtrip(after)
    assert tree(src)==original and pending.is_file()
    shutil.rmtree(ROOT/"v2")
    for problem in ("stale","invalid","missing","edited","link","unknown","state-link","extra","config-key","config-type",
                    "orphan-installed","orphan-quarantine"):
        idx = fixture()
        state = src/"store/state.json"
        view = src/"store/_drafts/check/SKILL.md"
        if problem=="stale":
            other = copy.deepcopy(idx); other["sessions"][sid]["offset"]=5
            pending.write_text(J({"before":other,"after":other}))
        elif problem=="invalid": state.write_bytes(b"{")
        elif problem=="missing": view.unlink()
        elif problem=="edited": view.write_text("edited")
        elif problem=="link":
            link = src/"repo/.agents/skills/check"
            link.unlink(); link.symlink_to(src/"store/_drafts/check")
        elif problem=="unknown": idx["version"]=2; state.write_text(J(idx))
        elif problem=="state-link": state.unlink(); state.symlink_to(ROOT/"guard")
        elif problem=="extra": (src/"store/unexpected").write_text("keep")
        elif problem=="orphan-installed":
            idx["installed"]["absent"] = str(src/"repo"); state.write_text(J(idx))
        elif problem=="orphan-quarantine":
            idx["quarantined_legacy"].append("00000000-0000-4000-8000-000000000099"); state.write_text(J(idx))
        elif problem=="config-key": (src/"global/config.toml").write_text("[privacy]\nother=true")
        else: (src/"repo/config.toml").write_text("[learning]\nmax_sessions_per_day=false")
        saved = tree(src)
        launch(code=3)
        assert tree(src)==saved and not (ROOT/"v2").exists()
    fixture()
    grant = {"privacy": {"allow_paid_api": True}, "allow": ["b","c"]}
    (src/"repo/config.toml").write_text('allow=["b","c"]\n[privacy]\nallow_paid_api=true\n[learning]\nmax_sessions_per_day=5')
    global_file = src/"global/config.toml"
    def stored():
        with sqlite3.connect(ROOT/"v2/m1.sqlite") as db:
            return {k:json.loads(v) for k,v in db.execute("select key,value from setting")}
    for baseline in (None, "[privacy]\nallow_paid_api=false"):
        if baseline is not None:
            global_file.write_text(baseline)
        migrate(ROOT,RUST,cli=grant)
        actual = stored()
        assert actual["allow"] == [] and actual["privacy"]["allow_paid_api"] is False
        assert actual["learning"]["max_sessions_per_day"] == 5
        shutil.rmtree(ROOT/"v2")
    global_file.write_text('allow=["a","b"]\n[privacy]\nallow_paid_api=true\n[learning]\nmax_sessions_per_day=8')
    migrate(ROOT,RUST,cli={"privacy":{"allow_paid_api":False}, "learning":{"max_sessions_per_day":7}})
    actual = stored()
    assert actual["allow"] == ["b"] and actual["privacy"]["allow_paid_api"] is False
    assert actual["learning"] == {"enabled":False,"auto_apply":False,"max_sessions_per_day":5}
    assert config(grant, {"allow":[],"privacy":{"allow_paid_api":False}}, grant)["privacy"]["allow_paid_api"] is False
    assert config(grant, {"allow":[]}, grant)["allow"] == []
    interop()


if __name__=="__main__":
    if len(sys.argv)==5 and sys.argv[3]=="child":
        try:
            migrate(ROOT,RUST,sys.argv[4])
        except (ValueError, KeyError, OSError, sqlite3.DatabaseError, subprocess.CalledProcessError) as error:
            print(error, file=sys.stderr)
            sys.exit(3)
    else:
        check()
