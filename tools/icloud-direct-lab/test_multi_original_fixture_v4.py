"""Synthetic fixture compatibility against actual V4 parent frame codec."""
import hashlib,pathlib,struct,tempfile,unittest
from multi_original_fixture_v4 import Channel,Fixture,run_fixture,COUNT,main
from multi_original_wire_v4 import Channel as Parent,Type,Grant,Result,Phase
from multi_original_iteration import Checkpoint
from worker_ipc import login_secret,ProtocolError
from multi_fixture_media import resources,mov,png,JPEG
KEY=b"k"*32
class Tests(unittest.TestCase):
    def run_window(self,op,checkpoint=None,expect_rank=0,wrong_commit=False):
        f=Fixture(KEY,op,1);rows=[];acks=[];checkpoints=[];proofs=[];source=[];resume=[];tickets=[];rank=[expect_rank];page_end=[False];final=[0];n=[0];index=[0];expected={}
        with tempfile.TemporaryDirectory() as td:
            out=pathlib.Path(td)/"output";out.mkdir()
            incoming=bytearray();queue=bytearray();parent=Parent(lambda _:b"",incoming.extend,parent=True)
            parent.send(Type.HELLO,Grant(op,1,KEY).pack());parent.send(Type.SIGN_IN)
            def parser_read(want):b=bytes(queue[:want]);del queue[:want];return b
            parser=Parent(parser_read,lambda _:None,parent=True)
            def decide():
                if index[0]>=len(tickets):return
                ticket=tickets[index[0]];token=ticket[:32];r,role,data=expected[token]
                if role==3:parent.send(Type.DEFER,token+b"\1\0\0\0")
                elif r<3 or r==64:parent.send(Type.FETCH,token)
                else:parent.send(Type.SKIP,token+hashlib.sha256(data).digest())
            def write(raw):
                queue.extend(raw);kind,p=parser.recv()
                if kind is Type.PROMPT:
                    parent.send(Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")) if p==b"\1" else parent.send(Type.CODE_SECRET,"123456".encode("utf-16-le"))
                elif kind is Type.RESULT:
                    result=Result.unpack(p)
                    if result.phase is Phase.AUTHENTICATED:parent.send(Type.SOURCE)
                    else:rows.append(result.phase)
                elif kind is Type.SOURCE_RESULT:
                    source.append(p);self.assertEqual(p,struct.pack("<32s32s32sQ",f.account,f.library,f.zone,COUNT))
                    if checkpoint:parent.send(Type.RESUME,checkpoint)
                    else:parent.send(Type.PAGE)
                elif kind is Type.RESUME_RESULT:
                    status,_,offset=struct.unpack("<B3sI",p);resume.append((status,offset));self.assertEqual(offset,expect_rank);parent.send(Type.PAGE)
                elif kind is Type.PAGE_HEADER:
                    start,r,count,fin,_=struct.unpack("<IHHB3s",p);self.assertEqual(start,rank[0]);rank[0]+=r;final[0]=fin;n[0]=count
                    tickets.clear();expected.clear();index[0]=0
                    for rnk in range(start,start+r):
                        for _,_,_,tok,_,role,_,data in f.items(rnk):expected[tok]=(rnk,role,data)
                    self.assertEqual(count,len(expected))
                elif kind is Type.TICKET:
                    tickets.append(p)
                    if len(tickets)==n[0]:decide()
                elif kind is Type.PROOF:
                    token,size,sha,grant=struct.unpack("<32sQ32s32s",p);r,role,data=expected[token];file=out/"one-original.stage"
                    self.assertEqual(size,len(data));self.assertEqual(file.read_bytes(),data);self.assertEqual(hashlib.sha256(file.read_bytes()).digest(),sha);self.assertEqual(grant,tickets[index[0]][128:160]);proofs.append((r,role))
                    file.unlink();parent.send(Type.COMMIT,token+(b"z"*32 if wrong_commit else sha))
                elif kind is Type.RECEIPT_ACK:
                    acks.append(p[32]);index[0]+=1;decide()
                elif kind is Type.CHECKPOINT:
                    cp=Checkpoint.unpack(p);self.assertEqual(cp.rank,rank[0]);self.assertEqual(p,f.checkpoint(rank[0]));checkpoints.append(p)
                    parent.send(Type.PAGE if final[0]==1 else Type.CLOSE)
            def read(want):b=bytes(incoming[:min(want,7)]);del incoming[:len(b)];return b
            child=Channel(read,write)
            if wrong_commit:
                with self.assertRaises(ProtocolError):run_fixture(child,123,out)
                self.assertEqual(acks,[]);return
            run_fixture(child,123,out);self.assertEqual(rows,[Phase.CLOSE_ACCEPTED]);self.assertFalse(list(out.iterdir()))
        return checkpoints,acks,proofs,resume
    def test_full_window_resume_65(self):
        first,acks,proofs,resume=self.run_window(b"a"*32)
        self.assertEqual([Checkpoint.unpack(x).rank for x in first],[16,32,48,64]);self.assertEqual(len(acks),65);self.assertEqual(proofs,[(0,1),(1,1),(2,2)])
        second,acks,proofs,resume=self.run_window(b"b"*32,first[-1],64)
        self.assertEqual(resume,[(1,64)]);self.assertEqual(Checkpoint.unpack(second[-1]).rank,65);self.assertEqual(proofs,[(64,1)])
    def test_torn_checkpoint_and_wrong_commit(self):
        f=Fixture(KEY,b"a"*32,1);cp=bytearray(f.checkpoint(64));cp[-1]^=1
        _,_,_,resume=self.run_window(b"c"*32,bytes(cp),0);self.assertEqual(resume,[(2,0)])
        self.run_window(b"d"*32,wrong_commit=True)
    def test_media_bytes_unique_and_native_entry_inert(self):
        self.assertEqual(main([]),1);self.assertEqual(JPEG[:3],b"\xff\xd8\xff");self.assertEqual(JPEG[-2:],b"\xff\xd9")
        self.assertEqual(mov(1)[4:8],b"ftyp");self.assertNotEqual(mov(1),mov(2))
        data=[d for rank in range(65) for _,_,d in resources(rank)];self.assertEqual(len(data),66);self.assertEqual(len({hashlib.sha256(x).digest() for x in data}),66)
if __name__=="__main__":unittest.main()
