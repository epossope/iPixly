"""Local-only remembered Apple session candidate, default OFF.

Only same authenticated in-memory client; strict reduction followed by fresh
pinned upstream passwordless validation and exact V4 source proof. No browser,
full jar, password, generic credentials or live activation in tests.
"""
from dataclasses import dataclass,field
from enum import IntEnum
from http.cookiejar import Cookie
import ctypes as c
from ctypes import wintypes as w
import hmac,hashlib,json,logging,struct,time,uuid
from offline_lab import Refused
from prepared_gate import PreparedGate, endpoint, body_bytes, SETUP, S
from metadata_probe import primary_count_plan,fetch_count
from multi_original_iteration import Iteration,Scope

LIVE_REMEMBERED_LOCAL_ENABLED=False
MAGIC=b"IPXSMT02"
ENVELOPE=b"IPXSME01"
PROFILE=1
EXTENDED=2
EXTENDED_ALPHA3=3
EXTENDED_PROFILES=(EXTENDED,EXTENDED_ALPHA3)
# Pinned service's own completed extended-login grant. No cookie values,
# password, SRP fields, session ID or verification code in this profile.
GRANT=struct.Struct("<2sHQQQ")
GRANT_ALPHA3=struct.Struct("<3sHQQQ")
MAX_PLAIN=12*1024
MAX_CIPHER=16*1024
MAX_GRANT_FIELD=8192 # same bounded header limit as earlier native session parser
MAX_UTC=4102444800
# Only three previously observed persistent iCloud-domain public labels.
# This is an experimental reduction, NOT proven necessary/sufficient until
# fresh real validation succeeds. Session-only and unknown values excluded.
NAMES=("X-APPLE-WEBAUTH-TOKEN","X-APPLE-WEBAUTH-USER","X-APPLE-WEBAUTH-PCS-Sharing")
DOMAIN=".icloud.com"
PATH="/"
SAMESITE=("","Lax","Strict","None")
HEADER=struct.Struct("<8sBQQ96sHHB")
COOKIE=struct.Struct("<BQBBH") # id,expiry,flags,samesite,length
class Status(IntEnum):
    SAVED=1
    REFUSED=2
    REAUTH_REQUIRED=3
    UNAVAILABLE=4
class SaveReason(IntEnum):
    # Closed numeric vocabulary. No cookie metadata, values or error strings
    # cross the private pipe, including for an unexpected upstream exception.
    NONE=0
    ISOLATION=1
    CLIENT=2
    PROFILE=3
    MISSING=4
    SCOPE=5
    FLAGS=6
    OCTETS=7
    VALIDATE=8
    REJECTED=9
    CHALLENGE=10
    DIFFERENT_SOURCE=11
    INDEX=12
    ROTATION=13
    PROTECTION=14
    OTHER=15
    # 16..18 are reserved for native inspection, storage and readback.
    VALIDATE_UNTRUSTED=19
    VALIDATE_CHALLENGE=20
    SETUP_UNTRUSTED=21
    SETUP_CHALLENGE=22
    SETUP=23
    COOKIE_PROFILE=24
    COOKIE_DOMAIN=25
    COOKIE_PATH=26
    COOKIE_TRANSPORT=27
    COOKIE_DISCARD=28
    COOKIE_EXPIRY_TYPE=29
    COOKIE_EXPIRY_RANGE=30
    GRANT_COUNTRY=31
    GRANT_LIMITS=32
class CandidateRefused(Refused):pass
class Reauthentication(Refused):pass
class CandidateUnavailable(Refused):pass

def _word(v):
    if type(v) is not bytes or len(v)!=32 or not any(v):raise CandidateRefused("native scope")
    return v
def _scope_bytes(scope):
    if type(scope) is not Scope:raise CandidateRefused("source scope")
    try:raw=bytes.fromhex(scope.account)+bytes.fromhex(scope.library)+bytes.fromhex(scope.zone)
    except ValueError:raise CandidateRefused("source scope") from None
    if len(raw)!=96 or any(not any(raw[i:i+32]) for i in (0,32,64)):
        raise CandidateRefused("source scope")
    return raw
