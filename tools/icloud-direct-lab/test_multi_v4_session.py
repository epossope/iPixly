"""Actual pinned mocked owner sign-in + V4 ciphertext save/restore wire."""
import base64,hashlib,io,json,logging,pathlib,struct,sys,tempfile,time,unittest
from urllib.parse import urlsplit
from unittest.mock import patch
from http.cookiejar import Cookie
from requests import Session,Response
from requests.structures import CaseInsensitiveDict
import remembered_session_candidate as remembered
from multi_original_wire_v4 import Channel,Type,Grant,fixture_child,Result,Phase,ProtocolError,SESSION_CHUNK
from worker_ipc import login_secret
KEY=b"k"*32;ENTROPY=b"e"*32
def reply(req,status,obj,extra=None):
    raw=json.dumps(obj).encode();r=Response();r.status_code=status;r.url=req.url;r.request=req
    r.headers=CaseInsensitiveDict({"Content-Type":"application/json","Content-Length":str(len(raw)),**(extra or {})});r.raw=io.BytesIO(raw);return r
def account(dsid="123456789",trusted=True):
    return {"dsInfo":{"dsid":dsid,"hsaVersion":2,"hasICloudQualifyingDevice":True},"hsaTrustedBrowser":trusted,"hsaChallengeRequired":not trusted,"webservices":{"ckdatabasews":{"url":"https://p123-ckdatabasews.icloud.com"}}}
def cookie(name,i):
    return Cookie(0,name,"fixture-cookie-"+str(i)+"x"*1500,None,False,".icloud.com",True,True,"/",True,True,int(time.time())+90000,False,None,None,{"HttpOnly":None},False)
denied=[]
def audit(event,args):
    if event in {"socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system"}:
        denied.append(event);raise PermissionError("synthetic network guard")
