"""Exact local package mock provider test. No actual credentials/network."""
import pathlib,sys,unittest
from contextlib import ExitStack
from unittest.mock import patch
from test_native_provider_bridge import BridgeTests
from test_prepared_actual import denied,baseline
class Tests(unittest.TestCase):
    def test_activated_runtime_no_keyring_or_console(self):
        import provider_ipc_child,provider_worker,worker_native_input,metadata_probe,one_original
        from pyicloud_ipd import base,session,utils
        import keyring
        root=pathlib.Path(sys.executable).resolve().parent
        for m in (provider_ipc_child,provider_worker,worker_native_input,metadata_probe,one_original,base,session,utils,keyring):
            self.assertTrue(pathlib.Path(m.__file__).resolve().is_relative_to(root))
        self.assertTrue(all((provider_ipc_child.LIVE_NATIVE_PROVIDER_IPC_ENABLED,
            provider_worker.LIVE_PROVIDER_WORKER_ENABLED,worker_native_input.LIVE_NATIVE_INPUT_ENABLED,
            metadata_probe.LIVE_METADATA_ENABLED,one_original.ONE_ORIGINAL_ENABLED)))
        with ExitStack() as stack:
            mocks=[stack.enter_context(patch("keyring."+name,side_effect=AssertionError("credential service forbidden")))
                for name in ("get_password","set_password","delete_password","get_credential","get_keyring")]
            mocks.extend(stack.enter_context(patch("pyicloud_ipd.utils."+name,side_effect=AssertionError("credential service forbidden")))
                for name in ("get_password_from_keyring","store_password_in_keyring","delete_password_in_keyring","password_exists_in_keyring"))
            BridgeTests().test_actual_provider_private_native_prompts_and_one_original()
            for m in mocks:m.assert_not_called()
        self.assertEqual(tuple(denied),baseline)
if __name__=="__main__":unittest.main()