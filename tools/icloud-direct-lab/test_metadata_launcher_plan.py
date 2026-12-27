from unittest import TestCase,main
from unittest.mock import patch
from pathlib import Path
from tempfile import TemporaryDirectory
import json
from metadata_launcher_plan import OwnerAcceptance,build_plan,authorize_launch
from metadata_entry import entry,CHILD_PHASES
from metadata_trial_native import validate_result,unavailable,consume_one_time_trial,TRIAL_MARKER_NAME
import metadata_entry
import metadata_login_child
import sys
from offline_lab import Refused
class LauncherTests(TestCase):
    def test_plan_fixed_arguments_and_disabled_gate(self):
        with TemporaryDirectory() as d:
            root=Path(d);plan=build_plan(root/"runtime",root/"output")
            self.assertEqual(plan.args[1:3],("-I","-B"))
            self.assertEqual(len(plan.args),5)
            self.assertEqual(plan.deadline_seconds,300)
            self.assertEqual(plan.native_capability,"internetClient")
            for a in (OwnerAcceptance(False,True,True,True),OwnerAcceptance(True,True,False,True)):
                with self.assertRaises(Refused):authorize_launch(plan,a)
            with patch("metadata_launcher_plan.TRIAL_ACTIVATED",False):
                with self.assertRaises(Refused):authorize_launch(plan,OwnerAcceptance(True,True,True,True))
            # Pure plan consent gate only: never native launch or account.
            with patch("metadata_launcher_plan.TRIAL_ACTIVATED",True), patch("metadata_launcher_plan.LIVE_METADATA_ENABLED",True):
                self.assertEqual(authorize_launch(plan,OwnerAcceptance(True,True,True,True)),plan)
    def test_child_output_sanitized_without_prompt(self):
        with TemporaryDirectory() as d:
            p=Path(d)/"aggregate.json"
            # Synthetic refusal only; actual login entry is explicitly mocked.
            def fail(report):
                report("dependency_import")
                raise Refused("FAKE_private_detail@example.invalid")
            with patch("metadata_entry.bootstrap"), patch("metadata_login_child.owner_count_only",side_effect=fail):
                self.assertEqual(entry([str(p)]),1)
                self.assertEqual(json.loads(p.read_text()),{"status":"unavailable","phase":"dependency_import"})
                with self.assertRaises(FileExistsError):entry([str(p)])
            with self.assertRaises(ValueError):entry(["invalid"])
    def test_bootstrap_exact_local_packages_and_no_fallback(self):
        with TemporaryDirectory() as d:
            root=Path(d);entry_file=root/"metadata_entry.py"
            with patch.object(metadata_entry,"__file__",str(entry_file)), patch.object(sys,"path",["pinned-stdlib"]):
                with self.assertRaises(RuntimeError):metadata_entry.bootstrap()
                (root/"packages").mkdir()
                metadata_entry.bootstrap()
                self.assertEqual(sys.path,[str(root),str(root/"packages"),"pinned-stdlib"])
    def test_one_time_marker_prevents_replay_even_after_failure(self):
        with TemporaryDirectory() as d:
            marker=Path(d)/TRIAL_MARKER_NAME
            previous=Path(d)/"owner-count-console-20261226-6c42.consumed"
            previous.write_bytes(b"")
            self.assertNotEqual(marker,previous)
            consume_one_time_trial(marker)
            self.assertEqual(marker.read_bytes(),b"")
            self.assertTrue(previous.exists())
            with self.assertRaises(FileExistsError):consume_one_time_trial(marker)
    def test_result_allowlist_and_no_arbitrary_phase(self):
        for phase in CHILD_PHASES:
            self.assertEqual(validate_result({"status":"unavailable","phase":phase},1)["phase"],phase)
        for bad in [
            None,[],{"status":"unavailable"},{"status":"unavailable","phase":"FAKE_secret"},
            {"status":"unavailable","phase":"account_input","password":"FAKE_password"},
            {"status":"unavailable","phase":[]},{"status":"ok","visible_cloud_count":True},
        ]:
            with self.assertRaises(Refused):validate_result(bad,1)
        with self.assertRaises(Refused):validate_result({"status":"unavailable","phase":"account_input"},0)
        self.assertEqual(unavailable("FAKE_secret"),{"status":"unavailable","phase":"authorization"})
    def test_dependency_failure_before_prompt_and_refuses_no_token(self):
        import builtins
        orig=builtins.__import__
        def blocked_import(name,*args,**kwargs):
            if name=="pyicloud_ipd.base":raise ImportError("FAKE_private_detail")
            return orig(name,*args,**kwargs)
        seen=[]
        with patch("metadata_login_child.LIVE_METADATA_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch("metadata_login_child.local_secret") as secret,patch("builtins.__import__",side_effect=blocked_import):
            with self.assertRaises(ImportError):metadata_login_child.owner_count_only(seen.append)
            secret.assert_not_called()
        self.assertEqual(seen,["disabled","child_token","dependency_import"])
        with patch("metadata_login_child.LIVE_METADATA_ENABLED",True),patch("inert_container_child.token_is_container",return_value=False),patch("metadata_login_child.local_secret") as secret:
            with self.assertRaises(Refused):metadata_login_child.owner_count_only()
            secret.assert_not_called()
if __name__=="__main__":main()
