import ast
import os
from pathlib import Path
from types import SimpleNamespace
from unittest import TestCase, main
from memory_patch import patched_sources

ROOT = Path(__file__).resolve().parents[2]
WHEEL = ROOT / "target" / "wheel-audit" / "icloudpd-1.36.2-py3-none-any.whl"


def allifs(tree):
    return [n for n in ast.walk(tree) if isinstance(n, ast.If)]


def source_if(tree, condition):
    hits = [n for n in allifs(tree) if ast.unparse(n.test) == condition]
    assert len(hits) == 1, condition
    return hits[0]


def run_node(node, environment):
    # Only exact selected storage branches. No import/instantiation of upstream,
    # no authentication functions, no network. Unknown path operations raise.
    exec(compile(ast.fix_missing_locations(ast.Module(body=[node], type_ignores=[])),
                 "<synthetic storage branch>", "exec"), environment)


class MemoryPatchTests(TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw, cls.patched = patched_sources(WHEEL)
        cls.base = ast.parse(cls.patched["pyicloud_ipd/base.py"])
        cls.session = ast.parse(cls.patched["pyicloud_ipd/session.py"])
        cls.auth = ast.parse(cls.patched["icloudpd/authentication.py"])

    def test_constructor_no_disk_and_empty_memory_session(self):
        matches = [n for n in allifs(self.base)
                   if ast.unparse(n.test) == "not self.memory_only"]
        self.assertEqual(len(matches), 2)
        state = SimpleNamespace(memory_only=True)
        env = {"self":state,"__builtins__":{}}
        for n in matches:
            run_node(n, env)
        self.assertEqual(state.session_data,{})
        self.assertFalse(hasattr(state,"_cookie_directory"))
        self.assertFalse(hasattr(state,"session"))

    def test_request_skips_all_persistence(self):
        node = source_if(self.session,"not self.service.memory_only")
        service = SimpleNamespace(memory_only=True)
        run_node(node,{"self":SimpleNamespace(service=service),"__builtins__":{}})
        self.assertEqual(vars(service),{"memory_only":True})

    def test_path_properties_fail_closed(self):
        for name in ("cookiejar_path","session_path"):
            func = next(n for n in ast.walk(self.base)
                        if isinstance(n,ast.FunctionDef) and n.name==name)
            gate = next(n for n in func.body if isinstance(n,ast.If))
            with self.assertRaises(RuntimeError):
                run_node(gate,{"self":SimpleNamespace(memory_only=True),
                               "__builtins__":{"RuntimeError":RuntimeError}})

    def test_no_password_provider_write(self):
        node = source_if(self.auth,"valid_password and (not memory_only)")
        run_node(node,{"valid_password":["fake-test"],"memory_only":True,"__builtins__":{}})

    def test_original_auth_calls_unchanged(self):
        for filename in ("pyicloud_ipd/base.py","pyicloud_ipd/session.py"):
            old=ast.parse(self.raw[filename]); new=ast.parse(self.patched[filename])
            targets={"authenticate","request_pcs_consent","validate_2fa_code","confirm_security_key"}
            before={n.name:ast.dump(n) for n in ast.walk(old) if isinstance(n,ast.FunctionDef) and n.name in targets}
            after={n.name:ast.dump(n) for n in ast.walk(new) if isinstance(n,ast.FunctionDef) and n.name in targets}
            self.assertEqual(before,after)
        self.assertIn("self.session.verify = verify",self.patched["pyicloud_ipd/base.py"])
        self.assertIn("icloud.request_pcs_consent",self.patched["icloudpd/authentication.py"])

    def test_tls_policy_rejects_false_and_ambient_env(self):
        import logging
        logging.disable(100)
        try:
            gate = next(n for n in allifs(self.session)
                        if ast.unparse(n.test).startswith("self.service.memory_only and"))
            obj = SimpleNamespace(service=SimpleNamespace(memory_only=True), verify=True,
                                  trust_env=False, response_observer=None)
            env = {"self":obj, "kwargs":{"verify":True}, "logging":logging,
                   "__builtins__":{"RuntimeError":RuntimeError}}
            run_node(gate, env)
            for override in (False, "external-ca"):
                env["kwargs"]={"verify":override}
                with self.assertRaises(RuntimeError):
                    run_node(gate,env)
            env["kwargs"]={}
            obj.trust_env=True
            with self.assertRaises(RuntimeError):
                run_node(gate,env)
        finally:
            logging.disable(0)

    def test_wrong_wheel_refused(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            path=Path(tmp)/"wrong.whl"; path.write_bytes(b"synthetic wrong")
            with self.assertRaises(ValueError): patched_sources(path)


if __name__=="__main__":
    main()
