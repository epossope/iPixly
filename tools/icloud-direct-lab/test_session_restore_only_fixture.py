import unittest
from dataclasses import replace
from types import SimpleNamespace
from offline_lab import Refused
from session_restore_only_fixture import *


class Tests(unittest.TestCase):
    def test_exact_validate_only_and_tls(self):
        gate=ValidateOnlyFixture(clock=lambda:0)
        req=fixture_request()
        result=gate.authorize_prepared(req,{"verify":True,"allow_redirects":True})
        self.assertTrue(result["verify"]);self.assertFalse(result["allow_redirects"])
        self.assertEqual(result["timeout"],10);self.assertEqual(result["proxies"],{})
        with self.assertRaises(Refused):gate.authorize_prepared(fixture_request(),{})

    def test_wrong_path_method_body_origin_tls_consumes_attempt(self):
        edits=[
            {"url":"https://setup.icloud.com/setup/ws/1/accountLogin"},
            {"url":"https://idmsa.apple.com/appleauth/auth/signin/init"},
            {"url":"https://setup.icloud.com.evil.invalid/setup/ws/1/validate"},
            {"url":"https://setup.icloud.com/setup/ws/1/validate?clientId=fixture"},
            {"url":"https://setup.icloud.com/setup/ws/1/%76alidate"},
            {"method":"GET"},{"body":"{}"},{"headers":{"Origin":"https://elsewhere.invalid"}}
        ]
        for edit in edits:
            gate=ValidateOnlyFixture(clock=lambda:0);r=fixture_request()
            for name,value in edit.items():setattr(r,name,value)
            with self.assertRaises(Refused):gate.authorize_prepared(r,{})
            with self.assertRaises(Refused):gate.authorize_prepared(fixture_request(),{})
        for kw in ({"verify":False},{"proxies":{"https":"fixture"}},{"cert":"fixture"}):
            with self.assertRaises(Refused):ValidateOnlyFixture(clock=lambda:0).authorize_prepared(fixture_request(),kw)

    def test_response_is_one_shot_and_redirect_refused(self):
        class FakeResponse:
            def __init__(self,code):
                self.status_code=code;self.headers={"Content-Length":"2"};self.closed=False
            def iter_content(self,chunk_size):yield b"{}"
            def close(self):self.closed=True
        gate=ValidateOnlyFixture(clock=lambda:0)
        with self.assertRaises(Refused):gate.bound(FakeResponse(200))
        gate.authorize_prepared(fixture_request(),{})
        r=FakeResponse(302)
        with self.assertRaises(Refused):gate.bound(r)
        self.assertTrue(r.closed)
        with self.assertRaises(Refused):gate.bound(FakeResponse(200))
        gate=ValidateOnlyFixture(clock=lambda:0)
        gate.authorize_prepared(fixture_request(),{})
        ok=gate.bound(FakeResponse(200))
        self.assertEqual(ok._content,b"{}")
        with self.assertRaises(Refused):gate.bound(FakeResponse(200))

    def test_scope_revoke_expiry_trust_exact_account(self):
        key=b"k"*32
        s=FixtureScope(synthetic_account_fingerprint(key,"10001"),b"d"*32,b"a"*32,b"l"*32,b"z"*32,1)
        response={"dsInfo":{"dsid":"10001","hsaVersion":2},"hsaTrustedBrowser":True,"hsaChallengeRequired":False}
        args=dict(enrollment_key=key,now=100,issued=90,expires=200,active=True)
        self.assertTrue(verify_fixture_restore(s,s,response,**args))
        for attr in ("device","archive","library","zone","account"):
            with self.assertRaises(Refused):verify_fixture_restore(s,replace(s,**{attr:b"q"*32}),response,**args)
        with self.assertRaises(Refused):verify_fixture_restore(s,replace(s,epoch=2),response,**args)
        for bad in (dict(active=False),dict(now=200),dict(now=89)):
            with self.assertRaises(Refused):verify_fixture_restore(s,s,response,**{**args,**bad})
        for bad in (dict(hsaTrustedBrowser=False),dict(hsaTrustedBrowser=1),dict(hsaChallengeRequired=True),dict(hsaChallengeRequired=None),dict(dsInfo={"dsid":"10002","hsaVersion":2})):
            with self.assertRaises(Refused):verify_fixture_restore(s,s,{**response,**bad},**args)

if __name__=="__main__":unittest.main(verbosity=2)
