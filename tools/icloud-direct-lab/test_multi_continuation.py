"""Synthetic bounded continuation across more than two page windows."""
import unittest,struct
from multi_original_iteration import Checkpoint,State,Refused,MAX_PAGES
from test_multi_original_iteration import make,pair,page,receipt
def records(start,count):
    rows=[]
    for rank in range(start,min(count,start+8)):rows.extend(pair(str(rank)))
    return page(*rows)
def settle_window(n,checkpoint=None):
    it=make(n)
    if checkpoint is not None:
        req=it.resume_request(checkpoint)
        if req is not None:assert it.accept_page(req,records(req.rank,n)) is True
    tickets=[]
    while (req:=it.next_request()) is not None:
        tickets.extend(it.accept_page(req,records(req.rank,n)))
    return it,tickets,it.checkpoint().pack()
class Tests(unittest.TestCase):
    def test_five_windows_over_128_distinct_no_false_complete(self):
        n=150;cp=None;seen=set();ranks=[]
        for _ in range(5):
            it,ts,cp=settle_window(n,cp);ranks.append(it.scanned)
            for t in ts:self.assertNotIn(t.asset,seen);seen.add(t.asset)
            if it.scanned<n:self.assertEqual(it.status,State.MORE)
        self.assertEqual(ranks,[32,64,96,128,150]);self.assertEqual(len(seen),150)
        self.assertEqual(it.status,State.SCANNED);self.assertFalse(it.no_new([receipt(t) for t in ts]))
        end=make(n);self.assertIsNone(end.resume_request(cp));self.assertEqual(end.scanned,0)
    def test_count_change_restart_without_boundary_query(self):
        _,_,cp=settle_window(150)
        for n in (149,151,0):
            it=make(n);self.assertIsNone(it.resume_request(cp));self.assertEqual(it.scanned,0)
            self.assertEqual(it.next_request().rank if n else 0,0)
    def test_torn_foreign_and_edited_rank_restart(self):
        _,_,cp=settle_window(150)
        bad=bytearray(cp);bad[-1]^=1
        rank=bytearray(cp);rank[104:108]=struct.pack("<I",90)
        for raw in (bytes(bad),bytes(rank),cp[:-1],b"",bytes(172)):
            it=make(150);self.assertIsNone(it.resume_request(raw));self.assertEqual(it.scanned,0)
        it=make(150,dsid="987654321");self.assertIsNone(it.resume_request(cp))
        it=make(150,key=b"x"*32);self.assertIsNone(it.resume_request(cp))
    def test_same_count_reordered_or_generation_changed_restart(self):
        _,_,cp=settle_window(150)
        for mutation in ("order","generation","hidden"):
            it=make(150);req=it.resume_request(cp);obj=records(req.rank,150)
            self.assertEqual(req.rank,31)
            if mutation=="order":obj["records"][0:2],obj["records"][2:4]=obj["records"][2:4],obj["records"][0:2]
            elif mutation=="generation":obj["records"][1]["recordChangeTag"]="changed"
            else:obj["records"][0]["fields"]["isHidden"]["value"]=1
            self.assertIs(it.accept_page(req,obj),False);self.assertEqual(it.scanned,0);self.assertEqual(it.next_request().rank,0)
    def test_valid_boundary_resume_and_no_second_resume(self):
        _,_,cp=settle_window(150);it=make(150);req=it.resume_request(cp)
        self.assertTrue(req.resume);self.assertEqual(req.rank,31)
        self.assertIs(it.accept_page(req,records(req.rank,150)),True);self.assertEqual(it.scanned,32)
        with self.assertRaises(Refused):it.resume_request(cp)
        self.assertEqual(it.next_request().rank,32)
    def test_checkpoint_not_emitted_before_page(self):
        it=make(150)
        with self.assertRaises(Refused):it.checkpoint()
        req=it.next_request()
        with self.assertRaises(Refused):it.checkpoint()
if __name__=="__main__":unittest.main()
