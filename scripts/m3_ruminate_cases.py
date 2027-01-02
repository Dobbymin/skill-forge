"""M3-02: plan-only integration against the private synthetic M2 DB and real local JSONL fixtures."""
from contextlib import contextmanager, nullcontext
import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import signal
import stat
import subprocess
import sys
import time

# Reuse the same private-root marker, canonical synthetic Git repo setup, and DB/sidecar
# fingerprint as #40. run_path doesn't import sibling modules into the checkout's __pycache__.
_M = runpy.run_path(str(Path(__file__).with_name("m3_reflect_cases.py")))
RT, CTX = "claude_code", "synthetic-ruminate-41"
S = 1_000_000_000
H, D = 3600*S, 86400*S
NOW = 1_700_000_000*S
MAX = 4*1024*1024
ZERO = (0, 0, 0, 0, 0)  # completed, rejected, read_error, suppressed, pending
DIRECT = "앞으로 이 프로젝트에서는 npm 대신 pnpm을 사용해 줘."
BODY = "합성 본문 RUMINATE41_PRIVATE_CANARY. 현재 상태를 확인해 줘."


def uid(i):
    return f"41000000-0000-4000-8000-{i:012x}"


def key(s):
    return hashlib.sha256(s.encode()).hexdigest()


P, Q = uid(10000), uid(10001)
TASK = key("ruminate-fixture-task")


def encode(x):
    return json.dumps(x, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def entry(i, bucket="box", *, task=TASK, incident=None):
    return dict(project=P, runtime=RT, source=uid(i), bucket=bucket, task=task,
                incident=key(f"fixture-incident-{i}") if incident is None else incident)


def line(e, cwd, n=1, text=BODY):
    obj = dict(type="user", cwd=str(cwd), sessionId=e["source"], uuid=uid(60000+n),
               parentUuid=None, turnOrigin="human", message=dict(role="user", content=text))
    return encode(obj) + b"\n"


def leaf(root, e):
    # Only author fixtures from our own identifiers; never join attacker/test manifest input.
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", e["bucket"]) or not re.fullmatch(
            r"41000000-0000-4000-8000-[0-9a-f]{12}", e["source"]):
        raise ValueError("invalid synthetic leaf")
    if e["project"] not in (P, Q) or e["runtime"] != RT:
        raise ValueError("untrusted synthetic project/runtime leaf binding")
    return root / f"ruminate-{e['project']}--{RT}--{e['bucket']}--{e['source']}.jsonl"


def wire(n, rows=(), counts=ZERO, *, mode="recent", consent="no", cap=10, used=0,
         status="ready", days=None):
    effective = min(cap, 10)
    if days is None:
        days = (n + effective - 1)//effective if effective else 0
    parts = ["ruminate/1", "mode\t"+mode, "recipient\t"+RT, "consent\t"+consent,
             f"budget\t{effective}\t{used}\t{max(0,effective-used)}", f"estimate\t{n}\t{days}",
             "status\t"+status, *rows, "counts\t" + "\t".join(map(str, counts))]
    return "\n".join(parts)


def member(p):
    try:
        a = p.lstat()
    except FileNotFoundError:
        return None
    base = (a.st_dev, a.st_ino, a.st_mode, a.st_nlink, a.st_size, a.st_mtime_ns)
    if stat.S_ISLNK(a.st_mode):
        return base, os.readlink(p)
    if stat.S_ISREG(a.st_mode) and a.st_nlink == 1:
        return base, hashlib.sha256(p.read_bytes()).digest()
    return base  # never open a FIFO, directory or multiply-linked source to fingerprint it


