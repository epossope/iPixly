import copy,unittest
from test_multi_original_iteration import make,pair,page,receipt
from rendition_candidate import fixture_candidates,Tier
from multi_original_iteration import Ticket
from offline_lab import Refused

def synthetic():
    a,m=pair();f=m["fields"]
    original=copy.deepcopy(f.pop("resOriginalRes"));f.pop("resOriginalFileType")
    f["resJPEGMedRes"]=original;f["resJPEGMedFileType"]={"value":"public.jpeg"}
    f["resJPEGThumbRes"]=copy.deepcopy(original);f["resJPEGThumbFileType"]={"value":"public.jpeg"}
    return a,m

class TestRenditions(unittest.TestCase):
    def test_separate_receipt_and_later_original(self):
        a,m=synthetic();it=make(1);req=it.next_request();c=fixture_candidates(it,req,page(a,m))[0]
        self.assertEqual(c.tier,Tier.MEDIUM);self.assertTrue(c.original_pending);self.assertNotIsInstance(c,Ticket)
        self.assertEqual(it.scanned,0);self.assertEqual(it.accept_page(req,page(a,m)),());self.assertFalse(it.no_new([]))
        original=make(1);t=original.accept_page(original.next_request(),page(*pair()))[0]
        self.assertEqual(c.logical_key,(t.scope,t.asset));self.assertNotEqual(c.generation,t.generation)
        self.assertTrue(original.no_new([receipt(t)]))
    def test_missing_medium_allows_thumb_but_malformed_does_not(self):
        a,m=synthetic();f=m["fields"];f["resJPEGMedRes"]["value"]["size"]=True
        it=make(1);self.assertEqual(fixture_candidates(it,it.next_request(),page(a,m)),())
        f.pop("resJPEGMedRes");f.pop("resJPEGMedFileType");it=make(1)
        self.assertEqual(fixture_candidates(it,it.next_request(),page(a,m))[0].tier,Tier.THUMB)
    def test_no_downgrade_from_original_malformed_or_existing(self):
        for v in ({"value":None},pair()[1]["fields"]["resOriginalRes"]):
            a,m=synthetic();m["fields"]["resOriginalRes"]=v;it=make(1)
            self.assertEqual(fixture_candidates(it,it.next_request(),page(a,m)),())
    def test_visibility_and_conflict(self):
        a,m=synthetic();a["fields"]["isHidden"]={"value":1};it=make(1)
        with self.assertRaises(Refused):fixture_candidates(it,it.next_request(),page(a,m))
        a,m=synthetic();a["fields"]["resJPEGMedRes"]={"value":{}};it=make(1)
        self.assertEqual(fixture_candidates(it,it.next_request(),page(a,m)),())
    def test_scope_and_shared_master_not_logical_merge(self):
        a,m=synthetic();b=copy.deepcopy(a);b["recordName"]="different-asset";it=make(2)
        cs=fixture_candidates(it,it.next_request(),page(a,b,m));self.assertEqual(len(cs),2)
        self.assertEqual(cs[0].master,cs[1].master);self.assertNotEqual(cs[0].logical_key,cs[1].logical_key)
        other=make(1,key=b"z"*32);c=fixture_candidates(other,other.next_request(),page(a,m))[0]
        self.assertNotEqual(c.logical_key,cs[0].logical_key)
    def test_live_video_and_wrong_uti_fail_closed(self):
        for field,value in (("resOriginalVidComplRes",{"value":None}),("resJPEGMedFileType",{"value":"com.apple.quicktime-movie"}),("itemType",{"value":"com.apple.quicktime-movie"})):
            a,m=synthetic();m["fields"][field]=value;it=make(1)
            self.assertEqual(fixture_candidates(it,it.next_request(),page(a,m)),())

if __name__=="__main__":unittest.main()
