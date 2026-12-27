"""Actual pinned provider + private IPC bridge, all HTTP and input synthetic."""
import io,pathlib,unittest
from unittest.mock import patch
from test_real_one_original import Tests as Existing,denied,baseline
from test_one_original import REF
from worker_ipc import *
from provider_ipc_child import run_reviewed_native_child,main
from offline_lab import Refused
ROOT=pathlib.Path(__file__).resolve().parents[2]
OUT=ROOT/"target/native-bridge-fixture/output"
OP=b"n"*32
G=Grant(OP,7,REF.size,REF.capture_utc_minute_ms,bytes.fromhex(REF.sha256),REF.filename)

class BridgeTests(unittest.TestCase):
    def frames(self,rows):
        out=[];channel=Channel(lambda _:b"",out.append,parent=True)
        for k,p in rows:channel.send(k,p)
        return b"".join(out)
    def run_bridge(self,rows,**kwargs):
        raw=self.frames(rows);results=[];inputs=[];sessions=[]
        def runner(ref,output,report,observe):
            self.assertEqual(ref,REF)
            source=io.BytesIO(raw);wire=[]
            child=Channel(lambda n:source.read(min(n,5)),wire.append,parent=False)
            with patch("provider_ipc_child.LIVE_NATIVE_PROVIDER_IPC_ENABLED",True),patch("provider_worker.LIVE_PROVIDER_WORKER_ENABLED",True),patch("worker_native_input.LIVE_NATIVE_INPUT_ENABLED",True):
                run_reviewed_native_child(child,99,OUT)
            blob=b"".join(wire)
            for private in (b"synthetic-only","synthetic-only".encode("utf-16-le"),b"123456789",REF.filename.encode()):
                self.assertNotIn(private,blob)
            source=io.BytesIO(blob);parent=Channel(lambda n:source.read(min(n,3)),lambda _:None,parent=True)
            while source.tell()<len(blob):results.append(parent.receive())
        _,calls,phases,stage=Existing().perform(runner=runner,auth_inputs=inputs,session_observations=sessions,**kwargs)
        self.assertEqual(inputs,[]) # no console callback at all
        return results,calls,stage,sessions
    def login(self):
        return [(Type.HELLO,G.pack()),(Type.SIGN_IN,b""),
            (Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")),
            (Type.CODE_SECRET,"123456".encode("utf-16-le"))]
    def decode(self,results):
        self.assertEqual(results[0][0],Type.HELLO_ACK);check_ack(results[0][1],OP,99)
        return [Result.unpack(b) for k,b in results if k is Type.RESULT]
    def test_actual_provider_private_native_prompts_and_one_original(self):
        rows=self.login()+[(Type.FETCH,b""),(Type.COUNT,b""),(Type.COUNT,b""),
            (Type.VALIDATE,b""),(Type.FETCH,b""),(Type.FETCH,b""),(Type.CLOSE,b"")]
        results,calls,stage,sessions=self.run_bridge(rows,full_range=True)
        self.assertEqual([p for k,p in results if k is Type.PROMPT],[b"\x01",b"\x02"])
        r=self.decode(results)
        self.assertEqual([x.phase for x in r],[Phase.AUTHENTICATED,Phase.WRONG_ORDER,Phase.COUNT,
            Phase.WRONG_ORDER,Phase.SELECTED,Phase.VERIFIED,Phase.WRONG_ORDER,Phase.CLOSE_ACCEPTED])
        self.assertEqual(r[2].count,42);self.assertEqual(r[5].verified,REF.size)
        self.assertEqual(r[-1].state,State.CLOSED);self.assertEqual(len(calls),11);self.assertEqual(stage,[True])
        regular=[s for method,path,s in sessions if not(method=="GET" and path=="/B/synthetic")]
        sterile=[s for method,path,s in sessions if method=="GET" and path=="/B/synthetic"]
        self.assertEqual(len({id(s) for s in regular}),1);self.assertEqual(len(sterile),1);self.assertIsNot(regular[0],sterile[0])
        self.assertIsNone(regular[0].service.password_filter)
        self.assertEqual(regular[0].service.session_data,{})
        self.assertEqual(len(regular[0].cookies),0)
        with self.assertRaises(Refused):regular[0].service.password_provider()
    def test_native_cancel_at_login_no_http(self):
        results,calls,stage,_=self.run_bridge([(Type.HELLO,G.pack()),(Type.SIGN_IN,b""),(Type.CANCEL,b"")])
        self.assertEqual([p for k,p in results if k is Type.PROMPT],[b"\x01"])
        r=self.decode(results);self.assertEqual(r[-1].state,State.CANCELLED)
        self.assertEqual(calls,[]);self.assertEqual(stage,[])
    def test_native_cancel_at_code_no_metadata(self):
        results,calls,stage,_=self.run_bridge(self.login()[:-1]+[(Type.CANCEL,b"")])
        self.assertEqual([p for k,p in results if k is Type.PROMPT],[b"\x01",b"\x02"])
        self.assertEqual(self.decode(results)[-1].state,State.CANCELLED)
        self.assertEqual(len(calls),4);self.assertEqual(stage,[])
    def test_native_scope_mismatch_refuses_fetch_with_precise_phase(self):
        rows=self.login()+[(Type.COUNT,b""),(Type.VALIDATE,b""),(Type.FETCH,b""),(Type.CLOSE,b"")]
        results,calls,stage,_=self.run_bridge(rows,mismatch=True)
        r=self.decode(results)
        self.assertEqual(r[2].phase,Phase.DETAIL_RANK0_NAME)
        self.assertEqual(r[3].phase,Phase.BLOCKED);self.assertEqual(len(calls),10);self.assertEqual(stage,[])
    def test_native_old_provider_limits_no_truncation(self):
        rows=[(Type.HELLO,G.pack()),(Type.SIGN_IN,b""),
            (Type.LOGIN_SECRET,login_secret("a"*255,"synthetic-only"))]
        results,calls,stage,_=self.run_bridge(rows)
        self.assertEqual(self.decode(results)[-1].state,State.FAILED)
        self.assertEqual(calls,[]);self.assertEqual(stage,[])
    def test_native_gate_default_refuses_before_prompt_or_pipe_read(self):
        def bad(n):raise AssertionError("pipe accessed")
        with self.assertRaises(Refused):run_reviewed_native_child(Channel(bad,bad,parent=False),99,OUT)
        self.assertEqual(main(["--reviewed-native-child","1","2",str(OUT)]),1)
    def test_exact_native_package_source_manifest(self):
        from native_provider_bridge_package import verify_bridge_sources,prepare_disabled_runtime
        m=verify_bridge_sources()
        self.assertEqual(len(m["children"]),15);self.assertEqual(len(m["build_sources"]),4)
        self.assertIn("provider_ipc_child.py",m["children"])
        with self.assertRaises(Refused):prepare_disabled_runtime(ROOT/"wrong"/"runtime")
    def test_no_forbidden_events(self):
        self.assertEqual(tuple(denied),baseline)
if __name__=="__main__":unittest.main()