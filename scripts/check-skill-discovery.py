"""Check native discovery of a synthetic managed skill locally; never send a model request.
macOS only. Run cargo build --locked first, then python3 scripts/check-skill-discovery.py.
"""
import json
import os
import selectors
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

BIN = (Path(__file__).resolve().parents[1] / "target/debug/skill-forge")
NAME = "skill-forge-offline-fixture"
SANDBOX = "/usr/bin/sandbox-exec"
POLICY = "(version 1)(allow default)(deny network*)(deny mach-lookup (global-name \"com.apple.securityd\") (global-name \"com.apple.trustd\"))"
def command(argv, env, cwd, **kw):
    return subprocess.run(argv, cwd=cwd, env=env, capture_output=True, text=True, timeout=40, **kw)

def codex_list(exe,env,cwd):
    p = subprocess.Popen([SANDBOX,"-p",POLICY,exe,"app-server","--stdio"], cwd=cwd,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
    sel = selectors.DefaultSelector()
    sel.register(p.stdout,selectors.EVENT_READ)
    buf=b""
    def send(d):
        p.stdin.write(json.dumps(d).encode()+b"\n");p.stdin.flush()
    try:
        send({"method":"initialize","id":1,"params":{"clientInfo":{"name":"skillforge_probe","version":"0.1"},"capabilities":{"experimentalApi":True}}})
        end=time.monotonic()+25
        while time.monotonic()<end:
            if b"\n" not in buf:
                if not sel.select(max(0,end-time.monotonic())):break
                more=os.read(p.stdout.fileno(),65536)
                if not more:break
                buf+=more
                if len(buf)>1024*1024:break
                continue
            line,buf=buf.split(b"\n",1);r=json.loads(line)
            if r.get("id")==1:
                if "error" in r:break
                send({"method":"initialized","params":{}})
                send({"method":"skills/list","id":2,"params":{"cwds":[str(cwd)],"forceReload":True}})
            if r.get("id")==2:
                if "error" in r:return None
                return any(s.get("name")==NAME and s.get("enabled",True) for row in r.get("result",{}).get("data",[]) for s in row.get("skills",[]))
        return None
    finally:
        sel.close();p.terminate()
        try:p.wait(timeout=3)
        except subprocess.TimeoutExpired:p.kill();p.wait()
def claude_list(exe,env,cwd):
    argv=[SANDBOX,"-p",POLICY,exe,"-p","--no-session-persistence","--strict-mcp-config","--setting-sources","project",
          "--tools","Skill","--verbose","--input-format","stream-json","--output-format","stream-json","--model","sonnet"]
    p=subprocess.Popen(argv,cwd=cwd,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,start_new_session=True)
    sel=selectors.DefaultSelector();sel.register(p.stdout,selectors.EVENT_READ)
    try:
        request={"type":"control_request","request_id":"local-check","request":{"subtype":"initialize","agents":{},"hooks":{},"sdkMcpServers":[]}}
        p.stdin.write((json.dumps(request)+"\n").encode());p.stdin.flush()
        end=time.monotonic()+22;buf=b""
        while time.monotonic()<end:
            if b"\n" not in buf:
                if not sel.select(max(0,end-time.monotonic())):break
                chunk=os.read(p.stdout.fileno(),65536)
                if not chunk:break
                buf+=chunk
                if len(buf)>1024*1024:break
                continue
            line,buf=buf.split(b"\n",1);evt=json.loads(line)
            if evt.get("type")!="control_response":continue
            r=evt.get("response",{})
            if r.get("request_id")!="local-check" or r.get("subtype")!="success":continue
            info=r.get("response",{})
            if "commands" not in info:return None
            return any(c.get("name")==NAME for c in info["commands"])
        return None
    finally:
        import signal
        sel.close()
        try:os.killpg(p.pid,signal.SIGTERM)
        except ProcessLookupError:pass
        try:p.wait(timeout=2)
        except subprocess.TimeoutExpired:
            try:os.killpg(p.pid,signal.SIGKILL)
            except ProcessLookupError:pass
            p.wait()

def main():
    assert Path(SANDBOX).is_file() and BIN.is_file()
    exes={k:shutil.which(k) for k in ("git","codex","claude")}
    assert exes["git"]
    with tempfile.TemporaryDirectory(prefix="forge-offline-discovery-") as tmp:
        t=Path(tmp).resolve();home=t/"home";repo=t/"project";other=t/"other"
        for d in (home,repo,other,home/".codex",home/".claude"):d.mkdir()
        env={"HOME":str(home),"PATH":os.environ["PATH"],"LANG":"en_US.UTF-8","GIT_CONFIG_NOSYSTEM":"1",
             "CODEX_HOME":str(home/".codex"),"CLAUDE_CONFIG_DIR":str(home/".claude"),"SKILL_FORGE_HOME":str(home/"forge"),
             "ANTHROPIC_BASE_URL":"http://127.0.0.1:1","ANTHROPIC_API_KEY":"SYNTHETIC-OFFLINE-NOT-A-CREDENTIAL",
             "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1","DISABLE_AUTOUPDATER":"1","API_MAX_RETRIES":"0","DO_NOT_TRACK":"1"}
        for d in (repo,other):command([exes["git"],"init","-q"],env,d,check=True)
        command([str(BIN),"init"],env,repo,check=True)
        reg=next((home/"forge/projects").glob("repo-*"))
        ids=["00000000-0000-4000-8000-000000000001","00000000-0000-4000-8000-000000000002"]
        desc="Check offline discovery in a temporary project."
        draft={"description":desc,"content":"Check this synthetic fixture.","evidence":ids,"patch":None}
        rows={i:{"offset":1,"decision":{"action":"reinforce","draft":NAME}} for i in ids}
        (reg/"state.json").write_text(json.dumps({"version":1,"sessions":rows,"drafts":{NAME:draft}}))
        path=reg/"_drafts"/NAME;path.mkdir(parents=True)
        (path/"SKILL.md").write_text(f"---\nname: {json.dumps(NAME)}\ndescription: {json.dumps(desc)}\nevidence: {json.dumps(ids,separators=(',',':'))}\n---\n{draft['content']}\n")
        command([str(BIN),"promote",NAME],env,repo,input=f"approve {NAME}\n",check=True)
        passed=True
        for key,fn in [("codex",codex_list),("claude",claude_list)]:
            r=(None,None) if not exes[key] else (fn(exes[key],env,repo),fn(exes[key],env,other))
            print(f"{key}: registered={r[0]} unregistered={r[1]}",flush=True)
            passed = passed and r == (True, False)
        command([str(BIN),"remove",NAME],env,repo,input=f"remove {NAME}\n",check=True)
        for key,fn in [("codex",codex_list),("claude",claude_list)]:
            after=None if not exes[key] else fn(exes[key],env,repo)
            print(f"{key}: after_removal={after}",flush=True)
            passed = passed and after is False
        if not passed:raise SystemExit(1)
if __name__=="__main__":main()
