"""V4 actual pinned mocked authentication + typed page skip/fetch/stage/commit."""
import base64,hashlib,io,json,pathlib,struct,tempfile,unittest,logging,sys
from urllib.parse import urlsplit
from unittest.mock import patch
from requests import Session,Response
from requests.structures import CaseInsensitiveDict
from multi_original_wire_v4 import Channel,Type,Grant,fixture_child,Result,Phase,Status
from worker_ipc import login_secret,ProtocolError
from test_multi_original_iteration import pair,page
from offline_lab import Refused
from multi_original_iteration import Checkpoint
denied=[]
def audit(event,args):
    if event in {"socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system"}:
        denied.append(event);raise PermissionError("offline V4 guard")
sys.addaudithook(audit)
DATA=b"\x00\x00\x00\x14ftypheic\x00\x00\x00\x00mif1synthetic-v4"
def answer(req,status,obj,extra=None,media=False):
    data=obj if media else json.dumps(obj).encode()
    r=Response();r.status_code=status;r.url=req.url;r.request=req
    r.headers=CaseInsensitiveDict({"Content-Type":"image/heic" if media else "application/json","Content-Length":str(len(data)),**(extra or {})});r.raw=io.BytesIO(data);return r

class Tests(unittest.TestCase):
    def run_case(self,zero=False,bad_media=False,wrong_commit=False,multiple=False,large=False,stop_after_first=False,resume_cp=None,expect_resume=True,cdn_status=200):
        logging.disable(100)
        media=DATA+(b'x'*(17*1024*1024) if large else b'')
        with tempfile.TemporaryDirectory() as tmp:
            stage=pathlib.Path(tmp);incoming=bytearray();outgoing=[];tickets=[];acks=[];proofs=[];results=[];calls=[];setup=[0];meta=[0];index=[0];expected=[0];final=[0];sessions=[];checkpoints=[];resume_results=[]
            parent=Channel(lambda _:b"",incoming.extend,parent=True)
            parent.send(Type.HELLO,Grant(b"x"*32,7,b"k"*32).pack());parent.send(Type.SIGN_IN)
            def next_decision():
                if index[0]>=len(tickets):return
                ticket=tickets[index[0]];token=ticket[:32]
                if index[0] in (0,2):parent.send(Type.SKIP,token+hashlib.sha256(b"synthetic already saved").digest())
                else:parent.send(Type.FETCH,token)
            # Decode each emitted child frame structurally with exact sequence.
            queue=bytearray()
            def parent_read(n):
                b=bytes(queue[:n]);del queue[:n];return b
            parser=Channel(parent_read,lambda _:None,parent=True)
            def write(data):
                outgoing.append(data);queue.extend(data);k,p=parser.recv()
                if k is Type.PROMPT:
                    parent.send(Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")) if p==b"\1" else parent.send(Type.CODE_SECRET,"123456".encode("utf-16-le"))
                elif k is Type.RESULT:
                    result=Result.unpack(p);results.append(result)
                    if result.phase is Phase.AUTHENTICATED:parent.send(Type.SOURCE)
                elif k is Type.SOURCE_RESULT:
                    self.assertEqual(struct.unpack("<Q",p[-8:])[0],0 if zero else (3 if multiple else 2));parent.send(Type.RESUME,resume_cp) if resume_cp is not None else parent.send(Type.PAGE)
                elif k is Type.RESUME_RESULT:
                    status,_,rank=struct.unpack("<B3sI",p);resume_results.append((status,rank));parent.send(Type.PAGE)
                elif k is Type.PAGE_HEADER:
                    rank,rows,n,fin,_=struct.unpack("<IHHB3s",p);self.assertEqual((rank,rows,n,fin),((2,1,1,2) if multiple and rank else (0,0 if zero else 2,0 if zero else 2,1 if multiple else 2)));expected[0]=len(tickets)+n;final[0]=fin
                    if not n:parent.send(Type.CLOSE)
                elif k is Type.TICKET:
                    tickets.append(p)
                    if len(tickets)==expected[0]:next_decision()
                elif k is Type.CHECKPOINT:
                    cp=Checkpoint.unpack(p);checkpoints.append(p);self.assertEqual(cp.count,3 if multiple else 2)
                    if stop_after_first or final[0]!=1:parent.send(Type.CLOSE)
                    else:parent.send(Type.PAGE)
                elif k is Type.MEDIA_UNAVAILABLE:
                    self.assertEqual(p,tickets[index[0]][:32])
                    parent.send(Type.DEFER,p+bytes([3,0,0,0]))
                elif k is Type.PROOF:
                    token,size,sha,urlgrant=struct.unpack("<32sQ32s32s",p);proofs.append(p)
                    self.assertEqual(token,tickets[index[0]][:32]);self.assertEqual(urlgrant,tickets[index[0]][128:160]);self.assertEqual(size,len(media))
                    f=stage/"one-original.stage"
                    with f.open("rb") as fp:self.assertEqual(hashlib.file_digest(fp,"sha256").digest(),sha)
                    self.assertEqual(sha,hashlib.sha256(media).digest());f.unlink()
                    parent.send(Type.COMMIT,token+(b"z"*32 if wrong_commit else sha))
                elif k is Type.RECEIPT_ACK:
                    self.assertEqual(p[:32],tickets[index[0]][:32]);acks.append(p[32]);index[0]+=1;next_decision()
            def read(n):
                b=bytes(incoming[:min(n,7)]);del incoming[:len(b)];return b
            def send(session,req,**kwargs):
                u=urlsplit(req.url);path=u.path;calls.append((req.method,path));sessions.append(session)
                self.assertTrue(kwargs["verify"]);self.assertFalse(kwargs["allow_redirects"]);self.assertEqual(kwargs["proxies"],{})
                if path.endswith("/signin/init"):return answer(req,200,{"salt":base64.b64encode(b"fake-salt").decode(),"b":base64.b64encode((2).to_bytes(256,"big")).decode(),"c":"fixture","iteration":10,"protocol":"s2k"})
                if path.endswith("/signin/complete"):return answer(req,409,{},{"X-Apple-Session-Token":"synthetic-only","X-Apple-ID-Account-Country":"US"})
                if path.endswith("/accountLogin"):
                    setup[0]+=1;after=setup[0]==2
                    return answer(req,200,{"dsInfo":{"dsid":"123456789","hsaVersion":2,"hasICloudQualifyingDevice":True},"hsaChallengeRequired":not after,"hsaTrustedBrowser":after,"webservices":{"ckdatabasews":{"url":"https://p123-ckdatabasews.icloud.com"}}})
                if path.endswith("/verify/trusteddevice/securitycode") or path.endswith("/2sv/trust"):return answer(req,200,{})
                if path.endswith("/internal/records/query/batch"):return answer(req,200,{"batch":[{"records":[{"fields":{"itemCount":{"value":0 if zero else (3 if multiple else 2)}}}]}]})
                if path.endswith("/records/query"):
                    meta[0]+=1;body=json.loads(req.body)
                    if meta[0]==1:return answer(req,200,{"records":[{"fields":{"state":{"value":"FINISHED"}}}]})
                    self.assertEqual(body["resultsLimit"],16);rank=body["query"]["filterBy"][0]["fieldValue"]["value"];a,m=pair("a");b,n=pair("b")
                    for master in (m,n):master["fields"]["resOriginalRes"]["value"]["size"]=len(media)
                    obj=(page(*pair("b"),*pair("c")) if rank==1 else page(*pair("c"))) if multiple and rank else page(a,m,b,n)
                    for record in obj["records"]:
                        if record["recordType"]=="CPLMaster":record["fields"]["resOriginalRes"]["value"]["size"]=len(media)
                    return answer(req,200,obj)
                if u.hostname=="cvws.icloud-content.com":
                    self.assertFalse(session.cookies);self.assertFalse(session.trust_env);self.assertEqual(set(k.lower() for k in req.headers),{"range","accept-encoding"})
                    return answer(req,cdn_status,b"x"*len(media) if bad_media else media,media=True)
                raise AssertionError("unexpected request")
            child=Channel(read,write,parent=False)
            with patch("metadata_login_child.LIVE_METADATA_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch("metadata_login_child.local_secret",side_effect=AssertionError("console forbidden")),patch.object(Session,"send",autospec=True,side_effect=send):
                if wrong_commit:
                    with self.assertRaises(ProtocolError):fixture_child(child,77,stage)
                else:fixture_child(child,77,stage)
            self.assertEqual(denied,[])
            wire=b"".join(outgoing)
            for private in (b"synthetic-only",b"123456789",b"asset-a",b"IMG_0001.HEIC",b"icloud-content"):self.assertNotIn(private,wire)
            self.assertEqual(list(stage.iterdir()),[])
            self.assertEqual(len({id(s) for call,s in zip(calls,sessions) if call[1]!="/B/synthetic"}),1)
            if zero:self.assertEqual(acks,[]);self.assertEqual(len(calls),9);self.assertEqual(results[-1].phase,Phase.CLOSE_ACCEPTED)
            elif cdn_status in (403,404,410):
                self.assertEqual(acks,[1,2,1]);self.assertEqual(proofs,[])
                self.assertEqual(results[-1].phase,Phase.CLOSE_ACCEPTED)
                self.assertEqual(len(checkpoints),2)
            elif bad_media or cdn_status!=200:self.assertEqual(acks,[1]);self.assertEqual(proofs,[]);self.assertEqual(results[-1].status,Status.UNAVAILABLE)
            elif wrong_commit:self.assertEqual(acks,[1]);self.assertEqual(len(proofs),1)
            else:self.assertEqual(acks,[1] if resume_cp and expect_resume else ([1,3,1] if multiple and not stop_after_first else [1,3]));self.assertEqual(len(proofs),0 if resume_cp and expect_resume else 1);self.assertEqual(results[-1].phase,Phase.CLOSE_ACCEPTED)
            if resume_cp:self.assertEqual(resume_results,[(1,2)] if expect_resume else [(2,0)])
            return checkpoints
    def test_cdn_object_refusal_advances_only_after_explicit_defer(self):
        for code in (403,404,410,429,503):
            with self.subTest(code=code):self.run_case(multiple=True,cdn_status=code)
    def test_actual_v4_skip_fetch_commit(self):self.run_case()
    def test_actual_large_wire_stream(self):self.run_case(large=True)
    def test_actual_resume_across_sessions(self):
        first=self.run_case(multiple=True,stop_after_first=True);self.assertEqual(Checkpoint.unpack(first[-1]).rank,2)
        second=self.run_case(multiple=True,resume_cp=first[-1]);self.assertEqual(Checkpoint.unpack(second[-1]).rank,3)
    def test_actual_torn_resume_restarts(self):
        first=self.run_case(multiple=True,stop_after_first=True);bad=bytearray(first[-1]);bad[-1]^=1
        second=self.run_case(multiple=True,resume_cp=bytes(bad),expect_resume=False);self.assertEqual(Checkpoint.unpack(second[-1]).rank,3)
    def test_actual_two_pages(self):self.run_case(multiple=True)
    def test_zero_no_media(self):self.run_case(zero=True)
    def test_bad_media_no_ack(self):self.run_case(bad_media=True)
    def test_wrong_commit_no_ack(self):self.run_case(wrong_commit=True)
if __name__=="__main__":unittest.main()
