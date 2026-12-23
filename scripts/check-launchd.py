"""One-off macOS launchd checks. Default: fake CLI only. No regular job or private sessions."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import uuid
import launchd as ld

def run(argv,cwd,env,**kw):
    return subprocess.run(argv,cwd=cwd,env=env,capture_output=True,text=True,timeout=150,**kw)
def log(root,repo,uid,msg):
    target=root/"projects"/"only-synthetic"/(uid+".jsonl");target.parent.mkdir(parents=True,exist_ok=True)
    target.write_text(json.dumps({"type":"user","turnOrigin":"human","cwd":str(repo),"message":{"content":msg}})+"\n")
    os.utime(target,(time.time()-26000,)*2)
def wait_for(agent,n):
    end=time.monotonic()+175
    while time.monotonic()<end:
        state=agent.query()
        if state and state.get("runs","").isdigit() and int(state["runs"])>=n and state.get("state") in ("not running","exited","waiting") and state.get("last exit code","").isdigit():
            return int(state["last exit code"])
        time.sleep(.25)
    raise ld.Problem("임시 작업의 완료 상태를 확인하지 못했습니다.")
def main():
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument("--live-synthetic",action="store_true");a=ap.parse_args()
    ld.require(os.uname().sysname=="Darwin","macOS 전용 검사입니다.")
    native=(Path(__file__).resolve().parents[1]/"target/debug/skill-forge").resolve(strict=True)
    label="io.github.dobbymin.skill-forge.probe."+uuid.uuid4().hex
    with tempfile.TemporaryDirectory(prefix="forge-job-") as raw:
        t=Path(raw).resolve();fakehome=t/"home";fakehome.mkdir();forge=t/"forge";src=t/"synthetic-source"
        repo=t/"repository";other=t/"other";b=t/"bin";b.mkdir();(t/"native").mkdir()
        binary=t/"native/skill-forge";shutil.copy2(native,binary)
        home=Path.home().resolve() if a.live_synthetic else fakehome
        env={"HOME":str(home),"PATH":"/usr/bin:/bin","SKILL_FORGE_HOME":str(forge),"CLAUDE_CONFIG_DIR":str(src),"LANG":"C"}
        ids=[str(uuid.uuid4()),str(uuid.uuid4())]
        for i,r in enumerate([repo,other]):
            r.mkdir();run(["/usr/bin/git","init","-q"],r,env,check=True);run([binary,"init"],r,env,check=True)
            log(src,r,ids[i],["One synthetic example. Nothing to save.","Unselected synthetic example."][i])
        def recorded():
            return {session for p in (forge/"projects").glob("repo-*/state.json") for session in json.loads(p.read_text())["sessions"]}
        if a.live_synthetic:
            # Strict independent comparison of the whole rendered input, before any model call.
            transcript="## Existing skills\n\n## Existing instructions\n\n## Session transcript\nUSER: One synthetic example. Nothing to save."
            want=f"\n=== session 1 ({len(transcript)} chars)\n{transcript}\n\n1 session(s), 0 error(s)\n"
            pre=run([binary,"run","--show-input","--project",repo],repo,env)
            ld.require(pre.returncode==0 and pre.stdout==want,"합성 입력 전체가 예상과 달라 모델을 호출하지 않았습니다.")
            challenge="PROBE"+uuid.uuid4().hex
            (forge/"prompts/distill.md").write_text("Synthetic test only. Return action skip with this exact reason: "+challenge)
            cli=ld.confined_program(None,"claude");wrapper=b/"skill-forge"
            # Direct account metadata is never printed or saved: only the yes/no subscription decision.
            wrapper.write_text("#!/usr/bin/python3\n"+f"""
import json,os,subprocess,sys
env={{k:v for k,v in os.environ.items() if k in ('HOME','PATH','TMPDIR','LANG','LC_ALL','USER','LOGNAME','__CF_USER_TEXT_ENCODING')}}
meta=subprocess.run([{str(cli)!r},'auth','status','--json'],env=env,capture_output=True,text=True,timeout=25)
try:info=json.loads(meta.stdout)
except ValueError:info={{}}
if meta.returncode!=0 or info.get('loggedIn') is not True or info.get('authMethod')!='claude.ai':sys.exit(41)
env.update(SKILL_FORGE_HOME={str(forge)!r},CLAUDE_CONFIG_DIR={str(src)!r})
proc=subprocess.run([{str(binary)!r},'run','--dry-run','--project',{str(repo)!r}],env=env,capture_output=True,text=True,timeout=145)
ok=proc.returncode==0 and '1 session(s), 0 error(s)' in proc.stdout and 'SKIP:' in proc.stdout and {challenge!r} in proc.stdout
sys.exit(0 if ok else 42)
""")
            wrapper.chmod(0o700);program=wrapper
        else:
            cli=b/"claude";cli.write_text("""#!/bin/sh
set -eu
/bin/cat >/dev/null
printf x >> "$HOME/calls"
test ! -e "$HOME/synthetic-auth-failure" || exit 7
printf '%s\\n' '{"is_error":false,"subtype":"success","structured_output":{"action":"skip","reason":"one synthetic session"}}'
""");cli.chmod(0o700);program=binary
        agent=ld.Agent(home,forge,t/"temporary-launch-dir",label=label)
        data=ld.config(label,home,forge,repo,program,cli,4,15,once=True,source=src)
        ld.require("StartCalendarInterval" not in ld.plistlib.loads(data),"정기 작업은 검사하지 않습니다.")
        installed=False
        with agent.lock(True):
            agent.prepare(data)
            try:
                agent.start();installed=True
                if a.live_synthetic:
                    agent.kick();code=wait_for(agent,1)
                    ld.require(code!=41,"launchd에서 구독 인증이 확인되지 않아 모델은 호출하지 않았습니다.")
                    ld.require(code==0,"구독 CLI의 합성 결과를 확인하지 못했습니다. 호출은 재시도하지 않습니다.")
                    ld.require(not recorded(),"미리보기가 기록을 변경했습니다.")
                    print("actual launchd subscription: 1 verified synthetic dry-run, no saved sessions")
                else:
                    (home/"synthetic-auth-failure").touch()
                    agent.kick();ld.require(wait_for(agent,1)!=0 and not recorded(),"인증 실패를 안전하게 처리하지 못했습니다.")
                    (home/"synthetic-auth-failure").unlink();agent.kick();code=wait_for(agent,2)
                    ld.require(code==0,f"합성 재시도 종료 코드 {code}, 가짜 CLI 호출 {(home/'calls').stat().st_size if (home/'calls').exists() else 0}회")
                    agent.kick();ld.require(wait_for(agent,3)==0,"중복 검사 실패")
                    ld.require(recorded()=={ids[0]} and (home/"calls").read_text()=="xx","프로젝트 범위나 중복 처리 오류")
                    print("actual launchd fake CLI: auth failure, recovery, scoped processing and zero duplicate calls")
            finally:
                if installed:agent.remove()
                else:
                    # The fresh random label belongs to this probe only after verified matching paths.
                    q=agent.query()
                    if q is not None:agent.owned(q,agent.data());agent.stop()
            ld.require(agent.query() is None and not ld.meta(agent.live),"임시 작업 정리를 확인하지 못했습니다.")
            print("temporary launchd job unloaded and removed")
if __name__=="__main__":
    try:main()
    except (ld.Problem,OSError,ValueError,subprocess.SubprocessError) as e:
        print(str(e) if isinstance(e,ld.Problem) else "합성 검사 도구 실행 실패. 개인 입력이나 공급자 오류는 출력하지 않습니다.")
        raise SystemExit(1)
