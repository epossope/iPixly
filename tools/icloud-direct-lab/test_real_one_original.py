"""Full disabled real owner action, actual pinned SRP/2FA, all HTTP mocked."""
import io,base64,json,unittest
from urllib.parse import urlsplit,parse_qs
from unittest.mock import patch
from test_prepared_actual import Session,Response,CaseInsensitiveDict,baseline,denied
from one_original_entry import owner_one_original
from test_one_original import fixture,REF,DATA,URL
from offline_lab import Refused

def answer(req,status,data,extra=None,media=False):
    b=data if media else json.dumps(data).encode("utf8")
    r=Response();r.status_code=status;r.url=req.url;r.request=req
    r.headers=CaseInsensitiveDict({"Content-Type":"image/heic" if media else "application/json","Content-Length":str(len(b)),**(extra or {})})
    r.raw=io.BytesIO(b);return r

class Tests(unittest.TestCase):
    def perform(self,*,mismatch=False,redirect=False,wrong_bytes=False,observe=None,cdn_url=URL,full_range=False,runner=None,auth_inputs=None,session_observations=None,count_failure=False,count_value=42,auto_data=None):
        calls=[];phases=[];setup_count=0;meta_count=0;stage_calls=[]
        def fake_secret(prompt,limit,report=lambda _:None):
            if auth_inputs is not None:auth_inputs.append(limit)
            return {254:"synthetic@example.invalid",256:"synthetic-only",6:"123456"}[limit]
        def fake_stage(output,reference,data,*,_parent_held=False):
            self.assertEqual(reference,REF);self.assertEqual(data,DATA);self.assertTrue(_parent_held)
            stage_calls.append(True)
            return {"status":"ok","verified_original_bytes":REF.size,"sha256_match":True}
        def send(session,req,**kw):
            nonlocal setup_count,meta_count
            p=urlsplit(req.url);path=p.path;calls.append((req.method,p.hostname,path))
            if session_observations is not None:session_observations.append((req.method,path,session))
            self.assertTrue(kw["verify"]);self.assertFalse(kw["allow_redirects"]);self.assertEqual(kw["proxies"],{})
            if path.endswith("/signin/init"):
                return answer(req,200,{"salt":base64.b64encode(b"fake-salt").decode(),"b":base64.b64encode((2).to_bytes(256,"big")).decode(),"c":"fixture","iteration":10,"protocol":"s2k"})
            if path.endswith("/signin/complete"):
                return answer(req,409,{},{"X-Apple-Session-Token":"synthetic-only","X-Apple-ID-Account-Country":"US"})
            if path.endswith("/accountLogin"):
                setup_count+=1;after=setup_count==2
                return answer(req,200,{"dsInfo":{"dsid":"123456789","hsaVersion":2,"hasICloudQualifyingDevice":True},
                    "hsaChallengeRequired":not after,"hsaTrustedBrowser":after,
                    "webservices":{"ckdatabasews":{"url":"https://p123-ckdatabasews.icloud.com"}}})
            if path.endswith("/verify/trusteddevice/securitycode") or path.endswith("/2sv/trust"):
                return answer(req,200,{})
            if path.endswith("/internal/records/query/batch"):
                self.assertEqual(parse_qs(p.query)["dsid"],["123456789"])
                self.assertEqual(json.loads(req.body)["batch"][0]["query"]["recordType"],"HyperionIndexCountLookup")
                if count_failure:return answer(req,503,{})
                return answer(req,200,{"batch":[{"records":[{"fields":{"itemCount":{"value":count_value}}}]}]})
            if path.endswith("/records/query"):
                meta_count+=1;self.assertEqual(parse_qs(p.query)["dsid"],["123456789"])
                body=json.loads(req.body)
                if meta_count==1:
                    self.assertEqual(body["query"]["recordType"],"CheckIndexingState")
                    return answer(req,200,{"records":[{"fields":{"state":{"value":"FINISHED"}}}]})
                self.assertEqual(body["resultsLimit"],2)
                obj=fixture()
                # Historical pinned visible-list response omitted inactive deletion flags.
                del obj["records"][0]["fields"]["isDeleted"]
                del obj["records"][0]["fields"]["isExpunged"]
                obj["records"][0]["fields"]["isHidden"]["type"]="INT64"
                obj["records"][1]["fields"]["resOriginalRes"]["value"]["downloadURL"]=cdn_url
                if auto_data is not None:obj["records"][1]["fields"]["resOriginalRes"]["value"]["size"]=len(auto_data)
                if mismatch:obj["records"][1]["fields"]["filenameEnc"]["value"]="IMG_9999.HEIC"
                return answer(req,200,obj)
            if p.hostname==urlsplit(cdn_url).hostname:
                self.assertEqual(req.url,cdn_url);self.assertEqual(set(k.lower() for k in req.headers),{"range","accept-encoding"})
                self.assertFalse(session.cookies);self.assertFalse(session.trust_env)
                body=DATA if auto_data is None else auto_data
                return answer(req,302 if redirect else 200,b"x"*len(body) if wrong_bytes else body,extra={"Content-Range":f"bytes 0-{len(body)-1}/{len(body)}"} if full_range else None,media=True)
            self.fail("unexpected request route")
        with patch("one_original.ONE_ORIGINAL_ENABLED",True),patch("metadata_login_child.LIVE_METADATA_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch("metadata_login_child.local_secret",side_effect=fake_secret),patch("one_original.stage_verified_bytes",side_effect=fake_stage),patch.object(Session,"send",autospec=True,side_effect=send):
            try:result=(runner or owner_one_original)(REF,None,phases.append,observe)
            except Refused:result=None
        return result,calls,phases,stage_calls
    def test_actual_mocked_owner_one_original(self):
        out,calls,phases,stage=self.perform()
        self.assertEqual(out,{"status":"ok","verified_original_bytes":REF.size,"sha256_match":True})
        self.assertEqual(len(calls),11)
        self.assertEqual(calls[-1],("GET","cvws.icloud-content.com","/B/synthetic"))
        self.assertEqual(phases[-1],"child_cleanup");self.assertEqual(stage,[True])
    def test_actual_mocked_one_original_new_cdn(self):
        url="https://p123-content.icloud-content.com/D/synthetic-capability?o=opaque%2Ftoken&v=1"
        out,calls,phases,stage=self.perform(cdn_url=url)
        self.assertEqual(out,{"status":"ok","verified_original_bytes":REF.size,"sha256_match":True})
        self.assertEqual(len(calls),11)
        self.assertEqual(calls[-1],("GET","p123-content.icloud-content.com","/D/synthetic-capability"))
        self.assertEqual(stage,[True])
    def test_actual_mocked_http_200_with_full_content_range(self):
        out,calls,phases,stage=self.perform(full_range=True)
        self.assertEqual(out,{"status":"ok","verified_original_bytes":REF.size,"sha256_match":True})
        self.assertEqual(len(calls),11);self.assertEqual(stage,[True])
        self.assertIn("media_range_end",phases)
    def test_mismatch_no_cdn(self):
        out,calls,phases,stage=self.perform(mismatch=True)
        self.assertIsNone(out);self.assertEqual(len(calls),10);self.assertEqual(stage,[])
        self.assertEqual(phases[-1],"rank0_name")
    def test_redirect_or_wrong_hash_no_stage(self):
        for kwargs in ({"redirect":True},{"wrong_bytes":True}):
            out,calls,phases,stage=self.perform(**kwargs)
            self.assertIsNone(out);self.assertEqual(len(calls),11);self.assertEqual(stage,[])
            self.assertEqual(phases[-1],"media_status" if kwargs.get("redirect") else "media_sha")
    def test_optional_schema_same_auth_no_new_requests(self):
        observed=[]
        out,calls,phases,stage=self.perform(mismatch=True,observe=observed.append)
        self.assertIsNone(out);self.assertEqual(len(calls),10)
        self.assertEqual(len(observed),1)
        self.assertEqual(observed[0]["status"],"observed")
        self.assertNotIn("synthetic-only",json.dumps(observed))
        self.assertNotIn("123456789",json.dumps(observed))
    def test_default_refused_no_auth(self):
        with patch("metadata_login_child.owner_authenticated") as auth:
            with self.assertRaises(Refused):owner_one_original(REF,None,lambda _:None)
            auth.assert_not_called()
    def test_no_new_external_host_actions(self):
        self.assertEqual(tuple(denied),baseline)
if __name__=="__main__":unittest.main()