@contextmanager
def no_open(p):
    # Observe a real regular file, not a fake parser/call counter. On Linux, IN_OPEN
    # also works on noatime filesystems. Else actively calibrate the access clock; never
    # claim a no-read PASS on a filesystem whose atime cannot observe the control read.
    if sys.platform.startswith("linux"):
        lib = ctypes.CDLL(None, use_errno=True)
        fd = lib.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        if fd < 0:
            raise OSError(ctypes.get_errno(), "synthetic read observer")
        try:
            assert lib.inotify_add_watch(fd, os.fsencode(p), 0x20) >= 0, "no IN_OPEN watch"
            with p.open("rb") as f:
                assert f.read(1)
            assert os.read(fd, 65536), "an actual open wasn't observed"
            yield
            try:
                notification = os.read(fd, 65536)
            except BlockingIOError:
                notification = b""
            assert not notification, "planner opened a body without authorization or a slot"
        finally:
            os.close(fd)
    else:
        info = p.stat()
        mark = 101*S
        os.utime(p, ns=(mark, info.st_mtime_ns))
        with p.open("rb") as f:
            assert f.read(1)
        assert p.stat().st_atime_ns != mark, "filesystem cannot attest regular-file reads"
        os.utime(p, ns=(mark, info.st_mtime_ns))
        try:
            yield
            assert p.stat().st_atime_ns == mark, "planner read a body without authorization or a slot"
        finally:
            os.utime(p, ns=(info.st_atime_ns, info.st_mtime_ns))


def argv(root, *, project=P, runtime=RT, ctx=CTX, mode="recent", consent="no", now=NOW,
         cap=10, used=0, recipient=RT, home=None):
    return ("ruminate-plan", project, runtime, ctx, mode, consent, str(now), str(cap), str(used),
            recipient, str(root if home is None else home))


def exact(proc, stdout, stderr, want, rc=0):
    err = {0:b"", 1:b"M2 storage rejected operation\n", 4:b"M2 storage busy; defer request\n"}
    assert proc.returncode == rc and stderr == err[rc], "unexpected planner status/diagnostic"
    assert stdout == want.encode("ascii"), "unexpected planner protocol bytes"


def stop_group(p):
    # Bounded failure cleanup also releases a probe's /usr/bin/git child if it is waiting.
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    p.wait(timeout=5)


def check_normal_worktrees(repo, stage, put, plan, can, env):
    normal_child = repo / "ordinary-child"
    normal_child.mkdir(mode=0o700)
    child = put(entry(900), cwd=normal_child)
    plan("registered ordinary child", [child], wire(1, [can(child)]))
    normal_link = stage / "ordinary-linked"
    subprocess.run(["/usr/bin/git", "-C", str(repo), "worktree", "add",
                    "--detach", "-q", str(normal_link), "HEAD"],
                   env={**env, "GIT_CONFIG_NOSYSTEM": "1",
                        "GIT_CONFIG_GLOBAL": os.devnull, "GIT_TERMINAL_PROMPT": "0"},
                   cwd=repo, check=True, capture_output=True, timeout=15)
    linked_control = put(entry(901), cwd=normal_link)
    plan("registered ordinary linked worktree", [linked_control], wire(1, [can(linked_control)]))