def _client(value):
    if type(value) is not str or not value.startswith("auth-"):raise CandidateRefused("client id")
    try:p=uuid.UUID(value[5:])
    except (ValueError,AttributeError):raise CandidateRefused("client id") from None
    if p.int==0 or str(p)!=value[5:]:raise CandidateRefused("client id")
    return value.encode("ascii")
def _field(value,maxlen,cookie=False):
    if type(value) is not str or not value.isascii() or not 1<=len(value)<=maxlen or any(not 33<=ord(x)<=126 for x in value):
        raise CandidateRefused("material field")
    if cookie:
        # CookieJar retains enclosing DQUOTEs from Set-Cookie. RFC 6265
        # permits a single pair around cookie-octets. Preserve the exact
        # wire representation; never unescape or accept separators.
        inner=value[1:-1] if value.startswith('"') and value.endswith('"') else value
        if not inner or any(x in inner for x in '",;\\'):raise CandidateRefused("cookie octets")
    return value.encode("ascii")
def _now(now):
    if type(now) is not int or not 946684800<=now<4102444800:raise CandidateRefused("clock")
    return now
def _trusted(service,base,restored_type=None):
    if type(service) not in ((base,restored_type) if restored_type is not None else (base,)):
        raise CandidateRefused("same client type")
    from requests.cookies import RequestsCookieJar
    s=service.session
    if (service.memory_only is not True or service.password_filter is not None or
        service.response_observer is not None or service.with_family is not False or
        s.service is not service or s.trust_env is not False or s.verify is not True or
        type(service.prepared_gate) not in (PreparedGate,RestoreGate) or
        service.domain!="com" or service.HOME_ENDPOINT!="https://www.icloud.com" or
        service.SETUP_ENDPOINT!="https://setup.icloud.com/setup/ws/1" or
        type(s.cookies) is not RequestsCookieJar or
        logging.root.manager.disable<=logging.CRITICAL):
        raise CandidateRefused("same client isolation")
    if service.data.get("hsaChallengeRequired") is True:
        raise Reauthentication("owner reauthentication")
    if service.data.get("hsaTrustedBrowser") is False:
        # Missing confirmation alone does not revoke an earlier grant.
        raise CandidateUnavailable("trust not confirmed")
    if service.is_trusted_session is not True or service.requires_2fa or service.requires_2sa:
        raise CandidateUnavailable("incomplete trust response")
    info=service.data.get("dsInfo")
    if type(info) is not dict or service.data.get("hsaChallengeRequired",False) is not False:
        raise CandidateUnavailable("incomplete trust response")
    return info["dsid"]
def _scope(service,key,base,restored_type=None):
    dsid=_trusted(service,base,restored_type)
    root=service._get_webservice_url("ckdatabasews")
    return Iteration(service_root=root,params=service.params,authenticated_dsid=dsid,binding_key=_word(key),count=0).scope
