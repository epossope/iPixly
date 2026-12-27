"""V3 actual pinned mock provider + automatic original, no network or user file."""
import io,hashlib,struct,unittest
from unittest.mock import patch
from test_native_provider_bridge import Existing,OUT,OP
from worker_ipc import Channel,ConnectGrant,Type,Result,Phase,State,Status,ProtocolError,login_secret,check_ack
from provider_ipc_child import run_reviewed_native_child
from test_prepared_actual import denied,baseline
from one_original import media_signature
DATA=b"\x00\x00\x00\x14ftypheic\x00\x00\x00\x00mif1"+b"synthetic-only"
class StageTests(unittest.TestCase):
    def case(self,*,zero=False,wrong=False,redirect=False):
        frames=[];channel=Channel(lambda _:b"",frames.append,parent=True,version=3)
        for kind,raw in [(Type.HELLO,ConnectGrant(OP,1).pack()),(Type.SIGN_IN,b""),(Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")),(Type.CODE_SECRET,"123456".encode("utf-16-le")),(Type.COUNT,b""),(Type.VALIDATE,b""),(Type.FETCH,b""),(Type.FETCH,b""),(Type.CLOSE,b"")]:
            channel.send(kind,raw)
        results=[];sessions=[];staged=[]
        def stage(output,original,data,_parent_held):
            self.assertEqual(data,DATA);self.assertTrue(_parent_held);self.assertEqual(original.size,len(DATA))
            sha=hashlib.sha256(data).digest();staged.append(sha)
            return {"status":"ok","verified_original_bytes":len(data),"sha256_match":True},sha
        def runner(ref,output,report,observe):
            source=io.BytesIO(b"".join(frames));wire=[]
            child=Channel(lambda n:source.read(min(n,5)),wire.append,parent=False,version=None)
            with patch("provider_ipc_child.LIVE_NATIVE_PROVIDER_IPC_ENABLED",True),patch("provider_worker.LIVE_PROVIDER_WORKER_ENABLED",True),patch("worker_native_input.LIVE_NATIVE_INPUT_ENABLED",True),patch("one_original.stage_automatic",side_effect=stage):
                run_reviewed_native_child(child,99,OUT)
            blob=b"".join(wire)
            for private in (b"synthetic-only",b"123456789",b"IMG_0001.HEIC",b"synthetic-asset",b"opaque-not-sha"):self.assertNotIn(private,blob)
            source=io.BytesIO(blob);parser=Channel(source.read,lambda _:None,parent=True,version=3)
            while source.tell()<len(blob):results.append(parser.receive())
        _,calls,_,_=Existing().perform(runner=runner,auto_data=DATA,count_value=0 if zero else 42,wrong_bytes=wrong,redirect=redirect,full_range=True,session_observations=sessions)
        r=[Result.unpack(b) for k,b in results if k is Type.RESULT];proof=[b for k,b in results if k is Type.STAGE_PROOF]
        self.assertEqual(r[0].phase,Phase.AUTHENTICATED);self.assertEqual(r[1].count,0 if zero else 42);self.assertEqual(r[-1].state,State.CLOSED)
        if zero:
            self.assertEqual(len(calls),9);self.assertEqual(proof,[]);self.assertEqual(staged,[])
        elif wrong or redirect:
            self.assertEqual(len(calls),11);self.assertEqual(proof,[]);self.assertEqual(staged,[]);self.assertNotEqual(r[3].status,Status.OK)
        else:
            self.assertEqual(len(calls),11);self.assertEqual(r[2].phase,Phase.SELECTED);self.assertEqual(r[3].phase,Phase.VERIFIED)
            self.assertEqual(proof,[struct.pack("<Q32s",len(DATA),hashlib.sha256(DATA).digest())]);self.assertEqual(staged,[hashlib.sha256(DATA).digest()])
            self.assertEqual(r[4].phase,Phase.WRONG_ORDER)
            self.assertEqual(len({id(s) for method,path,s in sessions if method!="GET" or path!="/B/synthetic"}),1)
        self.assertEqual(tuple(denied),baseline)
    def test_one_automatic_original(self):self.case()
    def test_empty_no_list(self):self.case(zero=True)
    def test_wrong_signature_not_staged(self):self.case(wrong=True)
    def test_redirect_not_staged(self):self.case(redirect=True)
    def test_signatures(self):
        self.assertTrue(media_signature(DATA,"public.heic"));self.assertFalse(media_signature(DATA,"public.jpeg"));self.assertFalse(media_signature(b"x"*len(DATA),"public.heic"))
if __name__=="__main__":unittest.main()
