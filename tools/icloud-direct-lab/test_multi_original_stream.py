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
    def test_exact_mp4_original_full_stream_and_negative_type_body_range(self):
        def box(kind,data):return (8+len(data)).to_bytes(4,"big")+kind+data
        full=box(b"ftyp",b"mp42\0\0\0\0isom")+box(b"moov",box(b"free",b"fixture"))+box(b"mdat",b"synthetic")
        a,m=pair();f=m["fields"];f["itemType"]["value"]="public.mpeg-4";f["resOriginalFileType"]["value"]="public.mpeg-4";f["resOriginalRes"]["value"]["size"]=len(full)
        it=make(1);t=it.accept_page(it.next_request(),page(a,m))[0];res=it.resolve_private(t)
        self.assertEqual((t.uti,t.role),("public.mpeg-4",Role.VIDEO))
        class BytesResponse(Response):
            def __init__(self,body,mime="video/mp4",span=None):
                super().__init__(len(full),status=206 if span else 200,span=span)
                self.body=body;self.headers["Content-Type"]=mime
            def iter_content(self,chunk_size):yield self.body
        for mime in ("video/mp4","application/octet-stream"):
            with tempfile.TemporaryDirectory() as temp:
                p=Path(temp);n,sha=stage_fixture(BytesResponse(full,mime),res,p)
                self.assertEqual((n,sha),(len(full),hashlib.sha256(full).digest()))
                self.assertEqual((p/"one-original.stage").read_bytes(),full)
        for response in (
            BytesResponse(full,"video/quicktime"),BytesResponse(full[:-1]),
            BytesResponse(full[:8]+b"qt  "+full[12:]),
            BytesResponse(full[:8]+b"heic"+full[12:]),
            BytesResponse(full.replace(b"moov",b"free")),BytesResponse(full.replace(b"mdat",b"free")),
            BytesResponse(full,span=f"bytes 1-{len(full)-1}/{len(full)}"),
            BytesResponse(full[:20]+b"\xff\xff\xff\xff"+full[24:]),
        ):
            with tempfile.TemporaryDirectory() as temp:
                p=Path(temp)
                with self.assertRaises(Refused):stage_fixture(response,res,p)
                self.assertEqual(list(p.iterdir()),[])
        # Exact role/itemType mismatch and MP4 Live complement remain unavailable.
        for motion in (False,True):
            a,m=pair();f=m["fields"]
            if motion:
                f["resOriginalVidComplFileType"]={"value":"public.mpeg-4"}
                f["resOriginalVidComplRes"]={"value":{"size":len(full),"fileChecksum":"fixture","downloadURL":"https://cvws.icloud-content.com/D/motion-fixture"}}
            else:f["resOriginalFileType"]["value"]="public.mpeg-4"
            it=make(1);self.assertEqual(it.accept_page(it.next_request(),page(a,m)),())
    def test_mp4_wire_id6_exact_video_only(self):
        import struct
        from multi_original_wire_v4 import Type,payload,ProtocolError
        for role in (1,2,3):
            raw=bytes(range(1,161))+struct.pack("<QBB2s",80,role,6,b"\0"*2)
            if role==2:payload(Type.TICKET,raw)
            else:
                with self.assertRaises(ProtocolError):payload(Type.TICKET,raw)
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