def _cookie_fields(cookie,now,*,include_value=True):
    # Same exact refusal policy, but separate fixed diagnostic categories.
    # No provider values, names or dates cross the worker boundary.
    if type(cookie) is not Cookie or cookie.name not in NAMES or cookie.version!=0:
        raise CandidateRefused("cookie profile")
    if cookie.domain!=DOMAIN or cookie.domain_specified is not True or type(cookie.domain_initial_dot) is not bool:
        raise CandidateRefused("cookie domain")
    if cookie.path!=PATH or type(cookie.path_specified) is not bool:
        raise CandidateRefused("cookie path")
    if cookie.secure is not True or cookie.port is not None or cookie.port_specified is not False:
        raise CandidateRefused("cookie transport")
    if cookie.discard is not False:
        raise CandidateRefused("cookie discard")
    if type(cookie.expires) is not int:
        raise CandidateRefused("cookie expiry type")
    if not now+300<cookie.expires<MAX_UTC:
        raise CandidateRefused("cookie expiry range")
    attrs=cookie._rest
    if type(attrs) is not dict or any(type(k) is not str or not k.isascii() for k in attrs):
        raise CandidateRefused("cookie flags")
    # http.cookiejar keeps original extension attribute spelling. Attribute
    # names and SameSite keywords are ASCII case-insensitive, values are not.
    rest={k.lower():v for k,v in attrs.items()}
    if len(rest)!=len(attrs) or set(rest)-{"httponly","samesite"}:
        raise CandidateRefused("cookie flags")
    if "httponly" in rest and rest["httponly"] is not None:
        raise CandidateRefused("cookie flags")
    same=rest.get("samesite","")
    if type(same) is not str or not same.isascii() or same.capitalize() not in SAMESITE or ("samesite" in rest and not same):
        raise CandidateRefused("cookie flags")
    same=same.capitalize()
    flags=int(cookie.domain_initial_dot)|(int(cookie.path_specified)<<1)|(int("httponly" in rest)<<2)
    # The extended setup grant never stores or replays cookie values. Its
    # provenance and expiry are checked, but do not reject the grant based
    # on the size or representation of unrelated discarded cookie octets.
    value=b""
    if include_value:
        try:value=_field(cookie.value,2048,cookie=True)
        except CandidateRefused:raise CandidateRefused("cookie octets") from None
    return cookie.expires,flags,SAMESITE.index(same),value
@dataclass
class Material:
    data:bytearray=field(repr=False)
    expires:int
    def clear(self):
        for i in range(len(self.data)):self.data[i]=0

@dataclass(frozen=True,repr=False)
class ExtendedGrant:
    country:str
    trust:str
    limits:tuple

def _extended(country,trust,limits,now):
    if (type(country) is not str or len(country) not in (2,3) or not country.isascii() or not country.isalpha()):
        raise CandidateRefused("grant country")
    if len(limits)!=3 or any(type(x) is not int or not now<x<MAX_UTC for x in limits):
        raise CandidateRefused("grant limits")
    _field(trust,MAX_GRANT_FIELD)
    return ExtendedGrant(country.upper(),trust,limits)

def _extract(service,key,expected,now,*,base,restored_type=None):
    now=_now(now);scope=_scope(service,key,base,restored_type)
    if not hmac.compare_digest(_scope_bytes(scope),_scope_bytes(expected)):
        raise CandidateRefused("source mismatch")
    sd=service.session_data
    if type(sd) is not dict:raise CandidateRefused("session fields")
    client=_client(sd.get("client_id"))
    if sd.get("client_id")!=service.client_id or service.params.get("clientId")!=service.client_id:
        raise CandidateRefused("client mismatch")
    # Select the single app-issued restoration path before touching cookie
    # values; the extended path is independently validated by accountLogin
    # and exact source/count proof before any bytes are sealed.
    prior=getattr(service,"_grant_limits",None)
    extended=(prior is not None if restored_type is not None else
              bool(sd.get("trust_token") and sd.get("account_country")))
    token=_field(sd.get("session_token"),MAX_GRANT_FIELD if extended else 4096)
    selected={};seen=0
    for cookie in service.session.cookies:
        seen+=1
        if seen>64:raise CandidateRefused("cookie budget")
        # Unknown and not selected names' values are never read.
        name=cookie.name
        if name not in NAMES:continue
        if name in selected:raise CandidateRefused("duplicate cookie")
        selected[name]=_cookie_fields(cookie,now,include_value=not extended)
    if set(selected)!=set(NAMES):raise CandidateRefused("required cookie missing")
    limits=tuple(selected[n][0] for n in NAMES)
    # Pick exactly one mode before any independent request. No alternate
    # attempt after a challenge, a refusal or a transport error. Never
    # promote an old restored cookie profile to an extended credential.
    if extended:
        if prior is not None:
            limits=tuple(min(x,y) for x,y in zip(limits,prior,strict=True))
        grant=_extended(sd.get("account_country"),sd.get("trust_token"),limits,now)
        expires=min(limits)
        trust=grant.trust.encode("ascii")
        # The upstream account-country header uses alpha-3 as well as legacy
        # alpha-2. Preserve every letter; never guess or map account region.
        # Distinct encrypted profile preserves the old reader's fixed format.
        profile,layout=(EXTENDED_ALPHA3,GRANT_ALPHA3) if len(grant.country)==3 else (EXTENDED,GRANT)
        out=bytearray(HEADER.pack(MAGIC,profile,now,expires,_scope_bytes(expected),len(client),len(token),0))
        out.extend(client);out.extend(token)
        out.extend(layout.pack(grant.country.encode("ascii"),len(trust),*limits));out.extend(trust)
        if len(out)>MAX_PLAIN:raise CandidateRefused("material budget")
        return Material(out,expires)
    expires=min(limits)
    out=bytearray(HEADER.pack(MAGIC,PROFILE,now,expires,_scope_bytes(expected),len(client),len(token),len(NAMES)))
    out.extend(client);out.extend(token)
    for i,name in enumerate(NAMES,1):
        expiry,flags,same,value=selected[name]
        out.extend(COOKIE.pack(i,expiry,flags,same,len(value)));out.extend(value)
    if len(out)>MAX_PLAIN:raise CandidateRefused("material budget")
    return Material(out,expires)