sys.addaudithook(audit)
class Tests(unittest.TestCase):
    def run_wire(self,restore=None,*,rotate=False,rotate_continuous=False,bad_restore=False,restore_http=None,wrong_scope=False,bad_digest=False,wrong_expiry=False,early=True,abort_after_save=False,renew=False):
        logging.disable(100);calls=[];setup=[0];validations=[0];source=[];saved=[];chunks=[];restore_status=[];prompts=[];proof=[];results=[]
        with tempfile.TemporaryDirectory() as td:
            out=pathlib.Path(td);incoming=bytearray();queue=bytearray();parent=Channel(lambda _:b"",incoming.extend,parent=True)
            parent.send(Type.HELLO,Grant(b"r"*32 if restore else b"s"*32,1,KEY).pack())
            if restore:
                scope,expiry,cipher=restore;expected=scope if not wrong_scope else bytes([scope[0]^1])+scope[1:]
                sha=hashlib.sha256(cipher).digest()
                if bad_digest:sha=b"z"*32
                parent.send(Type.RESTORE_BEGIN,expected+ENTROPY+struct.pack("<IQ32s",len(cipher),expiry+1 if wrong_expiry else expiry,sha))
                count=(len(cipher)+SESSION_CHUNK-1)//SESSION_CHUNK
                for i in range(count):parent.send(Type.RESTORE_CHUNK,struct.pack("<HH",i,count)+cipher[i*SESSION_CHUNK:(i+1)*SESSION_CHUNK])
            else:parent.send(Type.SIGN_IN)
            def readbuf(n):b=bytes(queue[:n]);del queue[:n];return b
            parser=Channel(readbuf,lambda _:None,parent=True)
            def write(raw):
                queue.extend(raw);k,p=parser.recv()
                if k is Type.PROMPT:
                    prompts.append(p);parent.send(Type.LOGIN_SECRET,login_secret("synthetic@example.invalid","synthetic-only")) if p==b"\1" else parent.send(Type.CODE_SECRET,"123456".encode("utf-16-le"))
                elif k is Type.RESULT:
                    result=Result.unpack(p);results.append(result.phase)
                    if result.phase is Phase.AUTHENTICATED:parent.send(Type.SOURCE)
                elif k is Type.RESTORE_RESULT:
                    restore_status.append(p[0])
                    if p[0]==1:parent.send(Type.SOURCE)
                elif k is Type.SOURCE_RESULT:
                    source.append(p[:96]);self.assertEqual(struct.unpack("<Q",p[96:])[0],0)
                    if early and (not restore or renew):parent.send(Type.SAVE_SESSION,ENTROPY)
                    else:parent.send(Type.PAGE)
                elif k is Type.PAGE_HEADER:
                    self.assertEqual(struct.unpack("<IHHB3s",p),(0,0,0,2,b"\0"*3))
                    if early or restore:parent.send(Type.CLOSE)
                    else:parent.send(Type.SAVE_SESSION,ENTROPY)
                elif k is Type.SAVE_RESULT:
                    status,n,expiry,sha=struct.unpack("<B3xIQ32s",p);saved.append((status,n,expiry,sha))
                    if status!=1:parent.send(Type.PAGE if early else Type.CLOSE)
                elif k is Type.SESSION_CHUNK:
                    i,n=struct.unpack("<HH",p[:4]);self.assertEqual(i,len(chunks));chunks.append(p[4:])
                    if len(chunks)==n:parent.send(Type.CANCEL if abort_after_save else (Type.PAGE if early else Type.CLOSE))
            def read(n):b=bytes(incoming[:min(n,13)]);del incoming[:len(b)];return b
            def send(session,req,**kwargs):
                p=urlsplit(req.url);path=p.path;calls.append(path)
                self.assertTrue(kwargs["verify"]);self.assertFalse(kwargs["allow_redirects"]);self.assertEqual(kwargs["proxies"],{})
                if path.endswith("/signin/init"):return reply(req,200,{"salt":base64.b64encode(b"fake-salt").decode(),"b":base64.b64encode((2).to_bytes(256,"big")).decode(),"c":"fixture","iteration":10,"protocol":"s2k"})
                if path.endswith("/signin/complete"):return reply(req,409,{},{"X-Apple-Session-Token":"synthetic-only","X-Apple-ID-Account-Country":"US"})
                if path.endswith("/accountLogin"):
                    setup[0]+=1;after=setup[0]==2
                    if after:
                        for i,name in enumerate(remembered.NAMES,1):session.cookies.set_cookie(cookie(name,i))
                        session.cookies.set_cookie(Cookie(0,"UNKNOWN_COOKIE","excluded-unknown",None,False,".icloud.com",True,True,"/",True,True,int(time.time())+90000,False,None,None,{},False))
                    return reply(req,200,account(trusted=after))
                if path.endswith("/verify/trusteddevice/securitycode") or path.endswith("/2sv/trust"):return reply(req,200,{})
                if path.endswith("/validate"):
                    cookies=req.headers.get("Cookie","")
                    self.assertEqual(set(x.split("=")[0].strip() for x in cookies.split(";")),set(remembered.NAMES));self.assertNotIn("excluded-unknown",cookies)
                    if bad_restore:return reply(req,401,{"reason":"fixture expired"})
                    if restore_http:return reply(req,restore_http,{"reason":"temporary fixture outage"})
                    validations[0]+=1
                    headers={"X-Apple-Session-Token":"rotated-fixture-"+str(validations[0])} if rotate_continuous else ({"X-Apple-Session-Token":"rotated-fixture"} if rotate else {})
                    return reply(req,200,account(),headers)
                if path.endswith("/internal/records/query/batch"):return reply(req,200,{"batch":[{"records":[{"fields":{"itemCount":{"value":0}}}]}]})
                if path.endswith("/records/query"):return reply(req,200,{"records":[{"fields":{"state":{"value":"FINISHED"}}}]})
                raise AssertionError("unapproved route")
            child=Channel(read,write,parent=False)
            with patch("metadata_login_child.LIVE_METADATA_ENABLED",True),patch("remembered_session_candidate.LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch("metadata_login_child.local_secret",side_effect=AssertionError("console forbidden")),patch.object(Session,"send",autospec=True,side_effect=send):
                fixture_child(child,99,out)
            self.assertEqual(denied,[])
            if restore:
                self.assertEqual(prompts,[]);self.assertFalse(any("/signin/" in p or p.endswith("/accountLogin") for p in calls))
                if bad_restore or wrong_scope or bad_digest or wrong_expiry or restore_http:
                    self.assertEqual(restore_status,[3 if bad_restore else 4]);self.assertEqual(source,[]);return calls
                self.assertEqual(restore_status,[1]);self.assertEqual(source,[restore[0]]);self.assertEqual(results,[Phase.CLOSE_ACCEPTED])
                if not renew:return calls
            else:
                self.assertEqual(prompts,[b"\1",b"\2"])
                self.assertEqual(results,[Phase.AUTHENTICATED,Phase.CANCELLED if abort_after_save else Phase.CLOSE_ACCEPTED])
            if rotate_continuous:
                self.assertEqual(saved,[(2,0,0,b"\0"*32)]);self.assertEqual(chunks,[]);return None
            self.assertEqual(saved[0][0],1);cipher=b"".join(chunks);self.assertEqual(len(cipher),saved[0][1]);self.assertEqual(hashlib.sha256(cipher).digest(),saved[0][3])
            self.assertGreater(len(chunks),1);self.assertNotIn(b"fixture-cookie",cipher);self.assertNotIn(b"synthetic-only",cipher)
            return source[0],saved[0][2],cipher
    def test_wire_save_restore_and_refusals(self):
        saved=self.run_wire();calls=self.run_wire(saved);self.assertEqual([x.rsplit("/",1)[-1] for x in calls],["validate","query","batch"])
        for flags in ({"bad_restore":True},{"wrong_scope":True},{"bad_digest":True},{"wrong_expiry":True}):self.run_wire(saved,**flags)
    def test_wire_save_survives_cancel_before_first_page_and_renew(self):
        saved=self.run_wire(abort_after_save=True)
        self.assertEqual([x.rsplit("/",1)[-1] for x in self.run_wire(saved)],["validate","query","batch"])
        renewed=self.run_wire(saved,renew=True)
        self.assertEqual(renewed[0],saved[0]);self.assertIsNotNone(self.run_wire(renewed))
    def test_wire_stable_rotation_and_continuous_refused(self):
        self.assertIsNotNone(self.run_wire(rotate=True))
        self.assertIsNone(self.run_wire(rotate_continuous=True))
    def test_wire_temporary_restore_failures_not_auth(self):
        saved=self.run_wire()
        for code in (403,429,500,503):self.run_wire(saved,restore_http=code)
    def test_legacy_terminal_save_compatible(self):self.assertIsNotNone(self.run_wire(early=False))
if __name__=="__main__":unittest.main()
