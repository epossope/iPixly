"""Actual pinned PyiCloudService fresh restore constructor, all HTTP mocked."""
import io,json,logging,os,sys,unittest
from unittest.mock import patch
from urllib.parse import urlsplit
from http.cookiejar import Cookie
import remembered_session_candidate as s
from pyicloud_ipd.base import PyiCloudService
from requests import Session,Response
from requests.structures import CaseInsensitiveDict
from prepared_gate import PreparedGate
from multi_original_iteration import Scope

logging.disable(100)
# No external actions after reviewed modules import.
denied=[]
def audit(event,args):
    if event in ("socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system","os.mkdir","os.remove","os.rename","os.rmdir"):
        denied.append(event);raise PermissionError("offline fixture")
    if event=="open":
        path,mode,flags=args
        if flags&(os.O_WRONLY|os.O_RDWR|os.O_CREAT|os.O_TRUNC|os.O_APPEND):
            denied.append("write");raise PermissionError("offline fixture")
sys.addaudithook(audit)
NOW=1800000000
KEY=b"k"*32
ENTROPY=b"e"*32

def response(req,code,data,headers=None):
    raw=json.dumps(data).encode("ascii")
    r=Response();r.status_code=code;r.url=req.url;r.request=req
    r.headers=CaseInsensitiveDict({"Content-Type":"application/json","Content-Length":str(len(raw)),**(headers or {})})
    r.raw=io.BytesIO(raw);return r

def account(dsid="123456789",trusted=True):
    return {"dsInfo":{"dsid":dsid,"hsaVersion":2,"hasICloudQualifyingDevice":True},
        "hsaTrustedBrowser":trusted,"hsaChallengeRequired":not trusted,
        "webservices":{"ckdatabasews":{"url":"https://p123-ckdatabasews.icloud.com"}}}

def cookie(name,value,*,expiry=NOW+90000,domain=s.DOMAIN,secure=True,discard=False,rest=None):
    return Cookie(0,name,value,None,False,domain,True,True,"/",True,secure,expiry,discard,None,None,{"HttpOnly":None} if rest is None else rest,False)