def _parse(material,expected,now):
    now=_now(now)
    if type(material) is not Material or not HEADER.size<=len(material.data)<=MAX_PLAIN:
        raise CandidateRefused("material shape")
    v=memoryview(material.data);off=0
    def take(n):
        nonlocal off
        if not 0<=n<=len(v)-off:raise CandidateRefused("material truncated")
        p=v[off:off+n];off+=n;return p
    magic,profile,issued,expires,scope,cl,tl,count=HEADER.unpack(take(HEADER.size))
    if (magic!=MAGIC or (profile,count) not in ((PROFILE,len(NAMES)),(EXTENDED,0),(EXTENDED_ALPHA3,0)) or expires!=material.expires or
        not 946684800<=issued<=now<expires<MAX_UTC or
        not hmac.compare_digest(scope,_scope_bytes(expected))):
        raise CandidateRefused("material expired or mismatched")
    try:
        client=take(cl).tobytes().decode("ascii");token=take(tl).tobytes().decode("ascii")
        _client(client);_field(token,MAX_GRANT_FIELD if profile in EXTENDED_PROFILES else 4096)
        if profile in EXTENDED_PROFILES:
            layout=GRANT_ALPHA3 if profile==EXTENDED_ALPHA3 else GRANT
            country,n,*limits=layout.unpack(take(layout.size))
            if not country.isalpha() or country.upper()!=country:raise CandidateRefused("grant country")
            trust=take(n).tobytes().decode("ascii")
            if off!=len(v) or min(limits)!=expires:raise CandidateRefused("grant limits")
            return client,token,_extended(country.decode("ascii"),trust,tuple(limits),now)
        cookies=[]
        for i,name in enumerate(NAMES,1):
            rule,expiry,flags,same,n=COOKIE.unpack(take(COOKIE.size))
            value=take(n).tobytes().decode("ascii");_field(value,2048,cookie=True)
            if rule!=i or flags>7 or same>=len(SAMESITE) or not expires<=expiry<=4102444800:
                raise CandidateRefused("cookie record")
            rest={}
            if flags&4:rest["HttpOnly"]=None
            if same:rest["SameSite"]=SAMESITE[same]
            cookies.append(Cookie(0,name,value,None,False,DOMAIN,True,bool(flags&1),PATH,bool(flags&2),True,expiry,False,None,None,rest,False))
    except UnicodeError:raise CandidateRefused("material encoding") from None
    if off!=len(v):raise CandidateRefused("material trailing")
    if min(x.expires for x in cookies)!=expires:raise CandidateRefused("expiry disagreement")
    return client,token,cookies

