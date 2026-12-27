import hashlib,tempfile,unittest
from pathlib import Path
from multi_original_iteration import *
from multi_original_stream import stage_fixture,MAX_CHUNK
from test_multi_original_iteration import make,pair,page
from offline_lab import Refused
class Response:
    def __init__(self,size,*,status=200,span=None,wrong=False,short=False,movie=False):
        self.status_code=status;self.is_redirect=False;self.closed=False;self.size=size;self.wrong=wrong;self.short=short;self.movie=movie
        self.headers={"Content-Length":str(size),"Content-Type":"video/quicktime" if movie else "image/heic"}
        if span is not None:self.headers["Content-Range"]=span
    def iter_content(self,chunk_size):
        assert chunk_size==MAX_CHUNK
        size=self.size-(1 if self.short else 0);header=b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00isom" if self.movie else b"\x00\x00\x00\x14ftypheic\x00\x00\x00\x00mif1"
        pos=0
        while pos<size:
            n=min(chunk_size,size-pos)
            yield (header+b"x"*(n-len(header))) if pos==0 and not self.wrong else b"x"*n
            pos+=n
    def close(self):self.closed=True
def resource(size):
    a,m=pair();m["fields"]["resOriginalRes"]["value"]["size"]=size
    it=make(1);t=it.accept_page(it.next_request(),page(a,m))[0]
    return it.resolve_private(t)
class Tests(unittest.TestCase):
    def test_large_stream_and_parent_rehash(self):
        size=17*1024*1024+33
        with tempfile.TemporaryDirectory() as temp:
            p=Path(temp);r=Response(size,status=206,span=f"bytes 0-{size-1}/{size}")
            n,sha=stage_fixture(r,resource(size),p)
            self.assertEqual(n,size);self.assertTrue(r.closed)
            with (p/"one-original.stage").open("rb") as f:self.assertEqual(hashlib.file_digest(f,"sha256").digest(),sha)
            before=(p/"one-original.stage").stat().st_size
            with self.assertRaises(Refused):stage_fixture(Response(size),resource(size),p)
            self.assertEqual((p/"one-original.stage").stat().st_size,before)
    def test_original_video_and_live_motion_stream(self):
        size=MAX_CHUNK*3+1
        for role in (Role.VIDEO,Role.LIVE_MOTION):
            a,m=pair();f=m["fields"]
            if role is Role.VIDEO:
                f["itemType"]["value"]="com.apple.quicktime-movie";f["resOriginalFileType"]["value"]="com.apple.quicktime-movie";f["resOriginalRes"]["value"]["size"]=size
            else:
                f["resOriginalVidComplFileType"]={"value":"com.apple.quicktime-movie"}
                f["resOriginalVidComplRes"]={"value":{"size":size,"fileChecksum":"fixture-motion","downloadURL":"https://cvws.icloud-content.com/D/motion-fixture"}}
            it=make(1);tickets=it.accept_page(it.next_request(),page(a,m));t=[x for x in tickets if x.role is role][0]
            res=it.resolve_private(t)
            with tempfile.TemporaryDirectory() as temp:
                out=Path(temp);n,sha=stage_fixture(Response(size,movie=True),res,out)
                self.assertEqual(n,size)
                with (out/"one-original.stage").open("rb") as fp:self.assertEqual(hashlib.file_digest(fp,"sha256").digest(),sha)
            with tempfile.TemporaryDirectory() as temp:
                with self.assertRaises(Refused):stage_fixture(Response(size,movie=False),res,Path(temp))
                self.assertEqual(list(Path(temp).iterdir()),[])
    def test_partial_bad_signature_and_cancel_cleanup(self):
        size=MAX_CHUNK*3
        for r in (Response(size,short=True),Response(size,wrong=True),Response(size,status=206,span=f"bytes 1-{size-1}/{size}"),Response(size,status=206)):
            with tempfile.TemporaryDirectory() as temp:
                p=Path(temp)
                with self.assertRaises(Refused):stage_fixture(r,resource(size),p)
                self.assertTrue(r.closed);self.assertEqual(list(p.iterdir()),[])
        with tempfile.TemporaryDirectory() as temp:
            p=Path(temp);calls=[0]
            def cancel():calls[0]+=1;return calls[0]>=3
            r=Response(size)
            with self.assertRaises(Refused):stage_fixture(r,resource(size),p,cancelled=cancel)
            self.assertEqual(list(p.iterdir()),[]);self.assertTrue(r.closed)
if __name__=="__main__":unittest.main()
