import copy,hashlib,unittest
from dataclasses import replace
from test_rendition_candidate import synthetic
from test_multi_original_iteration import make,page
from rendition_transport_fixture import FixtureTransport,FixtureResponse,Receipt
from offline_lab import Refused

DATA=b"\xff\xd8\xffsynthetic-jpeg\xff\xd9"
def prepare():
    a,m=synthetic();r=m["fields"]["resJPEGMedRes"]["value"];r["size"]=len(DATA);u=r["downloadURL"]
    it=make(1);req=it.next_request();p=page(a,m)
    f=FixtureTransport(it,req,p,b"x"*32,1);g=f.grants()[0]
    response=FixtureResponse(u,200,{"Content-Length":str(len(DATA)),"Content-Type":"image/jpeg"},(DATA,))
    return it,req,p,f,g,response

class Tests(unittest.TestCase):
    def test_exact_grant_and_retained_proof_no_original(self):
        it,req,p,f,g,r=prepare()
        with f:
            f.stage(g,r);proof=f.verify(g)
            self.assertIsInstance(proof,Receipt);self.assertTrue(proof.original_pending);self.assertEqual(proof.sha256,hashlib.sha256(DATA).digest())
            with self.assertRaises(Refused):f.stage(g,r)
        self.assertEqual(it.accept_page(req,p),());self.assertFalse(it.no_new([]))
    def test_auth_redirect_wrong_target_partial_encoding_and_mime(self):
        for change in ({"status_code":401},{"status_code":403},{"status_code":302,"is_redirect":True},{"url":"https://example.org/x"},{"url":"https://cvws.icloud-content.com/D/other"},{"headers":{"Content-Length":str(len(DATA)),"Content-Type":"image/png"}},{"headers":{"Content-Length":str(len(DATA)),"Content-Type":"image/jpeg","Content-Encoding":"gzip"}},{"status_code":206}):
            _,_,_,f,g,r=prepare()
            with f:
                with self.assertRaises(Refused):f.stage(g,replace(r,**change))
                with self.assertRaises(Refused):f.verify(g)
    def test_short_bad_signature_and_retained_corruption(self):
        for body in (DATA[:-1],b"x"*len(DATA)):
            _,_,_,f,g,r=prepare()
            with f:
                with self.assertRaises(Refused):f.stage(g,replace(r,chunks=(body,)))
        _,_,_,f,g,r=prepare()
        with f:
            f.stage(g,r);f._staged[1].seek(0);f._staged[1].write(b"x")
            with self.assertRaises(Refused):f.verify(g)
    def test_wrong_scope_stale_page_and_cancellation(self):
        it,req,p,f,g,r=prepare()
        with f:
            with self.assertRaises(Refused):f.stage(replace(g,epoch=2),r)
        it,req,p,f,g,r=prepare()
        with f:
            f.stage(g,r);it.accept_page(req,p)
            with self.assertRaises(Refused):f.verify(g)
        _,_,_,f,g,r=prepare()
        with f:
            with self.assertRaises(Refused):f.stage(g,r,cancelled=lambda:True)
    def test_complete_range_only_and_deadline(self):
        _,_,_,f,g,r=prepare()
        with f:
            headers=dict(r.headers,**{"Content-Range":f"bytes 0-{len(DATA)-1}/{len(DATA)}"})
            f.stage(g,replace(r,status_code=206,headers=headers))
            self.assertEqual(f.verify(g).size,len(DATA))
        _,_,_,f,g,r=prepare()
        with f:
            headers=dict(r.headers,**{"Content-Range":f"bytes 1-{len(DATA)-1}/{len(DATA)}"})
            with self.assertRaises(Refused):f.stage(g,replace(r,status_code=206,headers=headers))
        _,_,_,f,g,r=prepare()
        with f:
            f._deadline=0
            with self.assertRaises(Refused):f.stage(g,r)
    def test_hidden_page_never_grants(self):
        a,m=synthetic();a["fields"]["isHidden"]={"value":True};it=make(1)
        with self.assertRaises(Refused):FixtureTransport(it,it.next_request(),page(a,m),b"x"*32,1)

if __name__=="__main__":unittest.main()