class RestoreGate(PreparedGate):
    """One preselected setup request. No SRP, resend, trust or fallback."""
    def __init__(self,body_digest=None):
        super().__init__(adp=False);self._validation_used=False;self._scope_ok=False
        self._body_digest=body_digest
    def authorize_prepared(self,req,kwargs):
        if self._mode=="auth":
            if self._validation_used:raise CandidateRefused("restore consumed")
            self._validation_used=True
            p=endpoint(req.url)
            if self._body_digest is not None:
                if (req.url!="https://"+SETUP+S+"/accountLogin" or req.method!="POST"
                        or any(k.lower() in ("cookie","authorization") for k in req.headers)
                        or not hmac.compare_digest(hashlib.sha256(body_bytes(req)).digest(),self._body_digest)):
                    raise CandidateRefused("restore grant request")
                self._body_digest=None
            else:
                if (req.method,p.hostname,p.path,p.query)!=("POST",SETUP,S+"/validate","") or body_bytes(req)!=b"null":
                    raise CandidateRefused("restore nonvalidate")
                hdr={k.lower():v for k,v in req.headers.items()}
                if (hdr.get("origin"),hdr.get("referer"))!=("https://www.icloud.com","https://www.icloud.com/"):
                    raise CandidateRefused("restore origin")
        return super().authorize_prepared(req,kwargs)
    def bound(self,response):
        # Exact signed-in setup transport only. Do not let upstream turn arbitrary
        # HTTP/API outages into "password missing or session expired".
        response=super().bound(response)
        if self._mode=="auth" and self._validation_used:
            code=response.status_code
            if code!=200:
                response.close()
                if code==401:raise Reauthentication("saved session rejected")
                raise CandidateUnavailable("validation temporarily unavailable")
        return response
    def metadata_only(self,grants,*,trusted_host):
        if not self._scope_ok:raise CandidateRefused("restore scope not confirmed")
        return super().metadata_only(grants,trusted_host=trusted_host)

def _close(service):
    if service is not None and getattr(service,"session",None) is not None:
        service.session.cookies.clear();service.session_data.clear();service.session.close()

def _fresh_service(material,key,expected,now):
    """Seed exact in-memory client before its first actual authenticate().
    No saved login name or password. Use the provider's normal extended
    setup for a verified grant, or validate an existing cookie profile.
    """
    from pyicloud_ipd.base import PyiCloudService
    if logging.root.manager.disable<=logging.CRITICAL:raise CandidateRefused("quiet logging required")
    client,token,cookies=_parse(material,expected,now)
    if type(cookies) is ExtendedGrant:
        # Pin the exact JSON generated by the reviewed upstream helper.
        digest=hashlib.sha256(json.dumps({"accountCountryCode":cookies.country,
            "dsWebAuthToken":token,"extended_login":True,"trustToken":cookies.trust}).encode("ascii")).digest()
        gate=RestoreGate(digest)
    else:
        gate=RestoreGate()
    # Only the temporary holder is captured by the subclass. Clear it before
    # invoking upstream; the caller's Material is wiped separately. Immutable
    # Python string copies cannot be guaranteed zeroized.
    holder=[token,cookies]
    class RestoredService(PyiCloudService):
        def __init__(self):
            try:
                super().__init__("com","remembered-session",lambda:None,client_id=client,verify=True,with_family=False,memory_only=True,prepared_gate=gate)
            except BaseException:
                _close(self);raise
        def authenticate(self,force_refresh=False):
            if force_refresh or getattr(self,"_restore_used",False) or len(holder)!=2:
                raise Reauthentication("restore consumed")
            self._restore_used=True
            if self.session_data!={"client_id":client} or self.session.cookies:
                raise CandidateRefused("fresh memory client required")
            seeded_token,seeded_cookies=holder;holder.clear()
            self.session_data["session_token"]=seeded_token
            if type(seeded_cookies) is ExtendedGrant:
                self._grant_limits=seeded_cookies.limits
                self.session_data.update(account_country=seeded_cookies.country,trust_token=seeded_cookies.trust)
                # Same pinned setup call as after the owner's trusted 2FA.
                # No new trust request or password callback on this path.
                super()._authenticate_with_token()
                _trusted(self,PyiCloudService,type(self))
                self.params.update({"dsid":self.data["dsInfo"]["dsid"]})
                self._webservices=self.data["webservices"]
                return
            for cookie in seeded_cookies:self.session.cookies.set_cookie(cookie)
            del seeded_token,seeded_cookies,cookie
            return super().authenticate(force_refresh=False)
        def _validate_token(self):
            # Upstream authenticate suppresses every APIResponseException
            # and then tries its password provider. Preserve only exact
            # authenticated provider code; no raw error text escapes.
            from pyicloud_ipd.exceptions import PyiCloudAPIResponseException
            try:return super()._validate_token()
            except PyiCloudAPIResponseException as error:
                if error.code=="AUTHENTICATION_FAILED":
                    raise Reauthentication("saved session rejected") from None
                raise CandidateUnavailable("validation unavailable") from None
    service=None
    try:
        service=RestoredService()
        got=_scope(service,key,PyiCloudService,RestoredService)
        if not hmac.compare_digest(_scope_bytes(got),_scope_bytes(expected)):
            raise CandidateRefused("source mismatch")
        gate._scope_ok=True
        return service,gate,RestoredService
    except BaseException as error:
        _close(service)
        from pyicloud_ipd.exceptions import PyiCloudFailedLoginException
        if isinstance(error,PyiCloudFailedLoginException):
            # Unknown upstream failed login is not an expiry proof. The
            # exact auth rejections are classified at the setup gate above.
            raise CandidateUnavailable("validation unavailable") from None
        raise
    finally:holder.clear()


