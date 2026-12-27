"""Actual prepared-send path, synthetic only; no auth protocol executed."""
import sys,pathlib,os,logging,unittest,io,hashlib
from unittest.mock import patch
ROOT=pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/"target/wheel-audit/prepared-test-import"))
denied=[]
def audit(event,args):
    if event in {"socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system","os.mkdir","os.remove","os.rename","os.rmdir"}:
        denied.append(event);raise PermissionError("synthetic guard")
    if event=="open":
        name,mode,flags=args
        if isinstance(name,(str,bytes,os.PathLike)) and os.fsdecode(name).lower()==os.devnull.lower():return
        if flags & (os.O_WRONLY|os.O_RDWR|os.O_CREAT|os.O_TRUNC|os.O_APPEND):
            denied.append("write");raise PermissionError("synthetic guard")
        if isinstance(name,(str,bytes,os.PathLike)):
            p=pathlib.Path(os.fsdecode(name)).resolve()
            if not p.is_relative_to(ROOT) and not p.is_relative_to(pathlib.Path(os.environ["WINDIR"]).resolve()):
                denied.append("ambient read");raise PermissionError("synthetic guard")
sys.addaudithook(audit);logging.disable(100)
from pyicloud_ipd.base import PyiCloudService
from requests import Session,Request,Response
from requests.structures import CaseInsensitiveDict
from prepared_gate import PreparedGate,MetadataGrant,A,AUTH
from offline_lab import Refused
baseline=tuple(denied)

class PreparedActualTests(unittest.TestCase):
    def service(self):
        gate=PreparedGate()
        with patch.object(PyiCloudService,"authenticate",autospec=True):
            svc=PyiCloudService("com","fake@example.invalid",lambda:"fake-only",
                                memory_only=True,prepared_gate=gate)
        self.addCleanup(svc.session.close)
        return svc,gate
    def fake_send(self,session,request,**kwargs):
        self.assertFalse(kwargs["allow_redirects"]);self.assertTrue(kwargs["stream"])
        self.assertTrue(kwargs["verify"]);self.assertEqual(kwargs["proxies"],{})
        self.assertEqual(request.headers["Accept-Encoding"],"identity")
        r=Response();r.status_code=200;r.url=request.url;r.request=request
        r.headers=CaseInsensitiveDict({"Content-Type":"application/json","Content-Length":"16"})
        r.raw=io.BytesIO(b'{"success":true}')
        return r
    def test_actual_direct_prepared_bypass_closed(self):
        svc,gate=self.service()
        with patch.object(Session,"send",autospec=True,side_effect=self.fake_send) as send:
            # upstream send_request is used by normal SMS 2FA, not only request().
            good=Request("GET",f"https://{AUTH}{A}").prepare()
            self.assertTrue(svc.send_request(good).json()["success"])
            for bad in (Request("GET","https://outside.invalid").prepare(),
                        Request("POST",f"https://{AUTH}{A}/signin").prepare()):
                with self.assertRaises(Refused):svc.send_request(bad)
            self.assertEqual(send.call_count,1)
            self.assertTrue(svc.session.post(f"https://{AUTH}{A}/signin/init",data=b"{}").json()["success"])
            self.assertEqual(send.call_count,2)
        self.assertEqual(tuple(denied),baseline)
    def test_actual_prepared_exact_metadata_only(self):
        svc,gate=self.service()
        u="https://fixture.invalid/scope/records/query"
        grant=MetadataGrant(u,hashlib.sha256(b"{}").hexdigest())
        gate.metadata_only([grant],trusted_host="fixture.invalid")
        with patch.object(Session,"send",autospec=True,side_effect=self.fake_send) as send:
            for bad in (Request("POST",u,data=b"different").prepare(),Request("GET",u).prepare(),
                        Request("POST",f"https://{AUTH}{A}/signin/init").prepare()):
                with self.assertRaises(Refused):svc.send_request(bad)
            self.assertEqual(send.call_count,0)
            good=Request("POST",u,data=b"{}").prepare()
            self.assertTrue(svc.send_request(good).json()["success"])
            with self.assertRaises(Refused):svc.send_request(good)
            self.assertEqual(send.call_count,1)
        self.assertEqual(tuple(denied),baseline)
    def test_missing_gate_rejected_before_auth(self):
        with patch.object(PyiCloudService,"authenticate") as auth:
            with self.assertRaises(ValueError):
                PyiCloudService("com","fake@example.invalid",lambda:"fake-only",memory_only=True)
            auth.assert_not_called()

if __name__=="__main__":unittest.main()
