#!/usr/bin/env python3
"""Prepare and control one user's opt-in macOS daily batch. No shell command strings."""
import argparse
import contextlib
import fcntl
import hashlib
import os
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

LABEL = "io.github.dobbymin.skill-forge.daily"
CTL = "/bin/launchctl"

class Problem(Exception):
    pass

def require(ok, message):
    if not ok:
        raise Problem(message)

def meta(p):
    try:
        return p.lstat()
    except FileNotFoundError:
        return None

def directory(p):
    m=meta(p)
    return bool(m and stat.S_ISDIR(m.st_mode))

def safe_components(p, create=False):
    require(p.is_absolute(), "절대 경로가 필요합니다.")
    for d in reversed([p,*p.parents][:-1]):
        if meta(d) is None and create:
            try: d.mkdir(mode=0o700)
            except FileExistsError: pass
        require(directory(d), "실제 디렉터리가 아니거나 경로가 없습니다.")

def plain(p):
    m=meta(p)
    return bool(m and stat.S_ISREG(m.st_mode) and m.st_uid==os.getuid() and not m.st_mode&0o022)

def sync_dir(d):
    fd=os.open(d,os.O_RDONLY)
    try: os.fsync(fd)
    finally: os.close(fd)

def is_same(a,b):
    return plain(a) and plain(b) and os.path.samefile(a,b)

def confined_program(value,name):
    raw=Path(value) if value else Path(shutil.which(name) or "")
    require(raw.is_absolute() and raw.is_file() and os.access(raw,os.X_OK), "실행 파일을 찾을 수 없습니다.")
    # Keep the named CLI entry point (it may be a symlink to a versioned package).
    path=raw.parent.resolve(strict=True)/raw.name
    require(path.name==name and ":" not in str(path.parent),"지원하지 않는 실행 파일 이름 또는 경로입니다.")
    return path

def config(label,home,forge,repo,binary,claude,hour,minute,once=False,source=None):
    require(0<=hour<=23 and 0<=minute<=59, "예약 시간이 잘못되었습니다.")
    env={"HOME":str(home), "SKILL_FORGE_HOME":str(forge), "CLAUDE_CONFIG_DIR":str(source if source else home/".claude"),
         "PATH":str(claude.parent)+":/usr/bin:/bin:/usr/sbin:/sbin"}
    contents={"Label":label,"ProgramArguments":[str(binary),"run","--project",str(repo)],
              "WorkingDirectory":str(forge),"EnvironmentVariables":env,"RunAtLoad":False,"ProcessType":"Background",
              "StandardOutPath":"/dev/null","StandardErrorPath":"/dev/null","ExitTimeOut":30,
              "Umask":0o077}
    if not once:contents["StartCalendarInterval"]={"Hour":hour,"Minute":minute}
    return plistlib.dumps(contents,fmt=plistlib.FMT_XML,sort_keys=True)