def _same_session(before,after,expected,now):
    """A new Max-Age can change the absolute expiration on every response.
    Keep the already proven input and its earlier clock only if every other
    field matches and the provider did not shorten any of the lifetimes.
    """
    if hmac.compare_digest(before.data,after.data):return True
    a,t,old=_parse(before,expected,now)
    b,u,new=_parse(after,expected,now)
    if isinstance(old,ExtendedGrant) or isinstance(new,ExtendedGrant):
        return (type(old) is type(new) is ExtendedGrant and a==b and hmac.compare_digest(t,u)
                and old.country==new.country and hmac.compare_digest(old.trust,new.trust)
                and old.limits==new.limits)
    return (a==b and hmac.compare_digest(t,u) and all(
        x.expires<=y.expires and x.domain_initial_dot==y.domain_initial_dot
        and x.path_specified==y.path_specified and x._rest==y._rest
        and hmac.compare_digest(x.value,y.value) for x,y in zip(old,new,strict=True)))

def _validate_reduced(original,key,expected,now,*,restored_type=None,step=lambda _:None):
    from pyicloud_ipd.base import PyiCloudService
    # Only a service minted by the exact successful passwordless restore path
    # can renew. No arbitrary subclass/credentials or full cookie jar.
    if restored_type is not None and (type(original) is not restored_type or restored_type.__bases__!=(PyiCloudService,) or
        type(original.prepared_gate) is not RestoreGate or not original.prepared_gate._scope_ok or
        getattr(original,"_restore_used",False) is not True):
        raise CandidateRefused("restored client type")
    step(SaveReason.PROFILE)
    material=_extract(original,key,expected,now,base=PyiCloudService,restored_type=restored_type)
    try:
        # One bounded revalidation of a genuinely rotated reduced profile,
        # never store guessed material or loop on continual token rotation.
        for attempt in range(2):
            fresh=None;check=None
            try:
                step(SaveReason.SETUP if HEADER.unpack_from(material.data)[1] in EXTENDED_PROFILES else SaveReason.VALIDATE)
                fresh,gate,kind=_fresh_service(material,key,expected,now)
                dsid=_trusted(fresh,PyiCloudService,kind)
                step(SaveReason.INDEX)
                plan=primary_count_plan(fresh._get_webservice_url("ckdatabasews"),fresh.params,authenticated_dsid=dsid)
                fetch_count(fresh.session,gate,plan)
                step(SaveReason.ROTATION)
                check=_extract(fresh,key,expected,now,base=PyiCloudService,restored_type=kind)
                if _same_session(material,check,expected,now):
                    return material
                if attempt==1:raise CandidateRefused("material rotated repeatedly")
                material.clear();material=check;check=None
            finally:
                if check is not None:check.clear()
                _close(fresh)
        raise CandidateRefused("material validation budget")
    except BaseException:
        material.clear();raise

