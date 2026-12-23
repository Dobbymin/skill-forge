import importlib.util
import os
from pathlib import Path
import plistlib
import subprocess
import tempfile
import unittest

spec=importlib.util.spec_from_file_location("forge_launchd",Path(__file__).resolve().parents[1]/"scripts/launchd.py")
ld=importlib.util.module_from_spec(spec)
spec.loader.exec_module(ld)

class Mock(ld.Agent):
    running=False
    def invoke(self,*args):
        op=args[0];code=0;out="";err=""
        if op=="print":
            if not self.running:code=113;err="Could not find service"
            else:out=f"\tpath = {self.live}\n\tprogram = {self.data()['ProgramArguments'][0]}\n\tstate = waiting\n\truns = 1\n\tlast exit code = 0\n"
        elif op=="bootstrap":self.running=True
        elif op=="bootout":self.running=False
        elif op=="kickstart":assert "-k" not in args
        else:raise AssertionError(op)
        return subprocess.CompletedProcess(args,code,out,err)

class LaunchdTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name).resolve();self.home=self.root/"home";self.home.mkdir();self.forge=self.root/"forge";self.forge.mkdir()
        self.a=Mock(self.home,self.forge,self.root/"jobs")
        self.data=ld.config(self.a.label,self.home,self.forge,self.root/"project",self.root/"bin/skill-forge",self.root/"cli/claude",4,15)
    def test_prepare_start_stop_resume_and_remove_preserve_other_files(self):
        with self.a.lock(True):
            self.a.prepare(self.data);self.assertFalse(self.a.live.exists())
            spec=plistlib.loads(self.data)
            self.assertEqual(spec["StartCalendarInterval"],{"Hour":4,"Minute":15})
            self.assertEqual(spec["ProgramArguments"][1:3],["run","--project"])
            self.assertEqual(set(spec["EnvironmentVariables"]),{"HOME","PATH","SKILL_FORGE_HOME","CLAUDE_CONFIG_DIR"})
            self.assertEqual(spec["StandardOutPath"],"/dev/null");self.assertEqual(spec["StandardErrorPath"],"/dev/null")
            self.a.start();self.a.start();self.a.kick();self.assertTrue(os.path.samefile(self.a.live,self.a.prepared))
            other=self.a.live.parent/"some-other-agent.plist";other.write_text("keep me")
            data=self.forge/"irrelevant-state";data.write_text("keep me")
            self.a.stop();self.assertFalse(self.a.live.exists());self.assertTrue(self.a.prepared.exists())
            self.a.start();self.a.remove()
            self.assertFalse(self.a.live.exists());self.assertFalse(self.a.prepared.exists())
            self.assertEqual(other.read_text(),"keep me");self.assertEqual(data.read_text(),"keep me")
    def test_custom_collection_root_is_not_replaced_with_default(self):
        custom=self.root/"synthetic-only"
        cfg=plistlib.loads(ld.config(self.a.label,self.home,self.forge,self.root/"project",self.root/"bin/skill-forge",self.root/"cli/claude",0,0,source=custom))
        self.assertEqual(cfg["EnvironmentVariables"]["CLAUDE_CONFIG_DIR"],str(custom))
    def test_existing_or_edited_job_is_not_taken_over(self):
        with self.a.lock(True):
            self.a.prepare(self.data)
            self.a.live.parent.mkdir()
            self.a.live.write_bytes(self.data) # even an identical unrelated file has a different inode
            with self.assertRaises(ld.Problem):self.a.start()
            with self.assertRaises(ld.Problem):self.a.remove()
            self.assertEqual(self.a.live.read_bytes(),self.data)
            self.a.live.unlink();self.a.start();self.a.live.write_bytes(self.data+b" ")
            with self.assertRaises(ld.Problem):self.a.stop()
            self.assertTrue(self.a.running)
    def test_symlink_parent_is_rejected_before_job_creation(self):
        with self.a.lock(True):
            self.a.prepare(self.data)
            target=self.root/"unrelated";target.mkdir();self.a.live.parent.symlink_to(target,target_is_directory=True)
            with self.assertRaises(ld.Problem):self.a.start()
            self.assertEqual(list(target.iterdir()),[])
if __name__=="__main__":unittest.main()
