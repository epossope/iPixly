from unittest import TestCase,main
from types import SimpleNamespace
from prepared_gate import PreparedGate,MetadataGrant,AUTH,A,SETUP,S
from offline_lab import Refused
import hashlib

def req(method,url,body=None):return SimpleNamespace(method=method,url=url,body=body,headers={})
class FakeResponse:
    def __init__(self,body,status=200,**headers):
        self.body=body;self.status_code=status;self.headers=headers;self.closed=False
    def iter_content(self,chunk_size):yield self.body
    def close(self):self.closed=True
class GateTests(TestCase):
    def test_normal_auth_and_direct_sms_allowlist(self):
        g=PreparedGate()
        for method,host,path in (("POST",AUTH,A+"/signin/init"),
                                 ("POST",AUTH,A+"/signin/complete?isRememberMeEnabled=true"),
                                 ("PUT",AUTH,A+"/verify/phone"),
                                 ("POST",AUTH,A+"/verify/phone/securitycode"),
                                 ("POST",SETUP,S+"/accountLogin")):
            r=req(method,f"https://{host}{path}",b"{}")
            self.assertFalse(g.authorize_prepared(r,{})["allow_redirects"])
    def test_auth_fail_closed(self):
        g=PreparedGate()
        for u in (f"https://{AUTH}/appleauth/auth/signin",
                  f"https://{AUTH}/appleauth/auth/repair/complete",
                  f"https://{AUTH}.evil.invalid{A}/signin/init",
                  f"https://{AUTH}{A}/signin/init?unexpected=x",
                  f"https://{AUTH}{A}/%2e%2e/signin/init",
                  f"https://{SETUP}{S}/requestPCS"):
            with self.assertRaises(Refused):g.authorize_prepared(req("POST",u),{})
        with self.assertRaises(Refused):g.authorize_prepared(req("POST",f"https://{AUTH}{A}/signin/init"),{"verify":False})
        with self.assertRaises(Refused):g.authorize_prepared(req("POST",f"https://{AUTH}{A}/signin/init"),{"proxies":{"https":"other"}})
    def test_adp_explicit_and_metadata_irreversible(self):
        g=PreparedGate(adp=True)
        g.authorize_prepared(req("POST",f"https://{SETUP}{S}/requestPCS",b"{}"),{})
        url="https://cloud.fixture.invalid/scope/records/query";data=b"{}"
        grant=MetadataGrant(url,hashlib.sha256(data).hexdigest())
        g.metadata_only([grant],trusted_host="cloud.fixture.invalid")
        for r in (req("POST",f"https://{AUTH}{A}/signin/init"),req("GET",url),req("POST",url,b"wrong")):
            with self.assertRaises(Refused):g.authorize_prepared(r,{})
        g.authorize_prepared(req("POST",url,data),{})
        with self.assertRaises(Refused):g.authorize_prepared(req("POST",url,data),{})
        with self.assertRaises(Refused):g.metadata_only([grant],trusted_host="cloud.fixture.invalid")
    def test_bounds_no_redirect(self):
        g=PreparedGate()
        for response in (FakeResponse(b"x",302),FakeResponse(b"x",**{"Content-Length":"2"}),
                         FakeResponse(b"x"*4097),FakeResponse(b"x",**{"Content-Encoding":"gzip"})):
            with self.assertRaises(Refused):g.bound(response)
            self.assertTrue(response.closed)
        r=FakeResponse(b"{}",**{"Content-Length":"2"})
        self.assertEqual(g.bound(r)._content,b"{}")
    def test_deadline(self):
        times=iter([0,301])
        g=PreparedGate(clock=lambda:next(times))
        with self.assertRaises(Refused):g.authorize_prepared(req("POST",f"https://{AUTH}{A}/signin/init"),{})
if __name__=="__main__":main()