class Tests(unittest.TestCase):
    def original(self):
        with patch.object(PyiCloudService,"authenticate",autospec=True):
            svc=PyiCloudService("com","fixture@example.invalid",lambda:None,client_id="auth-11111111-1111-1111-1111-111111111111",verify=True,with_family=False,memory_only=True,prepared_gate=PreparedGate())
        svc.data=account();svc.params["dsid"]="123456789";svc._webservices=svc.data["webservices"]
        svc.session_data.update(client_id=svc.client_id,session_token="fixture-header-token",trust_token="excluded-trust-value",scnt="excluded-scnt")
        for i,name in enumerate(s.NAMES,1):svc.session.cookies.set_cookie(cookie(name,"fixture-cookie-"+str(i)))
        svc.session.cookies.set_cookie(cookie("UNKNOWN_COOKIE","excluded-unknown-value"))
        svc.session.cookies.set_cookie(cookie("X-APPLE-WEBAUTH-LOGIN","excluded-session-value",expiry=None,discard=True))
        self.addCleanup(s._close,svc)
        return svc,s._scope(svc,KEY,PyiCloudService)
    def fake(self,calls,*,wrong=False,untrusted=False,invalid=False,rotate=False,rotate_continuous=False,metadata_fail=False):
        def send(session,req,**kw):
            p=urlsplit(req.url);calls.append(p.path)
            self.assertTrue(kw["verify"]);self.assertFalse(kw["allow_redirects"]);self.assertEqual(kw["proxies"],{})
            cookies=req.headers.get("Cookie","")
            for excluded in ("excluded-unknown-value","excluded-session-value","excluded-trust-value","excluded-scnt"):
                self.assertNotIn(excluded,cookies)
            if p.path.endswith("/validate"):
                self.assertEqual(req.body,"null")
                self.assertEqual(set(x.split("=")[0].strip() for x in cookies.split(";")),set(s.NAMES))
                if invalid:return response(req,401,{"reason":"fixture expired"})
                headers={"X-Apple-Session-Token":"fixture-rotated-"+str(sum(p.endswith("/validate") for p in calls))} if rotate_continuous else ({"X-Apple-Session-Token":"fixture-rotated"} if rotate else {})
                return response(req,200,account("123456788" if wrong else "123456789",not untrusted),headers)
            if p.path.endswith("/records/query"):
                return response(req,200,{"records":[{"fields":{"state":{"value":"FINISHED"}}}]})
            if p.path.endswith("/internal/records/query/batch"):
                if metadata_fail:return response(req,503,{})
                return response(req,200,{"batch":[{"records":[{"fields":{"itemCount":{"value":42}}}]}]})
            self.fail("unexpected route")
        return send
    def test_extended_grant_is_proved_before_seal_and_cannot_replay_a_challenge(self):
        original,scope=self.original()
        original.session_data.update(account_country="deu",trust_token="fixture-extended")
        # These are discarded cookie values in the cookie-free setup grant.
        # The old extractor rejected them before making its independent request.
        original.session.cookies.set_cookie(cookie(s.NAMES[0],"discarded-cookie-"+("x"*3500)))
        calls=[];mode=["ok"];metadata=self.fake(calls)
        def send(session,req,**kw):
            if not req.url.endswith("/accountLogin"):
                return metadata(session,req,**kw)
            calls.append("/accountLogin")
            self.assertEqual(req.url,"https://setup.icloud.com/setup/ws/1/accountLogin")
            self.assertEqual(json.loads(req.body),dict(accountCountryCode="DEU",dsWebAuthToken="fixture-header-token",
                extended_login=True,trustToken="fixture-extended"))
            self.assertNotIn("Cookie",req.headers)
            self.assertEqual((kw["verify"],kw["allow_redirects"],kw["proxies"]),(True,False,{}))
            for name in s.NAMES:session.cookies.set_cookie(cookie(name,"new-session-cookie",expiry=NOW+120000))
            body=account("123456788" if mode[0]=="different" else "123456789",mode[0] not in ("challenge","unconfirmed"))
            if mode[0]=="unconfirmed":body["hsaChallengeRequired"]=False
            return response(req,503 if mode[0]=="busy" else 200,body)
        with patch.object(Session,"send",autospec=True,side_effect=send),patch.object(s,"LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True):
            result,expiry,cipher=s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW)
            self.assertEqual((result,expiry),(s.Status.SAVED,NOW+90000))
            self.assertEqual([x.split("/")[-1] for x in calls],["accountLogin","query","batch"])
            m=s._open(cipher,ENTROPY,scope,NOW+1)
            try:
                self.assertIsInstance(s._parse(m,scope,NOW+1)[2],s.ExtendedGrant)
                self.assertEqual(s._parse(m,scope,NOW+1)[2].country,"DEU")
                self.assertEqual(s.HEADER.unpack_from(m.data)[1],s.EXTENDED_ALPHA3)
                for excluded in (b"fixture-cookie",b"new-session-cookie",b"excluded",b"fixture@example"):
                    self.assertNotIn(excluded,m.data)
            finally:m.clear()
            for case,status in (("ok",s.Status.SAVED),("challenge",s.Status.REAUTH_REQUIRED),
                                ("unconfirmed",s.Status.UNAVAILABLE),("busy",s.Status.UNAVAILABLE),("different",s.Status.UNAVAILABLE)):
                calls.clear();mode[0]=case
                result,client,gate=s.restore_local_candidate(cipher,KEY,scope,ENTROPY,owner_authorized=True,now=NOW+2,expected_expiry=expiry)
                self.assertEqual((case,result,calls),(case,status,["/accountLogin"]))
                if result==s.Status.SAVED:s._close(client)
                else:self.assertIsNone(client)
            for case,reason in (("challenge",s.SaveReason.SETUP_CHALLENGE),("unconfirmed",s.SaveReason.SETUP_UNTRUSTED)):
                mode[0]=case;calls.clear();reasons=[]
                self.assertEqual(s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW,diagnose=reasons.append)[1:],(0,b""))
                self.assertEqual((reasons,calls),([reason],["/accountLogin"]))
            calls.clear()
            self.assertNotEqual(s.restore_local_candidate(cipher,KEY,scope,ENTROPY,owner_authorized=True,now=expiry)[0],s.Status.SAVED)
            self.assertFalse(calls)

    def test_extended_token_bound_and_discarded_cookie_values(self):
        original,scope=self.original()
        original.session_data.update(account_country="gb",trust_token="t"*3000,session_token="v"*5000)
        original.session.cookies.set_cookie(cookie(s.NAMES[0],"x"*3500))
        material=s._extract(original,KEY,scope,NOW,base=PyiCloudService)
        try:
            client,token,grant=s._parse(material,scope,NOW)
            self.assertEqual(len(token),5000)
            self.assertEqual(grant.country,"GB")
            self.assertEqual(s.HEADER.unpack_from(material.data)[1],s.EXTENDED)
            self.assertNotIn(b"x"*3500,material.data)
        finally:material.clear()
        original.session_data["session_token"]="v"*8193
        with self.assertRaises(s.CandidateRefused):
            s._extract(original,KEY,scope,NOW,base=PyiCloudService)
        original.session_data.update(account_country="",trust_token="",session_token="token")
        with self.assertRaises(s.CandidateRefused):
            s._extract(original,KEY,scope,NOW,base=PyiCloudService)

    def test_scope_failure_categories_refuse_before_network_or_seal(self):
        cases=(
            ("version",1,s.SaveReason.COOKIE_PROFILE),
            ("domain",".fixture.invalid",s.SaveReason.COOKIE_DOMAIN),
            ("path","/other",s.SaveReason.COOKIE_PATH),
            ("secure",False,s.SaveReason.COOKIE_TRANSPORT),
            ("discard",True,s.SaveReason.COOKIE_DISCARD),
            ("expires",None,s.SaveReason.COOKIE_EXPIRY_TYPE),
            ("expires",NOW+300,s.SaveReason.COOKIE_EXPIRY_RANGE),
        )
        for field,value,reason in cases:
            with self.subTest(field=field,reason=reason):
                original,scope=self.original()
                selected=next(c for c in original.session.cookies if c.name==s.NAMES[0])
                setattr(selected,field,value)
                reasons=[]
                with patch.object(s,"LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch.object(Session,"send",autospec=True) as request,patch.object(s,"_seal") as seal:
                    result=s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW,diagnose=reasons.append)
                    self.assertEqual(result,(s.Status.REFUSED,0,b""))
                    self.assertEqual(reasons,[reason])
                    request.assert_not_called();seal.assert_not_called()
        original,scope=self.original()
        original.session_data.update(account_country="invalid",trust_token="fixture-extended")
        reasons=[]
        with patch.object(s,"LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True),patch.object(Session,"send",autospec=True) as request,patch.object(s,"_seal") as seal:
            self.assertEqual(s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW,diagnose=reasons.append),(s.Status.REFUSED,0,b""))
            self.assertEqual(reasons,[s.SaveReason.GRANT_COUNTRY])
            request.assert_not_called();seal.assert_not_called()

    def test_actual_pinned_validate_and_exact_scope_then_opaque_dpapi(self):
        original,scope=self.original();calls=[]
        with patch.object(Session,"send",autospec=True,side_effect=self.fake(calls)):
            material=s._validate_reduced(original,KEY,scope,NOW)
            try:
                cipher=s._seal(material,ENTROPY)
                self.assertNotIn(b"fixture-cookie",cipher)
                restored=s._open(cipher,ENTROPY,scope,NOW+1)
                try:
                    fresh,gate,_=s._fresh_service(restored,KEY,scope,NOW+1)
                    try:self.assertTrue(gate._scope_ok)
                    finally:s._close(fresh)
                finally:restored.clear()
            finally:material.clear()
        self.assertEqual([p.rsplit("/",1)[-1] for p in calls],["validate","query","batch","validate"])
        self.assertEqual(denied,[])
    def test_wrong_scope_untrusted_expired_or_rotated_never_seal(self):
        for case in ("wrong","untrusted","invalid","rotate_continuous","metadata_fail"):
            original,scope=self.original();calls=[]
            with patch.object(Session,"send",autospec=True,side_effect=self.fake(calls,**{case:True})),patch.object(s,"_seal") as seal,patch.object(s,"LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True):
                status,expiry,cipher=s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW)
                expected={"wrong":s.Status.REFUSED,"untrusted":s.Status.REAUTH_REQUIRED,"invalid":s.Status.REAUTH_REQUIRED,
                          "rotate_continuous":s.Status.REFUSED,"metadata_fail":s.Status.UNAVAILABLE}[case]
                self.assertEqual(status,expected,case);self.assertEqual((expiry,cipher),(0,b""));seal.assert_not_called()
                self.assertEqual(sum(p.endswith("/validate") for p in calls),2 if case=="rotate_continuous" else 1)
        self.assertEqual(denied,[])
    def test_rotated_profile_and_provider_expiry_above_30_days(self):
        original,scope=self.original();calls=[]
        expiries=[NOW+90*86400,NOW+100*86400,NOW+120*86400]
        for i,name in enumerate(s.NAMES,1):original.session.cookies.set_cookie(cookie(name,"fixture-cookie-"+str(i),expiry=expiries[i-1]))
        with patch.object(Session,"send",autospec=True,side_effect=self.fake(calls,rotate=True)):
            material=s._validate_reduced(original,KEY,scope,NOW)
            try:
                self.assertEqual(material.expires,min(expiries))
                self.assertEqual(sum(p.endswith("/validate") for p in calls),2)
                self.assertEqual(s._parse(material,scope,NOW+31*86400)[1],"fixture-rotated")
            finally:material.clear()
    def test_http_parser_quoted_cookie_renewal_keeps_earliest_expiry(self):
        from email.message import Message
        from urllib.request import Request
        from types import SimpleNamespace
        original,scope=self.original()
        old=int(s.time.time())
        def receive(service,seconds):
            msg=Message()
            for name in s.NAMES:
                msg.add_header("Set-Cookie",f'{name}="v=1:synthetic"; Domain=icloud.com; Path=/; Max-Age={seconds}; Secure; httponly; samesite=none')
            service.session.cookies.extract_cookies(SimpleNamespace(info=lambda:msg),Request("https://setup.icloud.com/"))
        receive(original,7200)
        expiry=min(c.expires for c in original.session.cookies if c.name in s.NAMES)
        calls=[];send=self.fake(calls)
        def renew(session,req,**kw):
            reply=send(session,req,**kw)
            if req.url.endswith("/validate"):
                self.assertIn('="v=1:synthetic"',req.headers["Cookie"])
                receive(session.service,7300)
            return reply
        with patch.object(Session,"send",autospec=True,side_effect=renew):
            material=s._validate_reduced(original,KEY,scope,old)
            try:self.assertEqual(material.expires,expiry)
            finally:material.clear()
        self.assertEqual(len(calls),3)
        for value in ('""','"unbalanced','abc"',r'"a\b"','"x,y"','"x;y"','a"b','"a b"'):
            with self.assertRaises(s.CandidateRefused):s._field(value,2048,cookie=True)
    def test_closed_diagnostics_and_protection_failure_not_reauth(self):
        with patch.object(s,"LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True):
            for rest,reason in (({"unknown":None},s.SaveReason.FLAGS),({"HttpOnly":None,"httponly":None},s.SaveReason.FLAGS)):
                original,scope=self.original();reasons=[]
                original.session.cookies.set_cookie(cookie(s.NAMES[0],"synthetic",rest=rest))
                status,*_=s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW,diagnose=reasons.append)
                self.assertEqual((status,reasons),(s.Status.REFUSED,[reason]))
            with patch.object(s,"_dpapi",side_effect=s.CandidateUnavailable("synthetic")):
                self.assertEqual(s.restore_local_candidate(b'x',KEY,scope,ENTROPY,owner_authorized=True,now=NOW)[0],s.Status.UNAVAILABLE)
    def test_missing_expired_unsupported_cookie_no_http_and_default_off(self):
        for replacement in (cookie(s.NAMES[0],"fixture",expiry=None,discard=True),cookie(s.NAMES[0],"fixture",secure=False),cookie(s.NAMES[0],"fixture",rest={"Unknown":"value"})):
            original,scope=self.original();original.session.cookies.set_cookie(replacement)
            with patch.object(Session,"send") as send,patch.object(s,"LIVE_REMEMBERED_LOCAL_ENABLED",True),patch("inert_container_child.token_is_container",return_value=True):
                status,*_=s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW)
                self.assertEqual(status,s.Status.REFUSED);send.assert_not_called()
        original,scope=self.original()
        with patch.object(Session,"send") as send:
            status,*_=s.save_local_candidate(original,KEY,scope,ENTROPY,owner_authorized=True,now=NOW)
            self.assertEqual(status,s.Status.REFUSED);send.assert_not_called()

if __name__=="__main__":unittest.main(verbosity=2)
