"""Zero-network fixture session wire against actual V4 session parent codec."""
import hashlib,struct,tempfile,pathlib,unittest
from multi_original_fixture_v4 import Channel,Fixture,run_fixture
from multi_original_wire_v4 import Channel as Parent,Type,Grant,Result,Phase
from worker_ipc import login_secret
from fixture_session_material import CHUNK
KEY=b"k"*32;ENTROPY=b"e"*32
class Tests(unittest.TestCase):
    def window(self,operation,previous=None,checkpoint=None,wrong_entropy=False,early=True,abort_after_save=False):
        op=bytes([operation])*32;f=Fixture(KEY,op,1)
        incoming=bytearray();queue=bytearray();parent=Parent(lambda _:b"",incoming.extend,parent=True)
        parent.send(Type.HELLO,Grant(op,1,KEY).pack())
        if previous:
            expiry,cipher=previous;entropy=b"z"*32 if wrong_entropy else ENTROPY
            parent.send(Type.RESTORE_BEGIN,f.account+f.library+f.zone+entropy+struct.pack("<IQ32s",len(cipher),expiry,hashlib.sha256(cipher).digest()))
            n=(len(cipher)+CHUNK-1)//CHUNK
            for i in range(n):parent.send(Type.RESTORE_CHUNK,struct.pack("<HH",i,n)+cipher[i*CHUNK:(i+1)*CHUNK])
        else:parent.send(Type.SIGN_IN)
        prompts=[];restore=[];checkpoints=[];save=[];chunks=[];result=[];tickets=[];index=[0];n=[0];final=[0]
        def rb(n):b=bytes(queue[:n]);del queue[:n];return b
        parser=Parent(rb,lambda _:None,parent=True)
        def next_ticket():
            if index[0]<len(tickets):parent.send(Type.DEFER,tickets[index[0]][:32]+b"\1\0\0\0")
        def write(raw):
            queue.extend(raw);kind,p=parser.recv()
            if kind is Type.PROMPT:
                prompts.append(p);parent.send(Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")) if p==b"\1" else parent.send(Type.CODE_SECRET,"123456".encode("utf-16-le"))
            elif kind is Type.RESULT:
                phase=Result.unpack(p).phase;result.append(phase)
                if phase is Phase.AUTHENTICATED:parent.send(Type.SOURCE)
            elif kind is Type.RESTORE_RESULT:
                restore.append(p[0])
                if p[0]==1:parent.send(Type.SOURCE)
            elif kind is Type.SOURCE_RESULT:
                self.assertEqual(p,struct.pack("<32s32s32sQ",f.account,f.library,f.zone,65))
                if early:parent.send(Type.SAVE_SESSION,ENTROPY)
                elif checkpoint:parent.send(Type.RESUME,checkpoint)
                else:parent.send(Type.PAGE)
            elif kind is Type.RESUME_RESULT:
                self.assertEqual(struct.unpack("<B3sI",p),(1,b"\0"*3,64));parent.send(Type.PAGE)
            elif kind is Type.PAGE_HEADER:
                start,rows,nv,fin,_=struct.unpack("<IHHB3s",p);self.assertEqual(start,64 if checkpoint else (len(checkpoints)*16));n[0]=nv;final[0]=fin;tickets.clear();index[0]=0
            elif kind is Type.TICKET:
                tickets.append(p)
                if len(tickets)==n[0]:next_ticket()
            elif kind is Type.RECEIPT_ACK:
                self.assertEqual(p[:32],tickets[index[0]][:32]);self.assertEqual(p[32],2);index[0]+=1;next_ticket()
            elif kind is Type.CHECKPOINT:
                checkpoints.append(p)
                if final[0]==1:parent.send(Type.PAGE)
                else:parent.send(Type.CLOSE if early else Type.SAVE_SESSION, b"" if early else ENTROPY)
            elif kind is Type.SAVE_RESULT:
                save.append(struct.unpack("<B3xIQ32s",p))
                if save[-1][0]!=1:
                    if early:parent.send(Type.RESUME,checkpoint) if checkpoint else parent.send(Type.PAGE)
                    else:parent.send(Type.CLOSE)
            elif kind is Type.SESSION_CHUNK:
                i,total=struct.unpack("<HH",p[:4]);self.assertEqual(i,len(chunks));chunks.append(p[4:])
                if len(chunks)==total:
                    if abort_after_save:parent.send(Type.CANCEL)
                    elif early:parent.send(Type.RESUME,checkpoint) if checkpoint else parent.send(Type.PAGE)
                    else:parent.send(Type.CLOSE)
        def rd(n):b=bytes(incoming[:min(n,11)]);del incoming[:len(b)];return b
        with tempfile.TemporaryDirectory() as td:
            out=pathlib.Path(td)/"output";out.mkdir();run_fixture(Channel(rd,write),33,out);self.assertEqual(list(out.iterdir()),[])
        if wrong_entropy:
            self.assertEqual(restore,[3]);self.assertEqual(prompts,[]);self.assertEqual(save,[]);return None,None
        self.assertEqual(prompts,[] if previous else [b"\1",b"\2"])
        if previous:self.assertEqual(restore,[1])
        self.assertEqual(result[-1],Phase.CANCELLED if abort_after_save else Phase.CLOSE_ACCEPTED)
        if operation==3:
            self.assertEqual(save,[(2,0,0,b"\0"*32)]);self.assertEqual(chunks,[]);return checkpoints[-1],None
        status,size,expiry,sha=save[0];self.assertEqual(status,1);cipher=b"".join(chunks)
        self.assertEqual(len(cipher),size);self.assertEqual(hashlib.sha256(cipher).digest(),sha);self.assertNotIn(b"fixture-cookie",cipher)
        return (checkpoints[-1] if checkpoints else None),(expiry,cipher)
    def test_save_restore_refuse_and_wrong_entropy(self):
        cp,saved=self.window(1);self.assertEqual(struct.unpack_from("<I",cp,104)[0],64)
        end,again=self.window(2,saved,cp);self.assertEqual(struct.unpack_from("<I",end,104)[0],65)
        self.window(3,saved,cp)
        self.window(4,saved,cp,wrong_entropy=True)
    def test_cancel_before_first_page_and_restore(self):
        cp,saved=self.window(1,abort_after_save=True);self.assertIsNone(cp)
        cp2,_=self.window(2,saved);self.assertEqual(struct.unpack_from("<I",cp2,104)[0],64)
if __name__=="__main__":unittest.main()