class _Blob(c.Structure):_fields_=[("len",w.DWORD),("data",c.POINTER(c.c_ubyte))]
def _dpapi(data,entropy,*,protect):
    _word(entropy)
    lim=MAX_PLAIN+44 if protect else MAX_CIPHER
    if not 0<len(data)<=lim:raise CandidateRefused("DPAPI bounds")
    db=(c.c_ubyte*len(data)).from_buffer_copy(data);eb=(c.c_ubyte*32).from_buffer_copy(entropy)
    i=_Blob(len(data),db);e=_Blob(32,eb);o=_Blob()
    a=c.WinDLL("crypt32",use_last_error=True);k=c.WinDLL("kernel32",use_last_error=True)
    a.CryptProtectData.argtypes=[c.POINTER(_Blob),w.LPCWSTR,c.POINTER(_Blob),c.c_void_p,c.c_void_p,w.DWORD,c.POINTER(_Blob)];a.CryptProtectData.restype=w.BOOL
    a.CryptUnprotectData.argtypes=[c.POINTER(_Blob),c.c_void_p,c.POINTER(_Blob),c.c_void_p,c.c_void_p,w.DWORD,c.POINTER(_Blob)];a.CryptUnprotectData.restype=w.BOOL
    k.LocalFree.argtypes=[c.c_void_p];k.LocalFree.restype=c.c_void_p
    try:
        fn=a.CryptProtectData if protect else a.CryptUnprotectData
        if not fn(c.byref(i),None,c.byref(e),None,None,1,c.byref(o)):
            raise CandidateUnavailable("DPAPI unavailable")
        if not o.data or not 0<o.len<=(MAX_CIPHER if protect else MAX_PLAIN+44):
            raise CandidateRefused("DPAPI bounds")
        return c.string_at(o.data,o.len) if protect else bytearray((c.c_ubyte*o.len).from_address(c.addressof(o.data.contents)))
    finally:
        c.memset(db,0,len(db));c.memset(eb,0,32)
        if o.data:
            if not protect:c.memset(o.data,0,o.len)
            k.LocalFree(o.data)
def _seal(material,entropy):
    plain=bytearray(ENVELOPE+_word(entropy)+struct.pack("<I",len(material.data)));plain.extend(material.data)
    try:return _dpapi(plain,entropy,protect=True)
    finally:
        for i in range(len(plain)):plain[i]=0
def _open(cipher,entropy,expected,now):
    if type(cipher) is not bytes or not 0<len(cipher)<=MAX_CIPHER:raise CandidateRefused("ciphertext bounds")
    plain=_dpapi(cipher,entropy,protect=False)
    material=None
    try:
        if len(plain)<44+HEADER.size or plain[:8]!=ENVELOPE or not hmac.compare_digest(plain[8:40],_word(entropy)) or struct.unpack("<I",plain[40:44])[0]!=len(plain)-44:
            raise CandidateRefused("ciphertext material scope")
        raw=bytearray(plain[44:]);expires=HEADER.unpack_from(raw)[3];material=Material(raw,expires)
        _parse(material,expected,now)
        return material
    except BaseException:
        if material is not None:material.clear()
        raise
    finally:
        for i in range(len(plain)):plain[i]=0

