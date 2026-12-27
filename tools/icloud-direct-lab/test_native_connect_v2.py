"""V2 real pinned mock authentication, one count, no media. Offline only."""
import io,unittest
from unittest.mock import patch
from test_native_provider_bridge import BridgeTests,Existing,OUT,OP
from worker_ipc import Channel,ConnectGrant,Type,Result,Phase,State,Status,ProtocolError,login_secret,check_ack
from provider_ipc_child import run_reviewed_native_child
from test_prepared_actual import denied,baseline
class ConnectTests(unittest.TestCase):
    def run_count(self,value):
        parent_rows=[];parent=Channel(lambda _:b"",parent_rows.append,parent=True,version=2)
        for k,b in [(Type.HELLO,ConnectGrant(OP,1).pack()),(Type.SIGN_IN,b""),(Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")),(Type.CODE_SECRET,"123456".encode("utf-16-le")),(Type.COUNT,b""),(Type.COUNT,b""),(Type.CLOSE,b"")]:
            parent.send(k,b)
        results=[];sessions=[];inputs=[]
        def runner(ref,output,report,observe):
            source=io.BytesIO(b"".join(parent_rows));wire=[]
            child=Channel(lambda n:source.read(min(n,5)),wire.append,parent=False,version=None)
            with patch("provider_ipc_child.LIVE_NATIVE_PROVIDER_IPC_ENABLED",True),patch("provider_worker.LIVE_PROVIDER_WORKER_ENABLED",True),patch("worker_native_input.LIVE_NATIVE_INPUT_ENABLED",True):
                run_reviewed_native_child(child,99,OUT)
            blob=b"".join(wire)
            self.assertNotIn(b"synthetic-only",blob);self.assertNotIn(b"123456789",blob)
            source=io.BytesIO(blob);parser=Channel(source.read,lambda _:None,parent=True,version=2)
            while source.tell()<len(blob):results.append(parser.receive())
        _,calls,phases,stage=Existing().perform(runner=runner,auth_inputs=inputs,session_observations=sessions,count_value=value)
        self.assertEqual(inputs,[]);self.assertEqual(stage,[])
        self.assertEqual(results[0][0],Type.HELLO_ACK);check_ack(results[0][1],OP,99)
        self.assertEqual([b for k,b in results if k is Type.PROMPT],[b"\x01",b"\x02"])
        r=[Result.unpack(b) for k,b in results if k is Type.RESULT]
        self.assertEqual(r[0].phase,Phase.AUTHENTICATED);self.assertEqual(r[1].count,value)
        self.assertEqual(r[2].phase,Phase.WRONG_ORDER);self.assertEqual(r[3].state,State.CLOSED)
        self.assertEqual(len(calls),9);self.assertEqual(len({id(s) for _,_,s in sessions}),1)
        self.assertEqual(sessions[-1][2].service.session_data,{})
        self.assertEqual(len(sessions[-1][2].cookies),0)
        self.assertEqual(tuple(denied),baseline)
    def test_actual_pinned_count(self):self.run_count(42)
    def test_empty_library(self):self.run_count(0)
    def test_version_scope_and_no_fetch(self):
        for t in (Type.VALIDATE,Type.FETCH):
            with self.assertRaises(ProtocolError):Channel(lambda _:b"",lambda _:None,parent=True,version=2).send(t)
        with self.assertRaises(ProtocolError):Channel(lambda _:b"",lambda _:None,parent=True,version=1).send(Type.HELLO,ConnectGrant(OP,1).pack())
        for op in (b"\x00"*32,b"short"):
            with self.assertRaises(ProtocolError):ConnectGrant(op,1).pack()
if __name__=="__main__":unittest.main()