class Agent:
    def __init__(self,home,forge,launchdir=None,label=LABEL,ctl=CTL):
        self.home=home;self.forge=forge
        self.base=forge/"launchd";self.prepared=self.base/(label+".plist");self.receipt=self.base/(label+".receipt")
        self.live=(launchdir if launchdir else home/"Library/LaunchAgents")/(label+".plist")
        self.label=label;self.ctl=ctl
        self.domain=f"gui/{os.getuid()}";self.target=self.domain+"/"+label
    def invoke(self,*args):
        return subprocess.run([self.ctl,*args],capture_output=True,text=True,timeout=35,env={"LANG":"C","PATH":"/usr/bin:/bin","HOME":str(self.home)})
    @contextlib.contextmanager
    def lock(self,create=False):
        safe_components(self.base,create)
        fd=os.open(self.base,os.O_RDONLY)
        try:fcntl.flock(fd,fcntl.LOCK_EX);yield
        finally:os.close(fd)
    def data(self):
        require(plain(self.prepared),"준비된 관리 설정이 없거나 변경됐습니다.")
        require(self.prepared.stat().st_size<=65536,"설정이 너무 큽니다.")
        raw=self.prepared.read_bytes()
        require(len(raw)<=65536,"설정이 너무 큽니다.")
        require(plain(self.receipt) and self.receipt.stat().st_size==64 and self.receipt.read_bytes()==hashlib.sha256(raw).hexdigest().encode(), "설정이나 소유 기록이 바뀌어 보존합니다.")
        c=plistlib.loads(raw)
        require(c.get("Label")==self.label and isinstance(c.get("ProgramArguments"),list) and len(c["ProgramArguments"])==4 and
                c["ProgramArguments"][1:3]==["run","--project"] and Path(c["ProgramArguments"][0]).is_absolute() and Path(c["ProgramArguments"][3]).is_absolute()
                and c.get("WorkingDirectory")==str(self.forge) and c.get("StandardOutPath")=="/dev/null" and c.get("StandardErrorPath")=="/dev/null",
                "이 레이블의 관리 설정이 아닙니다.")
        return c
    def prepare(self,data):
        require(meta(self.live) is None, "이미 시작 항목이 있습니다. 기존 파일을 덮지 않습니다.")
        if meta(self.prepared) is not None:
            self.data()
            require(self.prepared.read_bytes()==data,"다른 설정이 있습니다. 먼저 중지하고 제거하세요.")
            return
        require(meta(self.receipt) is None,"기존 기록은 덮지 않습니다.")
        with tempfile.NamedTemporaryFile(dir=self.base,prefix=".prepare-") as f:
            os.fchmod(f.fileno(),0o600); f.write(data);f.flush();os.fsync(f.fileno())
            os.link(f.name,self.prepared)
            try:
                with self.receipt.open("xb") as r:
                    os.fchmod(r.fileno(),0o600);r.write(hashlib.sha256(data).hexdigest().encode());r.flush();os.fsync(r.fileno())
                sync_dir(self.base)
            except BaseException:
                if os.path.samefile(f.name,self.prepared):self.prepared.unlink()
                raise
    def query(self):
        r=self.invoke("print",self.target)
        if r.returncode:
            # Missing service and unreachable GUI domain are not interchangeable.
            if re.search(r"could not find service|service not found",r.stderr+r.stdout,re.I):
                return None
            raise Problem("사용자 GUI 도메인이나 작업 상태를 확인할 수 없습니다.")
        text=r.stdout
        fields={}
        for line in text.splitlines():
            m=re.match(r"^\t(path|program|state|runs|pid|last exit code) = (.*)$",line)
            if m:fields[m[1]]=m[2]
        return fields
    def owned(self,q,c):
        if q is None:return
        require(is_same(self.prepared,self.live) and q.get("path") in (str(self.live),str(self.prepared)) and q.get("program")==c["ProgramArguments"][0],
                "같은 레이블의 다른 작업이 있어 변경하지 않습니다.")
    def start(self):
        c=self.data();safe_components(self.live.parent,True);q=self.query();self.owned(q,c)
        if q is not None:return
        existed=meta(self.live) is not None
        if existed:require(is_same(self.prepared,self.live),"다른 시작 항목이 있어 중단합니다.")
        else:os.link(self.prepared,self.live);sync_dir(self.live.parent)
        result=self.invoke("bootstrap",self.domain,str(self.live))
        q=self.query()
        if result.returncode or q is None:
            if q is None and not existed and is_same(self.prepared,self.live):
                self.live.unlink();sync_dir(self.live.parent)
            raise Problem("배치를 시작하지 못했습니다. GUI 로그인 여부와 상태를 확인하세요.")
        self.owned(q,c)
    def stop(self):
        if meta(self.live.parent) is not None:safe_components(self.live.parent)
        c=self.data();q=self.query();self.owned(q,c)
        if meta(self.live) is not None:require(is_same(self.prepared,self.live),"다른 시작 항목은 제거하지 않습니다.")
        if q is not None:
            require(self.invoke("bootout",self.target).returncode==0,"중지 요청에 실패했습니다.")
            end=time.monotonic()+15
            while self.query() is not None:
                require(time.monotonic()<end, "중지 중입니다. 잠시 후 상태를 확인하세요.")
                time.sleep(.1)
        if meta(self.live) is not None:
            require(is_same(self.prepared,self.live),"시작 항목이 바뀌어 보존했습니다.")
            self.live.unlink();sync_dir(self.live.parent)
    def remove(self):
        self.stop()
        self.data()
        self.prepared.unlink();self.receipt.unlink();sync_dir(self.base)
    def status(self):
        c=self.data();q=self.query();self.owned(q,c)
        if q is None: print("준비됨 (현재 중지)");return
        def value(k):return str(int(q[k])) if (q.get(k) or "").isdecimal() else "미확인"
        print("실행 중" if q.get("state")=="running" else "로드됨 (예약 대기)")
        print("실행 횟수:",value("runs"),"/ 마지막 종료 코드:",value("last exit code"))
    def kick(self):
        c=self.data();q=self.query();self.owned(q,c);require(q is not None,"먼저 start를 실행하세요.")
        require(self.invoke("kickstart",self.target).returncode==0,"실행을 요청하지 못했습니다.") # Never -k.