def save_local_candidate(original,key,expected,entropy,*,owner_authorized,now=None,restored_type=None,diagnose=lambda _:None):
    """Only the scoped native worker may call, following authenticated SOURCE.
    Return status, expiry, opaque ciphertext only. No text/raw material.
    """
    from inert_container_child import token_is_container
    if not LIVE_REMEMBERED_LOCAL_ENABLED or owner_authorized is not True or not token_is_container():
        diagnose(SaveReason.ISOLATION)
        return Status.REFUSED,0,b""
    material=None;stage=SaveReason.OTHER
    def step(reason):
        nonlocal stage
        stage=reason
    try:
        material=_validate_reduced(original,key,expected,_now(int(time.time()) if now is None else now),restored_type=restored_type,step=step)
        step(SaveReason.PROTECTION)
        return Status.SAVED,material.expires,_seal(material,entropy)
    except (Reauthentication,CandidateRefused) as error:
        challenge={SaveReason.VALIDATE:SaveReason.VALIDATE_CHALLENGE,SaveReason.SETUP:SaveReason.SETUP_CHALLENGE}.get(stage,SaveReason.CHALLENGE)
        reason={"same client type":SaveReason.CLIENT,"same client isolation":SaveReason.ISOLATION,
            "client id":SaveReason.CLIENT,"client mismatch":SaveReason.CLIENT,
            "required cookie missing":SaveReason.MISSING,"duplicate cookie":SaveReason.MISSING,
            "cookie profile":SaveReason.COOKIE_PROFILE,"cookie domain":SaveReason.COOKIE_DOMAIN,
            "cookie path":SaveReason.COOKIE_PATH,"cookie transport":SaveReason.COOKIE_TRANSPORT,
            "cookie discard":SaveReason.COOKIE_DISCARD,"cookie expiry type":SaveReason.COOKIE_EXPIRY_TYPE,
            "cookie expiry range":SaveReason.COOKIE_EXPIRY_RANGE,"cookie flags":SaveReason.FLAGS,
            "cookie octets":SaveReason.OCTETS,"material field":SaveReason.OCTETS,
            "grant country":SaveReason.GRANT_COUNTRY,"grant limits":SaveReason.GRANT_LIMITS,"session fields":SaveReason.CLIENT,"saved session rejected":SaveReason.REJECTED,
            "owner reauthentication":challenge,"source mismatch":SaveReason.DIFFERENT_SOURCE}.get(str(error),stage)
        diagnose(reason)
        return (Status.REAUTH_REQUIRED if isinstance(error,Reauthentication) else Status.REFUSED),0,b""
    except CandidateUnavailable as error:
        unconfirmed={SaveReason.VALIDATE:SaveReason.VALIDATE_UNTRUSTED,SaveReason.SETUP:SaveReason.SETUP_UNTRUSTED}.get(stage,SaveReason.CHALLENGE)
        diagnose(unconfirmed if str(error)=="trust not confirmed" else stage)
        return Status.UNAVAILABLE,0,b""
    except BaseException:
        diagnose(stage)
        return Status.UNAVAILABLE,0,b""
    finally:
        if material is not None:material.clear()

def restore_local_candidate(cipher,key,expected,entropy,*,owner_authorized,now=None,expected_expiry=None):
    """Restore fresh scoped service only; existing V4 broker MUST independently
    perform exact primary metadata/count proof before any resource. No
    password fallback or reauth prompt in this function.
    """
    from inert_container_child import token_is_container
    if not LIVE_REMEMBERED_LOCAL_ENABLED or owner_authorized is not True or not token_is_container():
        return Status.REFUSED,None,None
    material=None
    try:
        clock=_now(int(time.time()) if now is None else now)
        try:
            material=_open(cipher,entropy,expected,clock)
            if expected_expiry is not None and (type(expected_expiry) is not int or expected_expiry!=material.expires):raise CandidateRefused("ciphertext expiry mismatch")
        except CandidateRefused:
            # A local shape/DPAPI failure does not revoke a provider session.
            return Status.UNAVAILABLE,None,None
        service,gate,_=_fresh_service(material,key,expected,clock)
        return Status.SAVED,service,gate
    except Reauthentication:return Status.REAUTH_REQUIRED,None,None
    except CandidateRefused:return Status.UNAVAILABLE,None,None
    except BaseException:return Status.UNAVAILABLE,None,None
    finally:
        if material is not None:material.clear()
