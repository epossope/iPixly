"""Pure/synthetic one-original boundary tests. No network or account."""
import copy,hashlib,io,tempfile,unittest
from pathlib import Path
from unittest.mock import patch
from one_original import (OwnerReference,Original,ONE_ORIGINAL_ENABLED,select_original,exact_cdn,
    build_list_plan,fetch_one_record,verified_bytes,download_exact,stage_verified_bytes,MAX_BYTES,OneShotOriginalGrant)
from offline_lab import Refused

DATA=b"synthetic-neutral-fixture-only"
URL="https://cvws.icloud-content.com/B/synthetic?ckc=com.apple.photos.cloud&ckz=PrimarySync"
REF=OwnerReference("IMG_0001.HEIC",len(DATA),hashlib.sha256(DATA).hexdigest(),1798329600000)
def f(v):return {"value":v}
def fixture():
    return {"records":[
        {"recordType":"CPLAsset","recordName":"synthetic-asset",
          "fields":{"masterRef":f({"recordName":"synthetic-master"}),"isHidden":f(0),
                    "isDeleted":f(0),"isExpunged":f(0),"assetDate":f(REF.capture_utc_minute_ms)}},
        {"recordType":"CPLMaster","recordName":"synthetic-master",
          "fields":{"filenameEnc":{"type":"STRING","value":REF.filename},"itemType":f("public.heic"),
                    "resOriginalFileType":f("public.heic"),
                    "resOriginalRes":f({"size":REF.size,"downloadURL":URL,"fileChecksum":"opaque-not-sha"})}}]}
class Response:
    def __init__(self,body=DATA,status=200,headers=None,chunks=None,redirect=False):
        self.status_code=status;self.is_redirect=redirect;self.closed=False
        self.headers={"Content-Length":str(len(body)),"Content-Type":"image/heic"} if headers is None else headers
        self.chunks=[body] if chunks is None else chunks
    def iter_content(self,chunk_size):return iter(self.chunks)
    def close(self):self.closed=True

