"""Synthetic capacity samples and isolated dummy children, no EDA installation."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch, Mock
from sf_signoff import memory

M = memory.MIB
BUDGET = dict(peak_mib=32, ram_reserve_mib=8, swap_reserve_mib=2,
              work_mib=36, disk_reserve_mib=4, poll_ms=100, timeout_s=4, grace_s=1)


def probe(ram=64, swap=8, disk=64):
    return dict(ram_bytes=ram*M, swap_bytes=swap*M, disk_bytes=disk*M,
                cgroup_free_bytes={"memory": None, "swap": None, "combined": None})


class Capacity(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.fs = Path(tmp.name)
        self.proc = self.fs/"proc"
        (self.proc/"self").mkdir(parents=True)
        (self.proc/"meminfo").write_text("MemAvailable: 131072 kB\nSwapFree: 16384 kB\n")
        self.mount = self.fs/"resources"
        self.scope = self.mount/"parent"/"nested"
        self.scope.mkdir(parents=True)
        self.membership = self.proc/"self"/"cgroup"
        self.mountinfo = self.proc/"self"/"mountinfo"
        self.membership.write_text("0::/parent/nested\n")
        self.mountinfo.write_text("1 2 0:3 / /resources rw - cgroup2 sys rw\n")
        (self.mount/"cgroup.controllers").write_text("cpu memory pids\n")
        for d in (self.scope, self.scope.parent):
            for file, value in {"memory.max":"max", "memory.current":8*M, "memory.swap.max":"max",
                                "memory.swap.current":M}.items():
                (d/file).write_text(str(value))

    def snapshot(self):
        with patch.object(memory.shutil, "disk_usage", return_value=Mock(free=100*M)):
            return memory._snapshot(self.fs, self.proc, self.fs)

    def test_v2_parent_high_nested_swap_and_visible_mount(self):
        (self.scope.parent/"memory.max").write_text(str(90*M))
        (self.scope.parent/"memory.high").write_text(str(64*M))
        (self.scope/"memory.swap.max").write_text(str(4*M))
        r = self.snapshot()
        self.assertEqual(r["host"], {"mem_available_bytes":128*M, "swap_free_bytes":16*M})
        self.assertEqual(r["ram_bytes"], 56*M)
        self.assertEqual(r["swap_bytes"], 3*M)
        self.assertEqual(r["disk_bytes"], 100*M)
        self.assertEqual(r["cgroup_version"], 2)
        self.mountinfo.write_text("1 2 0:3 /parent /resources/parent rw - cgroup2 sys rw\n")
        self.assertEqual(self.snapshot(), r)

    def test_legacy_linux_path_and_atomic_write_apis(self):
        self.assertEqual(self.snapshot()["ram_bytes"],128*M)
        self.mountinfo.write_text("1 2 0:3 /unrelated /resources rw - cgroup2 sys rw\n")
        with self.assertRaises(ValueError):
            self.snapshot()
        self.membership.write_text("0::/\n")
        self.assertEqual(self.snapshot()["ram_bytes"],128*M)
        target=self.fs/"diagnostic.json"
        with patch.object(Path, "unlink", lambda p: os.unlink(str(p))):
            memory.save(target, {"status":"a"})
            memory.save(target, {"status":"b"})
            with patch.object(memory.os, "replace", side_effect=OSError("full")):
                with self.assertRaises(OSError):
                    memory.save(target, {"status":"c"})
        self.assertEqual(json.loads(target.read_bytes()), {"status":"b"})
        self.assertEqual(sorted(p.name for p in self.fs.iterdir()), ["diagnostic.json","proc","resources"])

    def test_v1_memsw_not_counted_as_independent_swap(self):
        self.membership.write_text("0::/other\n3:memory:/parent/nested\n")
        self.mountinfo.write_text("1 2 0:3 / /resources rw - cgroup sys rw,memory\n")
        for d in (self.scope, self.scope.parent, self.mount):
            for file, value in {"memory.limit_in_bytes":64*M, "memory.usage_in_bytes":16*M,
                                "memory.memsw.limit_in_bytes":64*M, "memory.memsw.usage_in_bytes":23*M}.items():
                (d/file).write_text(str(value))
        sample = self.snapshot()
        self.assertEqual(sample["cgroup_version"], 1)
        self.assertEqual(sample["ram_bytes"], 48*M)
        with patch.object(memory, "sample", return_value=sample):
            info = memory.preflight(self.fs, BUDGET)
            self.assertEqual(info["status"], "BUDGET_REFUSED")
            self.assertEqual(info["reasons"], ["MEMSW"])

    def test_unsupported_limits_or_incomplete_read_are_not_unlimited(self):
        for file, bad in [(self.membership,"0::/../../unknown"), (self.mountinfo,""),
                          (self.scope/"memory.current","?"), (self.scope/"memory.swap.max","-1"),
                          (self.proc/"meminfo","MemAvailable: 1 kB\n")]:
            old = file.read_bytes()
            file.write_text(bad)
            with patch.object(memory, "sample", side_effect=lambda _: self.snapshot()):
                report = memory.preflight(self.fs, BUDGET)
                self.assertEqual(report["status"], "INSUFFICIENT_SAMPLE", file.name)
            file.write_bytes(old)
        (self.scope/"memory.max").unlink()
        with self.assertRaises(OSError):
            self.snapshot()

    def test_staging_and_strict_units(self):
        with patch.object(memory, "sample", return_value=probe(40, 2, 40)):
            self.assertEqual(memory.preflight(self.fs, BUDGET)["status"], "PRECHECK_OK")
            self.assertEqual(memory.preflight(self.fs, BUDGET, 1)["reasons"], ["DISK"])
        with patch.object(memory, "sample", return_value=probe(39,1,39)):
            self.assertEqual(memory.preflight(self.fs, BUDGET)["reasons"], ["RAM","SWAP","DISK"])
        for bad in [None, {}, dict(BUDGET, peak_mib=True), dict(BUDGET, timeout_s=0),
                    dict(BUDGET, free_mib=3), dict(BUDGET, poll_ms=4500), dict(BUDGET, swap_reserve_mib=-1)]:
            with self.assertRaises(ValueError):
                memory.budget(bad)

    def test_only_own_session_members_counted(self):
        for pid, state, pg, sid, rss in [(17,"S",17,17,100), (18,"D",17,17,200),
                                         (19,"Z",17,17,300), (20,"R",17,20,500), (21,"R",21,17,700)]:
            d = self.proc/str(pid)
            d.mkdir()
            (d/"stat").write_text(f"{pid} (x ) worker) {state} 1 {pg} {sid} "+"0 "*17+str(rss))
        with patch.object(memory.os,"geteuid",return_value=self.fs.stat().st_uid,create=True), \
             patch.object(memory.os,"sysconf",return_value=4096,create=True):
            self.assertEqual(memory._members(17,self.proc), (2, 300*4096))


class Monitor(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.path = self.work/"sample.json"

    def observe(self, samples, code=0, warning=False, exited=(False,True), rss=M):
        child = Mock()
        child.exited.side_effect = exited
        child.members.side_effect = [(1,rss),(0,0)]
        child.finish.return_value = code
        child.stop.return_value = -15
        with patch.object(memory,"sample",side_effect=samples), \
             patch.object(memory,"_Child",return_value=child) as create, \
             patch.object(memory.time,"sleep"), (self.work/"stage.log").open("wb") as log:
            if warning:
                log.write(b" "*65520+b"Less than 10% of physical memory is available.\n")
                log.flush()
            result = memory.supervise("xact", ["fixture"], self.work, {}, log, BUDGET, self.path)
        self.assertEqual(result, json.loads(self.path.read_bytes()))
        self.assertFalse(result["release_allowed"])
        return result, child, create

    def test_precheck_refuses_before_launch(self):
        for pre, status in [(probe(ram=39),"BUDGET_REFUSED"), (OSError("no probe"),"INSUFFICIENT_SAMPLE")]:
            r, _, create = self.observe([pre])
            self.assertEqual(r["status"], status)
            self.assertIsNone(r["exit_code"])
            create.assert_not_called()

    def test_memory_disk_or_probe_loss_stops_group(self):
        for during,status in [(probe(ram=7),"MEMORY_WARNING"),(probe(swap=1),"MEMORY_WARNING"),
                              (probe(disk=3),"DISK_PRESSURE"), (OSError(),"INSUFFICIENT_SAMPLE")]:
            r, child, _ = self.observe([probe(),during])
            self.assertEqual(r["status"], status)
            child.stop.assert_called_once_with(1)
            self.assertEqual(r["exit_code"], -15)
        r,child,_ = self.observe([probe(),probe()],rss=33*M)
        self.assertEqual(r["reasons"], ["GROUP_RSS"])
        child.stop.assert_called_once_with(1)

    def test_zero_exit_is_not_sufficient(self):
        r, _, _ = self.observe([probe()]*3, exited=(True,))
        self.assertEqual(r["status"], "INSUFFICIENT_SAMPLE")
        r, _, _ = self.observe([probe()]*3, warning=True)
        self.assertEqual(r["status"], "MEMORY_WARNING")
        r, _, _ = self.observe([probe()]*3, code=255)
        self.assertEqual(r["status"], "FAILED")
        self.assertEqual(r["exit_code"], 255)
        r, child, _ = self.observe([probe()]*3)
        self.assertEqual(r["status"], "SUCCESS")
        self.assertEqual(r["live_samples"], 1)
        self.assertEqual(r["samples"], 2)
        child.stop.assert_not_called()

    def test_timeout_and_cancellation_leave_diagnostics(self):
        with patch.object(memory.time,"monotonic",side_effect=[0,5,5]):
            r, child, _ = self.observe([probe()])
            self.assertEqual(r["status"], "TIMEOUT")
            child.stop.assert_called_once_with(1)
        with self.assertRaises(KeyboardInterrupt):
            self.observe([probe(),KeyboardInterrupt()])
        self.assertEqual(json.loads(self.path.read_bytes())["status"],"INTERRUPTED")

    def test_dummy_subprocess_launch_and_exit(self):
        # No EDA binaries. On Windows replace only the Linux group counters
        # and waitid while retaining Popen, log redirection and process wait.
        calls = []
        def exited(owner):
            calls.append(1)
            if len(calls) >= 2:
                owner.child.wait(timeout=4)
                return True
            return False
        with patch.object(memory,"sample",return_value=probe()), \
             patch.object(memory._Child,"exited",exited), \
             patch.object(memory._Child,"members",side_effect=[(1,M),(0,0)]), \
             (self.work/"dummy.log").open("wb") as log:
            result = memory.supervise("xact",[sys.executable,"-I","-B","-c","print('synthetic output')"],
                                       self.work,os.environ.copy(),log,BUDGET,self.path)
        self.assertEqual(result["status"], "SUCCESS")
        self.assertEqual((self.work/"dummy.log").read_text().strip(),"synthetic output")

    def test_never_signal_a_reaped_or_unowned_group(self):
        owner = object.__new__(memory._Child)
        owner.child = Mock(pid=127,returncode=0)
        with patch.object(memory.os,"killpg",create=True) as send:
            with self.assertRaises(RuntimeError):
                owner._signal(signal.SIGTERM)
            send.assert_not_called()

    def test_escalation_sends_only_to_the_anchored_group(self):
        owner = object.__new__(memory._Child)
        owner.child = Mock(pid=712, returncode=None)
        owner.child.wait.return_value = -9
        with patch.object(memory.os, "killpg", create=True) as send, \
             patch.object(memory.os, "getpgrp", return_value=317, create=True), \
             patch.object(memory.os, "waitid", return_value=None, create=True) as anchor, \
             patch.multiple(memory.os, P_PID=1,WEXITED=4,WNOHANG=1,WNOWAIT=8,create=True), \
             patch.object(memory.signal,"SIGKILL",9,create=True), \
             patch.object(memory.time,"monotonic",side_effect=[1,3]):
            self.assertEqual(owner.stop(1),-9)
            self.assertEqual([call[0] for call in send.call_args_list],[(712,signal.SIGTERM),(712,9)])
            self.assertEqual([call[0] for call in anchor.call_args_list],[(1,712,13),(1,712,13)])
            anchor.side_effect = ChildProcessError
            with self.assertRaises(ChildProcessError):
                owner._signal(signal.SIGTERM)
            self.assertEqual(send.call_count,2)

    def test_legacy_waitid_nohang_and_wrong_leader(self):
        owner=object.__new__(memory._Child)
        owner.child=Mock(pid=712,returncode=None)
        states=[None,Mock(si_pid=0),Mock(si_pid=712),Mock(si_pid=713)]
        with patch.object(memory.os,"waitid",side_effect=states,create=True), \
             patch.multiple(memory.os,P_PID=1,WEXITED=4,WNOHANG=1,WNOWAIT=8,create=True), \
             patch.object(memory.os,"killpg",create=True) as send:
            self.assertFalse(owner.exited())
            self.assertFalse(owner.exited())
            self.assertTrue(owner.exited())
            with self.assertRaises(ChildProcessError):
                owner._signal(signal.SIGTERM)
            send.assert_not_called()


    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux session ownership")
    def test_linux_pressure_targets_only_new_group(self):
        # A waiting Python grandchild stays in the child's process group.
        script = ("import subprocess,sys,time; "
                  "p=subprocess.Popen([sys.executable,'-I','-B','-c','import time; time.sleep(8)']); "
                  "print(p.pid,flush=True);time.sleep(8)")
        limits=dict(BUDGET, peak_mib=256, timeout_s=5)
        attempts = 0
        def mocked(_):
            nonlocal attempts
            attempts += 1
            return probe(ram=7 if attempts > 2 and (self.work/"dummy.log").stat().st_size else 1024)
        with patch.object(memory,"sample",side_effect=mocked), (self.work/"dummy.log").open("wb") as log:
            result = memory.supervise("xact",[sys.executable,"-I","-B","-c",script],
                                      self.work,os.environ.copy(),log,limits,self.path)
        self.assertEqual(result["status"], "MEMORY_WARNING")
        self.assertIn(result["exit_code"], (-signal.SIGTERM,-signal.SIGKILL))
        self.assertNotIn("CLEANUP_UNCONFIRMED",result["reasons"])


class PlanIntegration(unittest.TestCase):
    def setUp(self):
        import test_sf_analysis
        from sf_signoff import pex
        self.pex=pex
        self.case=test_sf_analysis.AuthorizedExtraction()
        self.addCleanup(self.case.doCleanups)
        self.case.setUp()
        self.case.plan_data["resource_budget"]=BUDGET
        self.case.pin=self.case.write_plan()

    def test_legacy_extractor_syntax_and_path_boundaries(self):
        import ast
        folder=Path(memory.__file__).resolve().parent
        for name in ("memory","xact","pex","parasitics","reports"):
            src=(folder/(name+".py")).read_text(encoding="utf8")
            kwargs = {"feature_version":(3,6)} if (3,9) <= sys.version_info < (3,13) else {}
            tree=ast.parse(src,**kwargs)
            self.assertFalse(any(isinstance(n,ast.Attribute) and n.attr in
                                 ("is_relative_to","removesuffix","removeprefix") for n in ast.walk(tree)))
        self.assertTrue(self.pex.is_within(self.case.db,self.case.db))
        self.assertTrue(self.pex.is_within(self.case.db/"r6",self.case.db))
        self.assertFalse(self.pex.is_within(self.case.root/"db-overlap",self.case.db))
        with self.assertRaisesRegex(ValueError,"separate output"):
            self.case.execute("db/reject")
        self.case.mock.assert_not_called()

    def test_rejected_plan_does_not_stage_or_start(self):
        with patch.object(memory, "sample", return_value=probe(disk=40)):
            with self.assertRaisesRegex(ValueError,"BUDGET_REFUSED"):
                self.case.execute()
        out=self.case.root/"out"
        self.assertFalse((out/"run").exists())
        self.assertEqual(self.pex.obj(out/"capacity.json")["reasons"], ["DISK"])
        self.case.mock.assert_not_called()

    def test_mocked_tool_receipt_binds_both_samples(self):
        pex=self.pex
        def launch(argv,work,env,log):
            self.case.process(argv,cwd=work,env=env,stdin=subprocess.DEVNULL,
                              stdout=log,stderr=subprocess.STDOUT,timeout=4)
            log.flush()
            child=Mock()
            child.exited.side_effect=[False,True]
            child.members.side_effect=[(1,M),(0,0)]
            child.finish.return_value=0
            return child
        with patch.object(memory,"sample",return_value=probe()), \
             patch.object(memory,"_Child",side_effect=launch),patch.object(memory.time,"sleep"):
            self.case.execute()
        out=self.case.root/"out"
        rec=pex.obj(out/"run"/"receipt.json")
        self.assertEqual(rec["capacity_sha256"],pex.digest(out/"capacity.json"))
        for step in rec["steps"]:
            self.assertEqual(step["status"],"SUCCESS")
            path=out/(step["stage"]+".resources.json")
            self.assertEqual(pex.digest(path),step["resource_sha256"])
            self.assertFalse(pex.obj(path)["release_allowed"])
        self.case.mock.assert_not_called()

    def test_pressure_rejects_even_with_zero_child_exit(self):
        child=Mock()
        child.members.return_value=(1,33*M)
        child.stop.return_value=0
        with patch.object(memory,"sample",return_value=probe()),patch.object(memory,"_Child",return_value=child):
            with self.assertRaisesRegex(ValueError,"MEMORY_WARNING"):
                self.case.execute()
        out=self.case.root/"out"
        step=self.pex.obj(out/"run"/"execution.json")["steps"][0]
        self.assertEqual(step["status"],"MEMORY_WARNING")
        self.assertFalse((out/"run"/"receipt.json").exists())
        self.assertFalse((out/"pex").exists())


if __name__=="__main__":
    unittest.main()