def check(root, path, run):
    _M["guarded"](root, path)
    env = {"HOME": str(root), "PATH": os.defpath}
    stage = root / "m3-ruminate"
    stage.mkdir(mode=0o700)
    repo, other = stage / "current", stage / "foreign"
    for d in (repo, other):
        _M["git_repo"](root, d)
        (d/"AGENTS.md").write_text("Protected synthetic project instructions.\n", encoding="utf-8")
    original = stage / "original.fixture"
    original.write_text(BODY, encoding="utf-8")
    tracked = {original, repo/"AGENTS.md", other/"AGENTS.md", root/"fixture.md",
               root/"m3-reflect"/"nominated-source.fixture"}
    assert all(p.is_file() and not p.is_symlink() for p in tracked), "missing original or #40 fixture"
    originals = {p: member(p) for p in tracked}
    lengths = {}

    def state():
        return (_M["db_state"](path), _M["names"](root), {p:member(p) for p in tracked})

    def put(e, age=8*H, data=None, *, cwd=repo):
        p = leaf(root, e)
        raw = line(e, cwd) if data is None else data
        with p.open("xb") as f:
            f.write(raw)
        os.chmod(p, 0o600)
        os.utime(p, ns=(110*S, NOW-age))
        assert p.stat().st_mtime_ns == NOW-age, "fixture filesystem lacks nanosecond mtime precision"
        tracked.add(p)
        lengths[e["source"], e["bucket"]] = len(raw)
        return e

    def can(e, start=0, *, known=False, reflected=False):
        return "\t".join(("candidate", e["source"], e["task"], e["incident"], str(start),
                          str(lengths[e["source"], e["bucket"]]), "known" if known else "new",
                          "reflected" if reflected else "unreflected"))

    def plan(label, rows, want, *, watch=None, rc=0, raw=None, **opts):
        capture = encode({"logs":rows}) if raw is None else raw
        before = state()
        with (no_open(watch) if watch is not None else nullcontext()):
            got = run(*argv(root, **opts), input=capture, okay=rc==0, code=rc)
            assert got == want, label + ": output differed from exact independent oracle"
        assert state() == before, label + ": planner modified the DB/sidecars, files or namespace"

    def grant(label, project=P, runtime=RT, action="collect", target="local"):
        assert run("secure-grant", label, project, runtime, action, target, CTX, "10",
                   str(NOW//S+1), "yes") == "created"

    def secure(body, expect="ready"):
        assert run("secure-collect", P, RT, CTX, str(NOW//S), str(root), input=body) == expect

    for proj, folder in ((P,repo), (Q,other)):
        assert run("secure-register", proj, str(folder), "1", "yes") == "created"
    lo, hi = put(entry(1), 6*H), put(entry(2), 7*D)
    fresh, old = put(entry(3), 6*H-1), put(entry(4), 7*D+1)
    future, month, past, instant = (put(entry(i), age) for i, age in
                                   ((5,-1), (6,30*D), (7,30*D+1), (8,0)))
    edge = [old, month, hi, future, fresh, past, instant, lo]
    plan("no permission, no body", [lo], "pending", watch=leaf(root,lo))
    before = state()
    with subprocess.Popen([root/"skillforge", *argv(root)], cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True) as proc:
        try:
            # Leave the write end open. Waiting for even one byte or EOF fails this control.
            proc.wait(timeout=10)
            proc.stdin.close(); proc.stdin=None
            out,err=proc.communicate(timeout=5)
            exact(proc,out,err,"pending")
        except subprocess.TimeoutExpired:
            stop_group(proc)
            raise AssertionError("preflight waited for input or left an open stream") from None
        finally:
            if proc.poll() is None:
                stop_group(proc)
    assert state() == before, "permission preflight wrote to synthetic HOME"
    grant("r41-transmit", action="transmit", target=RT)
    grant("r41-foreign", project=Q)
    grant("r41-other-runtime", runtime="codex")
    plan("other grants do not authorize collection", [lo], "pending", raw=b"not JSON")
    grant("r41-local")
    secure(line(lo, repo))
    check_normal_worktrees(repo, stage, put, plan, can, env)
    plan("temporary context mismatch", [lo], "pending", ctx="other")
    plan("expired M2 grant (seconds vs ns)", [lo], "pending", now=NOW+S)
    plan("unregistered project", [], "denied", project=uid(9999))
    plan("wrong runtime", [], "denied", runtime="codex")
    plan("foreign proposed recipient", [], "denied", recipient="codex")
    plan("wrong HOME argument", [], "", rc=1, home=stage)
    for label, opts in (("mode", {"mode":"automatic"}), ("consent", {"consent":"sure"}),
                        ("negative daily cap", {"cap":-1}), ("negative consumed", {"used":-1}),
                        ("invalid clock", {"now":"NAN"})):
        plan(label, [], "", rc=1, **opts)
    plan("malformed manifest bytes", [], "", raw=b"\xff", rc=1)
    base = encode({"logs":[]})
    plan("exactly 4 MiB, fully valid JSON", [], wire(0), raw=base.ljust(MAX,b" "))
    plan("no acceptance of truncated valid prefix", [], "", raw=base.ljust(MAX+1,b" "), rc=1)
    plan("strict envelope", [], "denied", raw=b'{"logs":[],"logs":[]}')
    plan("wrong array type", [], "denied", raw=b'{"logs":{}}')
    plan("duplicate source in another bucket", [lo, dict(lo, bucket="absent")], "denied", watch=leaf(root,lo))
    dup = encode({"logs":[lo]}).replace(b'"task":', b'"task":"discarded","task":',1)
    plan("ambiguous structural key", [], "denied", raw=dup)
    plan("ambiguous scope", [lo, {"project":Q}], "denied")
    # Foreign rows cannot poison the selected source, reveal a missing file, or alter counts.
    ignored = [{"project":Q,"runtime":RT,"source":lo["source"],"bucket":"../outside"},
               {"project":P,"runtime":"codex","source":lo["source"],"bucket":None}]
    plan("ignored foreign scope is not an oracle", ignored+[lo], wire(1,[can(lo)]))
    plan("rejected selected row", [dict(entry(10),bucket="../current"), lo],
         wire(1,[can(lo)],(0,1,0,0,0)))
    plan("age inclusive to 1 ns, no future logs", edge, wire(2,[can(lo),can(hi)]))
    plan("reversed inventory", edge[::-1], wire(2,[can(lo),can(hi)]))
    initial = dict(mode="initial30", consent="no", cap=4, used=3)
    plan("30-day initial metadata only", edge,
         wire(6,status="pending_consent",days=2,**initial), watch=leaf(root,month), **initial)
    allowed = dict(mode="initial30", consent="yes")
    plan("30-day boundary and distinct zero-age rule", edge,
         wire(6,[can(e) for e in (instant,fresh,lo,hi,old,month)],**allowed), **allowed)
    nobudget = dict(mode="initial30", consent="no", cap=0, used=0)
    plan("no consent takes precedence over zero budget", edge,
         wire(6,status="pending_consent",days=0,**nobudget), watch=leaf(root,lo), **nobudget)
    plan("zero daily cap", [lo], wire(1,status="budget_exhausted",cap=0,days=0),
         cap=0, watch=leaf(root,lo))
    plan("cap clamped to ten, overspent, no bodies", edge,
         wire(2,status="budget_exhausted",cap=99,used=15,days=1),cap=99,used=15,watch=leaf(root,lo))

    # An invalid UTF-8 body has an observable consequence only once a distinct initial
    # history consent and a slot both exist. Estimate is metadata, not a parsing oracle.
    bad = put(entry(20), age=6*H, data=b"\xff\xe0\n")
    plan("unapproved corrupt historical bytes", [lo,bad],
         wire(2,status="pending_consent",mode="initial30"), mode="initial30",watch=leaf(root,bad))
    plan("approved corrupt historical bytes", [lo,bad],
         wire(2,[can(lo)],(0,1,0,0,0),**allowed), **allowed)
    mixed = entry(21)
    cross_source = line(mixed,repo) + line(entry(198),repo,2)
    put(mixed,6*H,cross_source)
    secure(cross_source)  # M2 proves the cwd; this independent nominated native source check is M3.
    cross = entry(22)
    wrong_project = line(cross,repo) + line(cross,other,2)
    put(cross,6*H,wrong_project)
    secure(wrong_project,"denied")
    missing = entry(23)
    unsafe = entry(24)
    link = leaf(root,unsafe)
    link.symlink_to(original)
    tracked.add(link)
    doubled = entry(25)
    hard = leaf(root,doubled)
    backing = stage/"dedicated-hardlink-original"
    backing.write_bytes(line(doubled,repo))
    os.link(backing,hard)
    tracked.update((backing,hard))
    pipe = entry(26)
    pipename = leaf(root,pipe)
    os.mkfifo(pipename,0o600)
    tracked.add(pipename)
    plan("missing distinct from non-regular and multiply-linked inputs", [missing, unsafe, doubled, pipe, lo],
         wire(1,[can(lo)],(0,3,1,0,0)))
    oversize = entry(102)
    p = leaf(root,oversize)
    with p.open("xb") as f:
        f.write(line(oversize,repo)); f.truncate(MAX+1)
    os.chmod(p,0o600); os.utime(p,ns=(110*S,NOW-8*H)); tracked.add(p)
    plan("oversized actual input is rejected before any open",[oversize,lo],
         wire(1,[can(lo)],(0,1,0,0,0)),watch=p)
    late = put(entry(27),6*D,b"\xff\n")
    tie = [put(entry(i,b),6*H+1) for i,b in ((60,"z"),(61,"a-foo"),(62,"a"),(63,"a"))]
    rest = [put(entry(i),7*H+i) for i in range(64,72)]
    ranked = [tie[2],tie[3],tie[1],tie[0],*rest]
    # Bucket *components* compare before file names: 'a' precedes 'a-foo'.
    # Three recent but unusable files cannot take three of the ten available slots.
    sample = [*rest[::-1], cross, *tie[::-1], bad, late, missing, mixed]
    expect = wire(16,[can(e) for e in ranked[:10]],(0,3,1,0,0),cap=29,days=2)
    plan("ten only after valid input, not first ten manifest records",sample,expect,
         cap=29,watch=leaf(root,late))
    plan("top-ten ties deterministic on replay",sample[::-1],expect,cap=29)
    plan("cap minus used, not minus rejected or inaccessible", sample,
         wire(16,[can(e) for e in ranked[:2]],(0,3,1,0,0),cap=4,used=2,days=4),
         cap=4,used=2,watch=leaf(root,ranked[2]))

    def session(label, e, offset=0, result="done", *, project=P, runtime=RT):
        name = "r41-session-"+label
        assert run("session",name,project,runtime,e["source"],str(offset)) == ""
        if result != "done":
            with _M["connection"](path,write=True) as db:
                db.execute("UPDATE session SET result=? WHERE id=?", (result,name))
        return name

    partial, mid, utf = (entry(i) for i in (80,81,82))
    prefix = line(partial,repo,1,"첫 줄. 합성 바이트 경계입니다.")
    put(partial,data=prefix+line(partial,repo,2)); session("partial",partial,len(prefix))
    mfirst = line(mid,repo)
    put(mid,data=mfirst+line(mid,repo,2)); session("mid-json",mid,len(mfirst)+1)
    ufirst = line(utf,repo)
    put(utf,data=ufirst); session("mid-utf",utf,ufirst.index("합".encode())+1)
    secure(prefix+line(partial,repo,2)); secure(mfirst+line(mid,repo,2)); secure(ufirst)
    done, huge, rejected, uncertain, blocked = [put(entry(i)) for i in range(83,88)]
    session("done",done,lengths[done["source"],done["bucket"]]); session("max-u64",huge,2**64-1)
    session("rejected",rejected,result="rejected"); session("uncertain",uncertain,result="unknown")
    ban = run("suppress-add",P,RT,"event",blocked["incident"],"explicit_ban","15","-","yes")
    assert ban and run("suppress-check",P,RT,"event",blocked["incident"],str(NOW//S)) == "blocked"
    history = [done,huge,rejected,uncertain,blocked,partial,mid,utf]
    plan("real u64 offsets, UTF-8/JSONL resume, completion, ambiguous outcome, suppression",history,
         wire(3,[can(partial,len(prefix))],(2,3,0,1,1)))
    no_final = entry(89)
    old_record = line(no_final,repo,1,"완성된 이전 레코드").removesuffix(b"\n")
    resumed = old_record + b"\n" + line(no_final,repo,2,"새 레코드")
    put(no_final,data=resumed); session("append-after-no-final-lf",no_final,len(old_record))
    secure(old_record); secure(resumed)
    plan("saved EOF before newly appended delimiter remains a real resume boundary",[no_final],
         wire(1,[can(no_final,len(old_record))]))
    crlf = entry(101)
    old_record = line(crlf,repo,1).removesuffix(b"\n")
    resumed_crlf = old_record + b"\r\n" + line(crlf,repo,2)
    put(crlf,data=resumed_crlf); session("append-crlf-after-no-final-lf",crlf,len(old_record))
    secure(old_record); secure(resumed_crlf)
    plan("saved EOF before newly appended CRLF remains a real resume boundary",[crlf],
         wire(1,[can(crlf,len(old_record))]))
    empty_tail = entry(100)
    old_record = line(empty_tail,repo,1).removesuffix(b"\n")
    delimiter_only = old_record + b"\n \t\n"
    put(empty_tail,data=delimiter_only); session("append-delimiter-only",empty_tail,len(old_record))
    secure(delimiter_only)
    plan("delimiter-only append does not create a new analysis candidate",[empty_tail],
         wire(1,[],(0,1,0,0,0)))
    assert run("suppress-release",P,RT,ban,"20","yes") == "released"
    plan("released event suppression", [blocked], wire(1,[can(blocked)]))
    badprefix = entry(88)
    badfirst = line(badprefix,other)
    both = badfirst + line(badprefix,repo,2)
    put(badprefix,data=both); session("mixed-prefix",badprefix,len(badfirst)); secure(both,"denied")
    plan("can't use suffix offset to bypass project binding on the prefix",[badprefix],wire(1,[],(0,1,0,0,0)))

    def legacy(label, e, sid, project=P, eid=None):
        event_id = "opaque-old-event-"+label if eid is None else eid
        proof_id = "opaque-old-proof-"+label
        with _M["connection"](path,write=True) as db:
            if eid is None:
                db.execute("INSERT INTO event VALUES(?,?,?,?)",(event_id,project,e["task"],e["incident"]))
            db.execute("INSERT INTO evidence VALUES(?,?,?,?,?,20)",
                       (proof_id,project,sid,event_id,"legacy synthetic summary"))
        return event_id, proof_id

    # Actual #40 write, authored as setup only. Natural evidence IDs deliberately do not
    # equal the implementation's generated IDs. A proposed handoff is *not* another vote.
    own = entry(90)
    recorded_body = line(own,repo,1) + line(own,repo,2,DIRECT)
    put(own,7*H,recorded_body); owner = session("reflect",own)
    event_id, proof_id = legacy("reflect",own,owner)
    plan("existing M2 evidence without a #40 receipt",[own],wire(1,[can(own,known=True)]))
    secure(recorded_body)
    assert run("reflect",P,RT,own["source"],CTX,own["task"],own["incident"],str(NOW//S),
               str(root), input=recorded_body) == "recorded"
    handoff = put(entry(91,incident=own["incident"]),8*H)
    separate = put(entry(92,incident=own["incident"],task=key("different-task")),9*H)
    q = _M["query"]
    def vote_shape():
        return (q(path,"SELECT count(*) FROM event WHERE project_id=? AND task_key=? AND incident_key=?",
                  (P,own["task"],own["incident"])),
                q(path,"SELECT count(*) FROM evidence WHERE project_id=? AND event_id=?",(P,event_id)),
                q(path,"SELECT count(*) FROM reflect_candidate WHERE evidence_id=?",(proof_id,)))
    assert vote_shape() == ([(1,)],[(1,)],[(1,)])
    shown = wire(3,[can(own,known=True,reflected=True),can(handoff,known=True),can(separate)])
    plan("own receipt, same-event handoff, distinct task",[separate,handoff,own],shown)
    plan("identical natural plan on replay",[own,separate,handoff],shown)
    assert vote_shape() == ([(1,)],[(1,)],[(1,)])
    first = put(entry(93),7*H)
    same = put(entry(94,incident=first["incident"]),8*H)
    plan("new sources of one event do not propose two independent votes",[same,first],
         wire(2,[can(first),can(same,known=True)]))
    assert not q(path,"SELECT 1 FROM event WHERE project_id=? AND task_key=? AND incident_key=?",
                 (P,TASK,first["incident"]))

    shadow = put(entry(95))
    nothing = wire(1,[can(shadow)])
    plan("foreign-history baseline",[shadow],nothing)
    c = session("hidden-runtime",shadow,2**64-1,"rejected",runtime="codex")
    f = session("hidden-project",shadow,2**64-1,"rejected",project=Q)
    _, pc = legacy("hidden-runtime",shadow,c)
    _, pf = legacy("hidden-project",shadow,f,project=Q)
    with _M["connection"](path,write=True) as db:
        for proof in (pc,pf):
            db.execute("INSERT INTO evidence_invalid VALUES(?,21,'revoked')",(proof,))
    run("suppress-add",Q,RT,"event",shadow["incident"],"explicit_ban","22","-","yes")
    run("suppress-add",P,"codex","event",shadow["incident"],"explicit_ban","22","-","yes")
    plan("same native source/event hidden by project/runtime produces byte-identical plan",
         [shadow,*ignored],nothing)
    with _M["connection"](path,write=True) as db:
        db.execute("INSERT INTO evidence_invalid VALUES(?,30,'revoked')",(proof_id,))
    plan("visible invalid evidence blocks both sources of the incident, not unrelated tasks",
         [own,handoff,separate],wire(1,[can(separate)],(0,2,0,0,0)))
    retired = put(entry(96),7*H)
    again = put(entry(97,incident=retired["incident"]),8*H)
    sret = session("archived",retired)
    _, proof = legacy("archived",retired,sret)
    with _M["connection"](path,write=True) as db:
        db.execute("INSERT INTO evidence_archive(evidence_id,archived_at) VALUES(?,31)",(proof,))
    plan("archived own evidence not resurrected; linked history is not a fresh vote",
         [again,retired],wire(1,[can(again,known=True)],(0,0,0,0,1)))
    # Same physical-looking bucket/UUID in another project is not an estimate/filesystem oracle.
    only_q = dict(entry(98), project=Q)
    put(only_q,cwd=other)
    relabeled = dict(only_q,project=P)
    assert not leaf(root,relabeled).exists()
    batch = [only_q,relabeled]
    plan("foreign physical file excluded before initial estimate",batch,
         wire(0,counts=(0,0,1,0,0),mode="initial30",status="pending_consent"),
         mode="initial30",watch=leaf(root,only_q))
    plan("foreign physical twin cannot supply a ready body",batch,wire(0,counts=(0,0,1,0,0)),
         watch=leaf(root,only_q))

    def raw_call(label, payload, want, *, route=env):
        with subprocess.Popen([root/"skillforge",*argv(root)],cwd=root,env=route,
                              stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                              start_new_session=True) as proc:
            try:
                out,err = proc.communicate(payload,timeout=20)
            except subprocess.TimeoutExpired:
                stop_group(proc)
                raise AssertionError(label+": bounded fixture probe timed out") from None
            exact(proc,out,err,want)

    # The local synthetic account has no credentials. Deliberately grant transmit to show
    # that *even an available permission* doesn't turn a plan into a transfer. The trap is
    # a real executable with a positive control, not an output counter supplied by the SUT.
    assert run("secure-action",P,RT,"transmit",RT,CTX,str(NOW//S),"yes") == "ready"
    bindir = stage/"dispatch-traps"; bindir.mkdir(mode=0o700)
    calls = stage/"model-attempts"; calls.write_bytes(b""); tracked.add(calls)
    for name in ("claude","claude_code","codex","gemini","curl","wget"):
        tool = bindir/name
        tool.write_text('#!/bin/sh\nprintf "attempt\\n" >> "$HOME/m3-ruminate/model-attempts"\nexit 57\n',
                        encoding="ascii")
        tool.chmod(0o700)
    trapenv = {**env, "PATH":str(bindir)}
    checktrap = subprocess.run([bindir/"claude"],env=trapenv,cwd=root,capture_output=True,timeout=5)
    assert checktrap.returncode==57 and calls.read_bytes()==b"attempt\n"
    calls.write_bytes(b"")
    before = state()
    raw_call("plan without dispatch",encode({"logs":[lo]}),wire(1,[can(lo)]),route=trapenv)
    assert calls.read_bytes()==b"" and state()==before, "dry run dispatched or wrote storage"

    # A deterministic *post-read* substitution. Only this row's JSONL body mentions
    # the linked worktree. Its Git config include is our private rendezvous: no hooks,
    # session discovery, sleeps as an oracle, production code switches or external tools.
    def git(directory,*args):
        ge = {**env,"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":os.devnull,"GIT_TERMINAL_PROMPT":"0"}
        result = subprocess.run(["/usr/bin/git","-C",directory,*args],cwd=root,env=ge,
                                capture_output=True,timeout=15)
        assert result.returncode==0, "failed to create synthetic registered linked-worktree control"
    linked = stage/"linked"
    git(repo,"worktree","add","--detach","-q",str(linked),"HEAD")
    git(repo,"config","extensions.worktreeConfig","true")
    gate = stage/"linked-include"
    gate.write_bytes(b"")
    git(linked,"config","--worktree","include.path",str(gate))
    race = put(entry(99),cwd=linked)
    secure(line(race,linked))
    plan("authorized bytes in actual linked worktree",[race],wire(1,[can(race)]))
    target = leaf(root,race)
    replacement, retained = stage/"replacement.fixture", stage/"retained-during-read"
    replacement.write_bytes(target.read_bytes()); replacement.chmod(0o600)
    os.utime(replacement,ns=(110*S,target.stat().st_mtime_ns))
    assert replacement.stat().st_ino!=target.stat().st_ino and not retained.exists()
    tracked.add(replacement)
    payload = encode({"logs":[race]})
    gate.unlink(); os.mkfifo(gate,0o600)
    before = state()
    moved = installed = False
    try:
        # Actual ready plan, real Git checks, same linked registration, but the regular
        # main cwd does not trigger the FIFO. Thus registration/preflight alone cannot
        # satisfy the handshake before the protected candidate's body was accessed.
        raw_call("main worktree must not consume linked gate",encode({"logs":[lo]}),wire(1,[can(lo)]))
        with subprocess.Popen([root/"skillforge",*argv(root)],cwd=root,env=env,stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE,stderr=subprocess.PIPE,start_new_session=True) as proc:
            try:
                proc.stdin.write(payload); proc.stdin.close(); proc.stdin=None
                until = time.monotonic()+15
                while True:
                    try:
                        fd = os.open(gate,os.O_WRONLY|os.O_NONBLOCK)
                        break
                    except OSError as exc:
                        if exc.errno!=errno.ENXIO:
                            raise
                        if proc.poll() is not None or time.monotonic()>=until:
                            raise AssertionError("candidate's real Git scope check never reached the barrier") from None
                        time.sleep(.005)
                try:
                    # A writer was accepted by the FIFO only once Git reached the include.
                    # Keep that fd open so Git cannot finish until the source has changed.
                    gate.unlink(); gate.write_bytes(b"")
                    target.rename(retained); moved=True
                    replacement.rename(target); installed=True
                finally:
                    os.close(fd)
                try:
                    out,err=proc.communicate(timeout=15)
                except subprocess.TimeoutExpired:
                    stop_group(proc)
                    raise AssertionError("source substitution probe timed out") from None
                exact(proc,out,err,wire(1,counts=(0,0,1,0,0)))
            finally:
                if proc.poll() is None:
                    stop_group(proc)
    finally:
        if installed:
            target.rename(replacement)
        if moved:
            retained.rename(target)
        if gate.is_fifo():
            gate.unlink(); gate.write_bytes(b"")
    assert state()==before, "planner changed state beyond the fixture-controlled substitution"
    plan("restored exact source is again eligible",[race],wire(1,[can(race)]))

    substitute, moved_repo = stage/"unrelated-replacement", stage/"moved-registered"
    _M["git_repo"](root,substitute)
    repo.rename(moved_repo)
    try:
        substitute.rename(repo)
        try:
            plan("same path, wrong registered inode",[lo],"denied",watch=leaf(root,lo))
        finally:
            repo.rename(substitute)
    finally:
        moved_repo.rename(repo)
    plan("original registration restored",[lo],wire(1,[can(lo)]))
    assert run("secure-revoke",P,"r41-local",str(NOW//S),"yes") == "changed"
    plan("revoked permission exposes no prior receipt",[own],"pending",watch=leaf(root,own))
    assert {p:member(p) for p in originals}==originals, "preexisting protected fixture changed"
    assert not q(path,"PRAGMA foreign_key_check")
    print("M3-02: exact scoped dry-run plans, stable-source guards, independent consent, budget, "
          "offset/history and no-dispatch controls on synthetic fixtures")
