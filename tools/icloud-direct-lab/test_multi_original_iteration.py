"""Synthetic tests for bounded source paging, identity and receipt decisions."""
import copy,hashlib,json,unittest
from multi_original_iteration import *
from test_one_original import fixture
KEY=b"g"*32
def make(count,key=KEY,dsid="123456789"):
    return Iteration(service_root="https://p123-ckdatabasews.icloud.com",params={"dsid":dsid},authenticated_dsid=dsid,binding_key=key,count=count)
def pair(tag="a",shared=None):
    a,m=copy.deepcopy(fixture()["records"])
    a["recordName"]="asset-"+tag;m["recordName"]="master-"+(shared or tag)
    a["recordChangeTag"]="asset-gen-"+tag;m["recordChangeTag"]="master-gen-"+(shared or tag)
    a["fields"]["masterRef"]["value"]["recordName"]=m["recordName"]
    return a,m
def page(*records):return {"records":list(records)}
def receipt(t,reverified=True):return Receipt(t,hashlib.sha256(b"synthetic-only").hexdigest(),reverified)
class Tests(unittest.TestCase):
    def test_shared_master_advances_by_asset(self):
        it=make(3);a,m=pair("a","shared");b,_=pair("b","shared")
        req=it.next_request();self.assertEqual(req.rank,0);self.assertEqual(json.loads(req.body)["resultsLimit"],16)
        self.assertEqual(req.grant().body_hash,hashlib.sha256(req.body.encode()).hexdigest())
        t=it.accept_page(req,page(a,b,m));self.assertEqual(len(t),2);self.assertNotEqual(t[0].asset,t[1].asset);self.assertEqual(t[0].master,t[1].master)
        req=it.next_request();self.assertEqual(req.rank,2);c,n=pair("c")
        t+=it.accept_page(req,page(c,n));self.assertEqual(it.status,State.SCANNED);self.assertEqual(it.scanned,3)
        self.assertFalse(it.no_new([]));self.assertTrue(it.no_new([receipt(x) for x in t]))
        self.assertFalse(it.no_new([receipt(t[0]),receipt(t[1])]))
    def test_receipt_scope_generation_and_same_size(self):
        a,m=pair();it=make(1);t=it.accept_page(it.next_request(),page(a,m))[0]
        self.assertEqual(it.decide(t,[receipt(t,False)]),Decision.FETCH)
        self.assertEqual(it.decide(t,[receipt(t)]),Decision.SAVED)
        for other in (make(1,key=b"h"*32),make(1,dsid="987654321")):
            o=other.accept_page(other.next_request(),page(a,m))[0]
            self.assertNotEqual(t.scope,o.scope);self.assertEqual(other.decide(o,[receipt(t)]),Decision.FETCH)
        m["recordChangeTag"]="changed";other=make(1);o=other.accept_page(other.next_request(),page(a,m))[0]
        self.assertEqual(t.scope,o.scope);self.assertNotEqual(t.generation,o.generation);self.assertEqual(other.decide(o,[receipt(t)]),Decision.FETCH)
    def test_refresh_rotated_url_and_no_retry_replay(self):
        a,m=pair();it=make(1);t=it.accept_page(it.next_request(),page(a,m))[0]
        old=it.resolve_private(t).url;req=it.refresh_request(t);self.assertTrue(req.refresh)
        m["fields"]["resOriginalRes"]["value"]["downloadURL"]="https://cvws.icloud-content.com/D/new-synthetic"
        self.assertEqual(it.accept_page(req,page(a,m)),(t,));self.assertNotEqual(it.resolve_private(t).url,old)
        with self.assertRaises(Refused):it.refresh_request(t)
    def test_refresh_version_change_refuses(self):
        a,m=pair();it=make(1);t=it.accept_page(it.next_request(),page(a,m))[0]
        req=it.refresh_request(t);m["fields"]["resOriginalRes"]["value"]["fileChecksum"]="new-opaque"
        with self.assertRaises(Refused):it.accept_page(req,page(a,m))
        self.assertEqual(it.status,State.UNSTABLE);self.assertFalse(it.no_new([receipt(t)]))
        with self.assertRaises(Refused):it.resolve_private(t)
    def test_duplicate_overlap_or_empty_incomplete_fail_closed(self):
        for response in (page(),page(*pair()),page(pair("x")[1])):
            it=make(2);it.accept_page(it.next_request(),page(*pair()))
            with self.assertRaises(Refused):it.accept_page(it.next_request(),response)
            self.assertEqual(it.status,State.UNSTABLE)
    def test_large_mixed_library_checkpoint_and_repeat(self):
        # Includes a whole unavailable page, an unavailable boundary, and
        # unsupported media mixed with new assets beyond the first window.
        n=4099;settled=set()
        unavailable=set(range(24,32))|{521,1023,4098}
        for sweep in range(2):
            cp=None;cursor=0;new=0;gaps=0
            def rows(start):
                records=[]
                for i in range(start,min(n,start+8)):
                    a,m=pair(str(i))
                    if i in unavailable:m["fields"]["itemType"]["value"]="public.camera-raw-image"
                    records.extend((a,m))
                return page(*records)
            while cursor<n:
                it=make(n)
                if cp:
                    req=it.resume_request(cp);self.assertTrue(it.accept_page(req,rows(req.rank)))
                    self.assertEqual(it.scanned,cursor)
                while (req:=it.next_request()) is not None:
                    self.assertEqual(req.rank,cursor)
                    tickets=it.accept_page(req,rows(cursor));gaps+=len(it.gaps)
                    for ticket in tickets:
                        if ticket.key not in settled:new+=1;settled.add(ticket.key)
                    self.assertGreater(it.scanned,cursor)
                    cursor=it.scanned;cp=it.checkpoint().pack()
            self.assertEqual(gaps,len(unavailable))
            self.assertEqual(new,0 if sweep else n-len(unavailable))
    def test_zero_and_bounded_scan_not_global_no_new(self):
        it=make(0);self.assertIsNone(it.next_request());self.assertTrue(it.no_new([]))
        it=make(10);tickets=[]
        for n in range(MAX_PAGES):tickets.extend(it.accept_page(it.next_request(),page(*pair(str(n)))))
        self.assertIsNone(it.next_request());self.assertEqual(it.status,State.MORE)
        self.assertFalse(it.no_new([receipt(x) for x in tickets]))
    def test_generation_visibility_cdn_and_unsupported_alternate(self):
        for mutate in (
            lambda a,m:a.pop("recordChangeTag"),
            lambda a,m:a["fields"]["isHidden"].update(value=1),
            lambda a,m:m["fields"].update(isDeleted={"value":1}),
        ):
            a,m=pair();mutate(a,m);it=make(1)
            with self.assertRaises(Refused):it.accept_page(it.next_request(),page(a,m))
    def test_unsupported_or_unavailable_never_grants_or_blocks_later_assets(self):
        for reason in range(1,6):
            it=make(3);a,m=pair("missing");mf=m["fields"]
            if reason==2:mf["resOriginalAltRes"]={"value":{}}
            if reason==3:mf["itemType"]["value"]="public.camera-raw-image"
            if reason==4:mf["resOriginalRes"]["value"]["downloadURL"]="https://outside.invalid/D/evil"
            if reason==5:mf["resOriginalVidComplRes"]={"value":{}}
            records=(a,) if reason==1 else (a,m)
            ts=it.accept_page(it.next_request(),page(*pair("good"),*records))
            self.assertEqual(len(ts),1);self.assertEqual(it.scanned,2)
            self.assertEqual((it.gaps[0].rank,it.gaps[0].reason),(1,reason))
            cp=it.checkpoint().pack();other=make(3)
            self.assertTrue(other.accept_page(other.resume_request(cp),page(*records)))
            self.assertEqual(other.next_request().rank,2)
            rest=it.accept_page(it.next_request(),page(*pair("later")))
            self.assertEqual(len(rest),1);self.assertFalse(it.no_new([receipt(t) for t in ts+rest]))
    def test_video_and_live_role_source_only_not_transport(self):
        a,m=pair();mf=m["fields"];mf["itemType"]["value"]="com.apple.quicktime-movie";mf["resOriginalFileType"]["value"]="com.apple.quicktime-movie"
        it=make(1);t=it.accept_page(it.next_request(),page(a,m))[0]
        self.assertEqual(t.role,Role.VIDEO);self.assertEqual(it.decide(t,[]),Decision.DEFER)
        a,m=pair();mf=m["fields"];mf["resOriginalVidComplFileType"]={"value":"com.apple.quicktime-movie"};mf["resOriginalVidComplRes"]={"value":{"size":12345,"downloadURL":"https://cvws.icloud-content.com/B/fixture-motion","fileChecksum":"fixture-motion-opaque"}}
        it=make(1);ts=it.accept_page(it.next_request(),page(a,m))
        self.assertEqual([t.role for t in ts],[Role.STILL,Role.LIVE_MOTION]);self.assertEqual(it.decide(ts[1],[]),Decision.DEFER)
        self.assertEqual(ts[0].asset,ts[1].asset);self.assertNotEqual(ts[0].generation,ts[1].generation)
    def test_exact_asset_capture_utc_optional_and_live_roles(self):
        a,m=pair();mf=m["fields"];mf["resOriginalVidComplFileType"]={"value":"com.apple.quicktime-movie"};mf["resOriginalVidComplRes"]={"value":{"size":12345,"downloadURL":"https://cvws.icloud-content.com/B/fixture-motion","fileChecksum":"fixture-motion-opaque"}}
        for value,expected in ((-86400000,-86400000),(0,0),(1577836800123,1577836800123),(True,None),(1.2,None),("123",None),(253402300800000,None),(None,None)):
            a["fields"]["assetDate"]={"value":value}
            m["fields"]["assetDate"]={"value":9999}
            it=make(1);ts=it.accept_page(it.next_request(),page(a,m))
            self.assertEqual([t.capture_utc_ms for t in ts],[expected,expected])
        a["fields"].pop("assetDate")
        it=make(1);ts=it.accept_page(it.next_request(),page(a,m))
        self.assertEqual([t.capture_utc_ms for t in ts],[None,None])
    def test_no_raw_scope_in_ticket_or_repr(self):
        it=make(1);t=it.accept_page(it.next_request(),page(*pair()))[0]
        for text in (repr(t),repr(it.resolve_private(t)),repr(it.scope)):
            self.assertNotIn("123456789",text);self.assertNotIn("asset-a",text);self.assertNotIn("icloud-content",text)
        with self.assertRaises(Refused):it.start_live()
if __name__=="__main__":unittest.main()
