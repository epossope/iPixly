"""Exact owner child through actual pinned SRP/2FA/count, all sends mocked."""
import io,base64,json,unittest
from urllib.parse import urlsplit,parse_qs
from unittest.mock import patch
from test_prepared_actual import Session,Response,CaseInsensitiveDict,baseline,denied
from metadata_login_child import owner_count_only
from metadata_probe import primary_count_plan
from offline_lab import Refused

def answer(req,status,data,extra=None):
    b=json.dumps(data).encode("utf8")
    r=Response();r.status_code=status;r.url=req.url;r.request=req
    r.headers=CaseInsensitiveDict({"Content-Type":"application/json","Content-Length":str(len(b)),**(extra or {})})
    r.raw=io.BytesIO(b)
    return r

class Tests(unittest.TestCase):
    def run_fixture(self,*,mismatch=False,repair=False):
        calls=[];phases=[];setup_count=0;local_prompts=[]
        def fake_secret(prompt,limit,report=lambda _:None):
            # Synthetic only. No console, real account, token or device.
            local_prompts.append(limit)
            return {254:"synthetic@example.invalid",256:"synthetic-only",6:"123456"}[limit]
        def fake_send(session,req,**kw):
            nonlocal setup_count
            p=urlsplit(req.url);path=p.path;calls.append((req.method,path))
            self.assertTrue(kw["verify"]);self.assertFalse(kw["allow_redirects"])
            self.assertTrue(kw["stream"]);self.assertEqual(kw["proxies"],{})
            if path.endswith("/signin/init"):
                return answer(req,200,{"salt":base64.b64encode(b"fake-salt").decode(),
                    "b":base64.b64encode((2).to_bytes(256,"big")).decode(),
                    "c":"fixture","iteration":10,"protocol":"s2k"})
            if path.endswith("/signin/complete"):
                return answer(req,412 if repair else 409,{},{"X-Apple-Session-Token":"synthetic-only","X-Apple-ID-Account-Country":"US"})
            if path.endswith("/accountLogin"):
                setup_count+=1
                after=setup_count==2
                return answer(req,200,{"dsInfo":{"dsid":"123456789" if not(after and mismatch) else "987654321",
                    "hsaVersion":2,"hasICloudQualifyingDevice":True},"hsaChallengeRequired":not after,
                    "hsaTrustedBrowser":after,"webservices":{"ckdatabasews":{"url":"https://p123-ckdatabasews.icloud.com"}}})
            if path.endswith("/verify/trusteddevice/securitycode") or path.endswith("/2sv/trust"):
                return answer(req,200,{})
            if path.endswith("/records/query"):
                self.assertEqual(parse_qs(p.query)["dsid"],["123456789"])
                return answer(req,200,{"records":[{"fields":{"state":{"value":"FINISHED"}}}]})
            if path.endswith("/internal/records/query/batch"):
                self.assertEqual(parse_qs(p.query)["dsid"],["123456789"])
                return answer(req,200,{"batch":[{"records":[{"fields":{"itemCount":{"value":654}}}]}]})
            self.fail("unexpected request route")
        with patch("metadata_login_child.LIVE_METADATA_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch("metadata_login_child.local_secret",side_effect=fake_secret),patch.object(Session,"send",autospec=True,side_effect=fake_send):
            try:out=owner_count_only(phases.append)
            except Refused:out=None
        return out,calls,phases,local_prompts
    def test_full_actual_owner_path_approved_scope(self):
        out,calls,phases,prompts=self.run_fixture()
        self.assertEqual(out,654)
        self.assertEqual(prompts,[254,256,6])
        self.assertEqual(calls,[
            ("POST","/appleauth/auth/signin/init"),("POST","/appleauth/auth/signin/complete"),
            ("POST","/setup/ws/1/accountLogin"),("PUT","/appleauth/auth/verify/trusteddevice/securitycode"),
            ("POST","/appleauth/auth/verify/trusteddevice/securitycode"),("GET","/appleauth/auth/2sv/trust"),
            ("POST","/setup/ws/1/accountLogin"),
            ("POST","/database/1/com.apple.photos.cloud/production/private/records/query"),
            ("POST","/database/1/com.apple.photos.cloud/production/private/internal/records/query/batch")])
        self.assertEqual(phases[-1],"child_cleanup")
    def test_account_scope_change_stop_before_count(self):
        out,calls,phases,prompts=self.run_fixture(mismatch=True)
        self.assertIsNone(out);self.assertEqual(phases[-1],"count_plan")
        self.assertEqual(len(calls),7)
    def test_repair_still_refused(self):
        out,calls,phases,prompts=self.run_fixture(repair=True)
        self.assertIsNone(out);self.assertEqual(phases[-1],"authentication")
        self.assertEqual(len(calls),2)
    def test_dsid_injection_or_mismatch_refused(self):
        root="https://p123-ckdatabasews.icloud.com"
        params={"clientId":"synthetic","dsid":"123"}
        for actual in (None,"124","123&x=bad",True,0,"","x"*33):
            with self.assertRaises(Refused):primary_count_plan(root,params,authenticated_dsid=actual)
        for bad in (dict(params,dsid="123&other=true"),dict(params,other="x"),dict(params,dsid=True)):
            with self.assertRaises(Refused):primary_count_plan(root,bad,authenticated_dsid="123")
        with self.assertRaises(Refused):primary_count_plan("https://invalid.example",params,authenticated_dsid="123")
    def test_no_unapproved_host_actions(self):
        self.assertEqual(tuple(denied),baseline)

if __name__=="__main__":unittest.main()
