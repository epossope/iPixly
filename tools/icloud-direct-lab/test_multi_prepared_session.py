"""Actual pinned provider Session prepared gate with offline synthetic paging."""
import sys,pathlib,os,logging,unittest,io,json
from unittest.mock import patch
ROOT=pathlib.Path(__file__).resolve().parents[2]
RUNTIME=pathlib.Path(sys.executable).resolve().parent
denied=[]
def audit(event,args):
    if event in {"socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system","os.mkdir","os.remove","os.rename","os.rmdir"}:
        denied.append(event);raise PermissionError("offline paging guard")
    if event=="open":
        name,mode,flags=args
        if isinstance(name,(str,bytes,os.PathLike)) and os.fsdecode(name).lower()==os.devnull.lower():return
        if flags&(os.O_WRONLY|os.O_RDWR|os.O_CREAT|os.O_TRUNC|os.O_APPEND):
            denied.append("write");raise PermissionError("offline paging guard")
        if isinstance(name,(str,bytes,os.PathLike)):
            p=pathlib.Path(os.fsdecode(name)).resolve()
            if not any(p.is_relative_to(x) for x in (ROOT,RUNTIME,pathlib.Path(os.environ["WINDIR"]).resolve())):
                denied.append("ambient read");raise PermissionError("offline paging guard")
sys.addaudithook(audit);logging.disable(100)
from pyicloud_ipd.base import PyiCloudService
from requests import Session,Response,Request
from requests.structures import CaseInsensitiveDict
from prepared_gate import PreparedGate
from metadata_probe import primary_count_plan,fetch_count
from multi_original_iteration import FixturePageGate,State
from test_multi_original_iteration import make,pair,page
from offline_lab import Refused

class Tests(unittest.TestCase):
    def test_actual_prepared_page_transport(self):
        gate=PreparedGate()
        with patch.object(PyiCloudService,"authenticate",autospec=True):
            svc=PyiCloudService("com","fixture@example.invalid",lambda:"fixture-only",memory_only=True,prepared_gate=gate)
        self.addCleanup(svc.session.close)
        plan=primary_count_plan("https://p123-ckdatabasews.icloud.com",{"dsid":"123456789"},authenticated_dsid="123456789")
        it=make(2);calls=[]
        def fake_send(session,request,**kwargs):
            self.assertIs(session,svc.session);self.assertTrue(kwargs["verify"]);self.assertFalse(kwargs["allow_redirects"]);self.assertEqual(kwargs["proxies"],{})
            body=json.loads(request.body);calls.append(body)
            if request.url==plan.count_url:obj={"batch":[{"records":[{"fields":{"itemCount":{"value":2}}}]}]}
            elif body["query"]["recordType"]=="CheckIndexingState":obj={"records":[{"fields":{"state":{"value":"FINISHED"}}}]}
            else:
                rank=body["query"]["filterBy"][0]["fieldValue"]["value"]
                obj=page(*pair(str(rank)))
            raw=json.dumps(obj).encode()
            r=Response();r.status_code=200;r.url=request.url;r.request=request;r.headers=CaseInsensitiveDict({"Content-Length":str(len(raw)),"Content-Type":"application/json"});r.raw=io.BytesIO(raw);return r
        with patch.object(Session,"send",autospec=True,side_effect=fake_send) as send:
            self.assertEqual(fetch_count(svc.session,gate,plan),2)
            transport=FixturePageGate(gate,it)
            req=it.next_request()
            with self.assertRaises(Refused):svc.session.post(req.url,data=req.body)
            t=transport.fetch(svc.session,req)[0]
            with self.assertRaises(Refused):transport.fetch(svc.session,req)
            req=it.next_request();self.assertEqual(req.rank,1);transport.fetch(svc.session,req)
            self.assertEqual(it.status,State.SCANNED)
            req=it.refresh_request(t);self.assertEqual(transport.fetch(svc.session,req),(t,))
            with self.assertRaises(Refused):transport.fetch(svc.session,req)
            self.assertEqual(send.call_count,5);self.assertEqual(gate._count,5);self.assertFalse(gate._grants)
        self.assertEqual(denied,[])
if __name__=="__main__":unittest.main()