def main():
    ap=argparse.ArgumentParser(description="macOS 사용자 세션의 명시적 프로젝트 배치")
    sub=ap.add_subparsers(dest="op",required=True)
    p=sub.add_parser("install");p.add_argument("--project",type=Path,required=True);p.add_argument("--binary");p.add_argument("--claude")
    p.add_argument("--hour",type=int,default=4);p.add_argument("--minute",type=int,default=15)
    for k in ("start","stop","status","uninstall","run-now"):sub.add_parser(k)
    a=ap.parse_args()
    require(sys.platform=="darwin" and os.getuid()!=0,"macOS 사용자 로그인 세션에서 실행하세요.")
    home=Path.home().resolve(strict=True);forge=Path(os.environ.get("SKILL_FORGE_HOME",str(home/".skill-forge"))).absolute()
    safe_components(forge);agent=Agent(home,forge)
    with agent.lock(a.op=="install"):
        if a.op=="install":
            repo=a.project.resolve(strict=True);exe=confined_program(a.binary,"skill-forge");cli=confined_program(a.claude,"claude")
            validate=subprocess.run([str(exe),"list"],cwd=repo,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,env={"PATH":"/usr/bin:/bin","HOME":str(home),"SKILL_FORGE_HOME":str(forge)},timeout=30)
            require(validate.returncode==0,"프로젝트를 먼저 init하고 미완료 작업을 정리하세요.")
            source=Path(os.environ.get("CLAUDE_CONFIG_DIR",str(home/".claude")))
            require(source.is_absolute(),"CLAUDE_CONFIG_DIR는 절대 경로여야 합니다.")
            agent.prepare(config(LABEL,home,forge,repo,exe,cli,a.hour,a.minute,source=source))
            print("설정을 준비했습니다. start 전에는 예약하지 않습니다.")
        elif a.op=="start":agent.start();print("예약을 시작했습니다.")
        elif a.op=="stop":agent.stop();print("중지했습니다. 다음 로그인에도 시작하지 않습니다.")
        elif a.op=="uninstall":agent.remove();print("일정만 제거했습니다. 학습 기록은 유지합니다.")
        elif a.op=="status":agent.status()
        else:agent.kick();print("수집을 요청했습니다.")
if __name__=="__main__":
    try:main()
    except (Problem,OSError,ValueError,subprocess.SubprocessError,plistlib.InvalidFileException) as e:
        print(str(e) if isinstance(e,Problem) else "작업을 완료하지 못했습니다. 파일 권한과 GUI 세션을 확인하세요.",file=sys.stderr)
        sys.exit(1)
