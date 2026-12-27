"""Actual pinned provider worker: all HTTP and owner credentials mocked."""
import unittest
from unittest.mock import patch
from test_real_one_original import Tests as Existing,denied,baseline
from provider_worker import start_offline_fixture,start_live,FixtureGrant,Command
from offline_lab import Refused
from test_one_original import REF
GRANT=FixtureGrant("fixture-worker",1)
OTHER=FixtureGrant("fixture-worker",2)

class WorkerTests(unittest.TestCase):
    def run_commands(self,commands,**kwargs):
        results=[];auth_inputs=[];sessions=[];end=[]
        def runner(ref,output,report,observe):
            w=start_offline_fixture(ref,output,GRANT,lifetime=5,operation_seconds=2)
            try:
                ready=w.wait_ready(2);self.assertEqual(ready.state,"ready")
                for cmd,grant in commands:
                    results.append(w.request(cmd,grant,timeout=1))
                if commands and commands[-1][0] is Command.CLOSE and commands[-1][1]==GRANT:
                    self.assertTrue(w.join(1));end.append(w.snapshot())
                else:
                    w.cancel(GRANT);self.assertTrue(w.join(1));end.append(w.snapshot())
                return results[-1] if results else ready
            finally:
                w.cancel(GRANT);self.assertTrue(w.join(1))
        out,calls,phases,stage=Existing().perform(runner=runner,auth_inputs=auth_inputs,session_observations=sessions,**kwargs)
        return results,calls,stage,auth_inputs,sessions,end
    def test_actual_provider_one_signin_fixed_operations(self):
        commands=[(Command.COUNT,OTHER),(Command.FETCH_SELECTED,GRANT),
                  (Command.COUNT,GRANT),(Command.COUNT,GRANT),
                  (Command.VALIDATE_SELECTED,GRANT),(Command.FETCH_SELECTED,GRANT),
                  (Command.FETCH_SELECTED,GRANT),(Command.CLOSE,GRANT)]
        with patch("pyicloud_ipd.base.PyiCloudPasswordFilter",side_effect=AssertionError("password filter must never be created")) as filter_ctor:
            result,calls,stage,inputs,sessions,end=self.run_commands(commands,full_range=True)
            filter_ctor.assert_not_called()
        self.assertEqual(inputs,[254,256,6])
        self.assertEqual([r.phase for r in result],[
            "wrong_grant","wrong_order_or_consumed","count","wrong_order_or_consumed",
            "selection_validated","original_verified","wrong_order_or_consumed","close_accepted"])
        self.assertEqual(result[2].count,42);self.assertGreater(result[5].verified_bytes,0)
        self.assertEqual(len(calls),11);self.assertEqual(stage,[True])
        regular=[s for method,path,s in sessions if method!="GET" or path!="/B/synthetic"]
        self.assertEqual(len({id(s) for s in regular}),1)
        sterile=[s for method,path,s in sessions if method=="GET" and path=="/B/synthetic"]
        self.assertEqual(len(sterile),1);self.assertIsNot(sterile[0],regular[0])
        self.assertEqual(len(regular[0].cookies),0)
        self.assertEqual(regular[0].service.session_data,{})
        self.assertIsNone(regular[0].service.password_filter)
        with self.assertRaises(Refused):regular[0].service.password_provider()
        self.assertEqual(inputs,[254,256,6])
        self.assertEqual(end[0].state,"closed")
    def test_actual_mismatch_no_cdn_no_repeat(self):
        commands=[(Command.COUNT,GRANT),(Command.VALIDATE_SELECTED,GRANT),
            (Command.FETCH_SELECTED,GRANT),(Command.VALIDATE_SELECTED,GRANT),(Command.CLOSE,GRANT)]
        result,calls,stage,inputs,sessions,end=self.run_commands(commands,mismatch=True)
        self.assertEqual(inputs,[254,256,6]);self.assertEqual(len(calls),10);self.assertEqual(stage,[])
        self.assertEqual(result[1].phase,"rank0_name")
        self.assertEqual(result[2].phase,"schedule_blocked");self.assertEqual(result[3].phase,"schedule_blocked")
        self.assertEqual(end[0].state,"closed")
    def test_cancel_after_count_no_rank_no_get(self):
        result,calls,stage,inputs,sessions,end=self.run_commands([(Command.COUNT,GRANT)])
        self.assertEqual(result[0].count,42);self.assertEqual(inputs,[254,256,6])
        self.assertEqual(len(calls),9);self.assertEqual(stage,[])
        self.assertEqual(end[0].state,"cancelled")
    def test_count_failure_no_regrant_or_password_retry(self):
        commands=[(Command.COUNT,GRANT),(Command.COUNT,GRANT),(Command.VALIDATE_SELECTED,GRANT),(Command.CLOSE,GRANT)]
        result,calls,stage,inputs,sessions,end=self.run_commands(commands,count_failure=True)
        self.assertEqual(result[0].status,"unavailable")
        self.assertEqual(result[0].phase,"count_request")
        self.assertEqual(result[1].phase,"schedule_blocked")
        self.assertEqual(result[2].phase,"schedule_blocked")
        self.assertEqual(inputs,[254,256,6]);self.assertEqual(stage,[])
        self.assertEqual(len(calls),9);self.assertEqual(end[0].state,"closed")
    def test_fixture_entry_default_no_owner_prompt(self):
        with patch("metadata_login_child.local_secret") as secret:
            w=start_offline_fixture(REF,None,GRANT,lifetime=1,operation_seconds=0.5)
            self.assertTrue(w.join(1))
            self.assertEqual(w.snapshot().state,"failed")
            self.assertEqual(w.snapshot().phase,"disabled")
            secret.assert_not_called()
    def test_exact_prepared_patch_preserves_stock_filter_branch(self):
        import ast
        from pathlib import Path
        from prepared_patch import prepared_sources
        root=Path(__file__).resolve().parents[2]
        _,sources=prepared_sources(root/"target/wheel-audit/icloudpd-1.36.2-py3-none-any.whl")
        tree=ast.parse(sources["pyicloud_ipd/base.py"])
        guards=[n for n in ast.walk(tree) if isinstance(n,ast.If) and
            ast.unparse(n.test)=="not self.memory_only" and
            any(isinstance(x,ast.Call) and ast.unparse(x.func)=="PyiCloudPasswordFilter" for x in ast.walk(n))]
        self.assertEqual(len(guards),1)
        self.assertIn("LOGGER.addFilter(self.password_filter)",ast.unparse(guards[0]))
    def test_live_start_disabled(self):
        with self.assertRaises(Refused):start_live()
    def test_no_forbidden_events(self):
        self.assertEqual(tuple(denied),baseline)
if __name__=="__main__":unittest.main()