class Tests(unittest.TestCase):
    def test_exact_identity_and_hash(self):
        original=select_original(fixture(),REF)
        self.assertEqual(original.asset_id,"synthetic-asset")
        self.assertEqual(original.master_id,"synthetic-master")
        self.assertNotEqual(original.asset_id,original.master_id)
        r=Response();self.assertEqual(verified_bytes(r,original,REF),DATA);self.assertTrue(r.closed)
    def test_finite_selection_phases(self):
        for phase,mutate in (
            ("rank0_shape",lambda x:x["records"].pop()),
            ("rank0_identity",lambda x:x["records"][0]["fields"].pop("masterRef")),
            ("rank0_asset_isHidden_absent",lambda x:x["records"][0]["fields"].pop("isHidden")),
            ("rank0_minute",lambda x:x["records"][0]["fields"]["assetDate"].update(value=REF.capture_utc_minute_ms-1)),
            ("rank0_name",lambda x:x["records"][1]["fields"]["filenameEnc"].update(value="OTHER.HEIC")),
            ("rank0_live_or_alternate",lambda x:x["records"][0]["fields"].update(resOriginalVidComplRes=f({}))),
            ("rank0_original_fields",lambda x:x["records"][1]["fields"].pop("resOriginalRes")),
            ("rank0_type",lambda x:x["records"][1]["fields"]["resOriginalFileType"].update(value="com.adobe.raw-image")),
            ("rank0_size",lambda x:x["records"][1]["fields"]["resOriginalRes"]["value"].update(size=REF.size+1)),
            ("rank0_checksum",lambda x:x["records"][1]["fields"]["resOriginalRes"]["value"].pop("fileChecksum")),
            ("rank0_cdn_host",lambda x:x["records"][1]["fields"]["resOriginalRes"]["value"].update(downloadURL="https://evil.example/B/x")),
        ):
            phases=[];x=fixture();mutate(x)
            with self.assertRaises(Refused):select_original(x,REF,report=phases.append)
            self.assertEqual(phases[-1],phase)
    def test_sparse_visible_one_original_and_public_fixture_shapes(self):
        import base64
        x=fixture();af=x["records"][0]["fields"];mf=x["records"][1]["fields"]
        af["isHidden"]={"value":0,"type":"INT64"}
        af.pop("isDeleted");af.pop("isExpunged")
        af["assetDate"]={"value":REF.capture_utc_minute_ms+12345,"type":"TIMESTAMP"}
        af["masterRef"]["type"]="REFERENCE"
        mf["filenameEnc"]={"value":base64.b64encode(REF.filename.encode()).decode(),"type":"ENCRYPTED_BYTES"}
        mf["itemType"]["type"]="STRING";mf["resOriginalFileType"]["type"]="STRING"
        mf["resOriginalRes"]["type"]="ASSETID"
        # Historical pinned VCR uses a literal filename template; Requests
        # escapes braces but preserves strict same approved host/zone.
        mf["resOriginalRes"]["value"]["downloadURL"]="https://cvws.icloud-content.com/B/synthetic/"+"$"+"{f}?ckc=com.apple.photos.cloud&ckz=PrimarySync"
        with self.assertRaises(Refused):select_original(x,REF)
        o=select_original(x,REF,_visible_rank0=True)
        self.assertEqual(o.size,REF.size);self.assertEqual(o.media_type,"public.heic")
        from requests import Request
        self.assertEqual(exact_cdn(Request("GET",o.resource_url).prepare().url).split("?")[1],"ckc=com.apple.photos.cloud&ckz=PrimarySync")
        for side,field,state,value in (
            ("asset","isHidden","absent",None),
            ("asset","isDeleted","true",{"value":1,"type":"INT64"}),
            ("asset","isExpunged","invalid",{"value":None}),
            ("asset","isHidden","invalid",{"value":"0","type":"INT64"}),
            ("master","isDeleted","true",{"value":True}),
            ("master","isHidden","invalid",{"value":0,"type":"STRING"}),
            ("master","isExpunged","true",{"value":1}),
        ):
            bad=copy.deepcopy(x);fields=bad["records"][0 if side=="asset" else 1]["fields"]
            if state=="absent":fields.pop(field,None)
            else:fields[field]=value
            phases=[]
            with self.assertRaises(Refused):select_original(bad,REF,_visible_rank0=True,report=phases.append)
            self.assertEqual(phases[-1],"rank0_"+side+"_"+field+"_"+state)
        for field in ("resOriginalVidComplRes","resOriginalAltRes"):
            bad=copy.deepcopy(x);bad["records"][1]["fields"][field]={"value":{},"type":"ASSETID"}
            with self.assertRaises(Refused):select_original(bad,REF,_visible_rank0=True)
        bad=copy.deepcopy(x);bad["records"][1]["fields"]["filenameEnc"]["value"]="invalid!base64"
        with self.assertRaises(Refused):select_original(bad,REF,_visible_rank0=True)
    def test_exact_minute_boundary(self):
        for delta in (0,1,30000,59999):
            x=fixture();x["records"][0]["fields"]["assetDate"]["value"]=REF.capture_utc_minute_ms+delta
            self.assertEqual(select_original(x,REF).size,REF.size)
        for delta in (-1,-1000,60000,60001):
            x=fixture();x["records"][0]["fields"]["assetDate"]["value"]=REF.capture_utc_minute_ms+delta
            with self.assertRaises(Refused):select_original(x,REF)
        for invalid in (REF.capture_utc_minute_ms+1,True,946684799999):
            with self.assertRaises(Refused):
                OwnerReference(REF.filename,REF.size,REF.sha256,invalid).validate()
    def test_no_ambiguous_or_other_asset(self):
        for mutate in (
            lambda x:x["records"].append(copy.deepcopy(x["records"][0])),
            lambda x:x["records"].pop(),
            lambda x:x["records"][0]["fields"]["masterRef"].update(value={"recordName":"other"}),
            lambda x:x["records"][0]["fields"].pop("isHidden"),
            lambda x:x["records"][0]["fields"]["isDeleted"].update(value=1),
            lambda x:x["records"][0]["fields"]["assetDate"].update(value=REF.capture_utc_minute_ms+60000),
            lambda x:x["records"][1]["fields"]["filenameEnc"].update(value="IMG_9999.HEIC"),
            lambda x:x["records"][1]["fields"]["resOriginalRes"]["value"].update(size=REF.size+1),
            lambda x:x["records"][0]["fields"].update(resOriginalVidComplRes=f({})),
            lambda x:x["records"][1]["fields"].update(resOriginalAltRes=f({})),
            lambda x:x["records"][1]["fields"]["resOriginalFileType"].update(value="com.adobe.raw-image"),
        ):
            x=fixture();mutate(x)
            with self.assertRaises(Refused):select_original(x,REF)
    def test_exact_cdn_rejects_unknown_redirect_and_scope(self):
        self.assertEqual(exact_cdn(URL),URL)
        for url in (URL.replace("cvws.icloud-content.com","evil.example"),
                    URL.replace("cvws.icloud-content.com","cvws.icloud-content.com.evil.example"),
                    URL.replace("https:","http:"),URL.replace("/B/","/B/%2e%2e/"),
                    URL+"&ckz=other",URL.replace("PrimarySync","SharedSync"),URL+"#fragment",
                    URL.replace("https://","https://user@"),URL.replace(".com/B",".com:444/B")):
            with self.assertRaises(Refused):exact_cdn(url)
    def test_cdn_public_apple_scope_and_strict_normalization(self):
        from one_original import same_prepared_target
        from requests import Request
        allowed=[
            URL.replace("cvws.","p123-content.").replace("/B/","/D/"),
            URL.replace(".com/B",".com:443/B"),
            "https://cvws.icloud-content.com/D/synthetic-capability",
            "https://a.icloud-content.com/B/synthetic"+"$"+"{f}?token=a%2Fb%2Bc%3D",
            "https://p123-content.icloud-content.com/D/synthetic-token?o=opaque&v=1",
            "https://p123-content.icloud-content.com/D/synthetic-token?ckc=com.apple.photos.cloud",
            "https://cvws.icloud-content.com/B/synthetic/"+"$"+"{f}?ckz=PrimarySync",
        ]
        # Literal template is only an exact terminal path segment; no substitution.
        allowed[3]=allowed[3].replace("synthetic$","synthetic/$")
        for url in allowed:
            self.assertEqual(exact_cdn(url),url)
            prepared=Request("GET",url).prepare().url
            self.assertEqual(exact_cdn(prepared),prepared)
            self.assertTrue(same_prepared_target(url,prepared))
        cases=[
            ("scheme","http://cvws.icloud-content.com/B/token"),
            ("scheme","https://cvws.icloud-content.com/B/token#fragment"),
            ("host","https://cvws.icloud-content.com.evil.example/B/token"),
            ("host","https://nested.cvws.icloud-content.com/B/token"),
            ("host","https://icloud-content.com/B/token"),
            ("host","https://cvws.icloud-content.com@evil.example/B/token"),
            ("host","https://cvws.icloud-content.com:444/B/token"),
            ("host","https://cvws.icloud-content.com./B/token"),
            ("path","https://cvws.icloud-content.com/X/token"),
            ("path","https://cvws.icloud-content.com/B/%2e%2e/token"),
            ("path","https://cvws.icloud-content.com/D/token%2Fescape"),
            ("path","https://cvws.icloud-content.com/D/token%5Cescape"),
            ("path","https://cvws.icloud-content.com/D/token//next"),
            ("template","https://cvws.icloud-content.com/B/token/"+"$"+"{evil}"),
            ("template","https://cvws.icloud-content.com/B/token/"+"$"+"{f}/next"),
            ("query","https://cvws.icloud-content.com/D/token?x=1&X=2"),
            ("query","https://cvws.icloud-content.com/D/token?redirect=evil"),
            ("query","https://cvws.icloud-content.com/D/token?x=%0d%0a"),
            ("query","https://cvws.icloud-content.com/D/token?x=%252f"),
            ("query","https://cvws.icloud-content.com/D/token?x=%26evil%3D1"),
            ("query","https://cvws.icloud-content.com/D/token?ckC=com.apple.photos.cloud"),
            ("container","https://cvws.icloud-content.com/D/token?ckc=other"),
            ("zone","https://cvws.icloud-content.com/D/token?ckz=SharedSync"),
        ]
        for phase,url in cases:
            phases=[]
            with self.assertRaises(Refused):exact_cdn(url,report=phases.append)
            self.assertEqual(phases[-1],"rank0_cdn_"+phase)
        self.assertFalse(same_prepared_target(allowed[0],allowed[0].replace("synthetic","altered")))
    def test_whole_response_200_and_206_with_exact_range(self):
        o=select_original(fixture(),REF)
        base={"Content-Length":str(REF.size),"Content-Type":"image/heic"}
        full=f"bytes 0-{REF.size-1}/{REF.size}"
        for status,header in ((200,None),(200,full),(206,full),(200," BYTES  0-"+str(REF.size-1)+"/"+str(REF.size)+" ")):
            h=dict(base)
            if header is not None:h["Content-Range"]=header
            r=Response(status=status,headers=h)
            self.assertEqual(verified_bytes(r,o,REF),DATA);self.assertTrue(r.closed)
        for status,header,phase in (
            (206,None,"media_range_missing"),
            (200,f"bytes 1-{REF.size-1}/{REF.size}","media_range_start"),
            (206,f"bytes 0-{REF.size-2}/{REF.size}","media_range_end"),
            (200,f"bytes 0-{REF.size-1}/{REF.size+1}","media_range_total"),
            (200,f"bytes 0-{REF.size-1}/*","media_range_syntax"),
            (206,f"bytes 0-{REF.size-1}/{REF.size}, {full}","media_range_syntax"),
            (200,full+"\r\n","media_range_syntax"),
            (200,"bytes 0-999999999999/999999999999","media_range_syntax"),
            (200,"items 0-1/2","media_range_syntax"),
        ):
            h=dict(base)
            if header is not None:h["Content-Range"]=header
            r=Response(status=status,headers=h);phases=[]
            with self.assertRaises(Refused):verified_bytes(r,o,REF,report=phases.append)
            self.assertEqual(phases[-1],phase);self.assertTrue(r.closed)
        # Full-looking headers never substitute independent bytes/size proof.
        for response in (
            Response(status=200,headers={**base,"Content-Range":full},body=b"x"*REF.size),
            Response(status=200,headers={**base,"Content-Range":full},chunks=[DATA[:-1]]),
            Response(status=200,headers={**base,"Content-Range":full,"Content-Length":str(REF.size-1)}),
            Response(status=200,headers={**base,"Content-Range":full,"Content-Type":"multipart/byteranges"}),
        ):
            with self.assertRaises(Refused):verified_bytes(response,o,REF)
            self.assertTrue(response.closed)
    def test_exact_response_rejects_malicious_or_wrong_bytes(self):
        o=select_original(fixture(),REF)
        for response in (Response(status=302,redirect=True),Response(status=206),
                         Response(headers={"Content-Length":str(REF.size),"Content-Encoding":"gzip","Content-Type":"image/heic"}),
                         Response(headers={"Content-Length":"0","Content-Type":"image/heic"}),
                         Response(headers={"Content-Length":str(REF.size),"Content-Type":"text/html"}),
                         Response(headers={"Content-Length":str(REF.size),"Content-Type":"image/heic"},chunks=[DATA+b"x"]),
                         Response(headers={"Content-Length":str(REF.size),"Content-Type":"image/heic"},chunks=[DATA[:-1]]),
                         Response(body=b"x"*REF.size),
                         Response(headers={"Content-Length":str(REF.size),"Content-Type":"image/heic","Content-Range":"bytes 1-2/3"})):
            with self.assertRaises(Refused):verified_bytes(response,o,REF)
            self.assertTrue(response.closed)
        response=Response(status=206,headers={"Content-Length":str(REF.size),"Content-Type":"image/heic",
                           "Content-Range":f"bytes 0-{REF.size-1}/{REF.size}"})
        self.assertEqual(verified_bytes(response,o,REF),DATA)
        response=Response()
        with self.assertRaises(Refused):verified_bytes(response,o,REF,clock=lambda:61,start=0)
    def test_one_query_and_no_unbounded_scan(self):
        p=build_list_plan("https://p123-ckdatabasews.icloud.com",{"clientId":"synthetic","dsid":"123"},"123")
        import json
        body=json.loads(p.list_body)
        self.assertEqual(body["resultsLimit"],2)
        self.assertNotIn("locationEnc",body["desiredKeys"])
        self.assertNotIn("captionEnc",body["desiredKeys"])
        self.assertEqual(len(p.grants()),2)
        class Gate:
            def metadata_only(self,grants,*,trusted_host):self.grants=grants;self.host=trusted_host
        class Session:
            def __init__(self):self.calls=[]
            def post(self,url,**kw):
                self.calls.append((url,kw["data"]))
                data={"records":[{"fields":{"state":f("FINISHED")}}]} if len(self.calls)==1 else fixture()
                return type("J",(),{"json":lambda _:data})()
        s=Session();g=Gate()
        with self.assertRaises(Refused):fetch_one_record(s,g,p,REF,owner_confirmed=True)
        self.assertEqual(s.calls,[])
        with patch("one_original.ONE_ORIGINAL_ENABLED",True):
            self.assertEqual(fetch_one_record(s,g,p,REF,owner_confirmed=True).size,REF.size)
        self.assertEqual(len(s.calls),2);self.assertEqual(tuple(g.grants),p.grants())
    def test_disabled_and_sterile_single_get(self):
        o=select_original(fixture(),REF)
        with self.assertRaises(Refused):OneShotOriginalGrant(o,REF)
        grant=OneShotOriginalGrant(o,REF,owner_confirmed=True)
        with self.assertRaises(Refused):download_exact(grant)
        calls=[]
        class FakeSession:
            def __init__(self):self.headers={"Authorization":"fixture-never-send"};self.cookies={"cookie":"fixture"};self.trust_env=True
            def __enter__(self):return self
            def __exit__(self,*_):pass
            def send(self,req,**kw):
                calls.append((req,kw));self_test.assertFalse(self.trust_env)
                self_test.assertFalse(self.cookies);self_test.assertFalse(self.headers);return Response()
        self_test=self
        with patch("one_original.ONE_ORIGINAL_ENABLED",True),patch("requests.Session",FakeSession):
            self.assertEqual(download_exact(grant),DATA)
            with self.assertRaises(Refused):download_exact(grant)
        self.assertEqual(len(calls),1)
        req,kw=calls[0];self.assertEqual(set(k.lower() for k in req.headers),{"range","accept-encoding"})
        self.assertTrue(kw["verify"]);self.assertFalse(kw["allow_redirects"]);self.assertEqual(kw["proxies"],{})
    def test_stage_writes_only_exact_verified_bytes_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as d:
            stage=Path(d)
            with self.assertRaises(Refused):stage_verified_bytes(stage,REF,b"wrong")
            self.assertFalse(any(stage.iterdir()))
            self.assertEqual(stage_verified_bytes(stage,REF,DATA),{"status":"ok","verified_original_bytes":REF.size,"sha256_match":True})
            self.assertEqual((stage/"one-original.stage").read_bytes(),DATA)
            with self.assertRaises(Refused):stage_verified_bytes(stage,REF,DATA)
    def test_reference_limits(self):
        for bad in (OwnerReference("../x.HEIC",1,"a"*64,REF.capture_utc_minute_ms),
                    OwnerReference(REF.filename,MAX_BYTES+1,"a"*64,REF.capture_utc_minute_ms),
                    OwnerReference(REF.filename,1,"bad",REF.capture_utc_minute_ms)):
            with self.assertRaises(Refused):bad.validate()

if __name__=="__main__":unittest.main()
