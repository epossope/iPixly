"""Metadata-only prepared-request gate; no real account launcher."""
from dataclasses import dataclass,field
from urllib.parse import urlsplit,parse_qsl
import hashlib,time
from offline_lab import Refused

AUTH="idmsa.apple.com"
SETUP="setup.icloud.com"
A="/appleauth/auth"
S="/setup/ws/1"
# Exact normal upstream v1.36.2 routes; legacy raw-password /signin and
# /repair/complete deliberately omitted. ADP needs separate explicit consent.
AUTH_ROUTES={
 ("POST",AUTH,A+"/signin/init"),("POST",AUTH,A+"/signin/complete"),
 ("POST",SETUP,S+"/accountLogin"),("POST",SETUP,S+"/validate"),
 ("GET",AUTH,A),("PUT",AUTH,A+"/verify/trusteddevice/securitycode"),
 ("POST",AUTH,A+"/verify/trusteddevice/securitycode"),
 ("GET",AUTH,A+"/2sv/trust"),("PUT",AUTH,A+"/verify/phone"),
 ("POST",AUTH,A+"/verify/phone/securitycode"),
 ("POST",AUTH,A+"/verify/security/key"),
 ("GET",SETUP,S+"/listDevices"),("POST",SETUP,S+"/sendVerificationCode"),
 ("POST",SETUP,S+"/validateVerificationCode"),
}
ADP_ROUTES={
 ("POST",SETUP,S+"/requestWebAccessState"),
 ("POST",SETUP,S+"/enableDeviceConsentForPCS"),
 ("GET",SETUP,S+"/generateSessionIdToken"),
 ("POST",SETUP,S+"/requestPCS"),
}
MAX_BODY=32*1024
MAX_RESPONSE=1024*1024
MAX_AGGREGATE=16*1024*1024
MAX_REQUESTS=64
MAX_SECONDS=300

def body_bytes(request):
    data=request.body
    if data is None:return b""
    if isinstance(data,str):data=data.encode("utf8")
    if not isinstance(data,bytes) or len(data)>MAX_BODY:
        raise Refused("prepared body budget")
    return data

def endpoint(url):
    if not isinstance(url,str) or len(url)>4096 or not url.isascii() or "\\" in url:
        raise Refused("invalid prepared URL")
    p=urlsplit(url)
    try:
        if (p.scheme!="https" or not p.hostname or p.username or p.password or
            p.port not in (None,443) or p.fragment or any(x in p.path.lower() for x in ("%2f","%5c","%2e")) or ".." in p.path.split("/")):
            raise Refused("invalid prepared URL")
    except ValueError:
        raise Refused("invalid prepared URL") from None
    return p

@dataclass(frozen=True)
class MetadataGrant:
    url: str=field(repr=False)
    body_hash: str=field(repr=False)

class PreparedGate:
    """Caller-owned mode change only. No user-supplied URL/host/argument API.
    Not an authentication implementation. Auth mode only normal fixed routes;
    metadata mode exact one-shot grants, never original downloads.
    """
    def __init__(self,*,adp=False,clock=time.monotonic):
        self._adp=adp is True
        self._mode="auth";self._grants=set();self._count=0;self._bytes=0
        self._clock=clock;self._start=clock()

    def metadata_only(self,grants,*,trusted_host):
        if self._mode!="auth":raise Refused("phase cannot reopen authentication")
        keys=set()
        for g in grants:
            p=endpoint(g.url)
            if p.hostname!=trusted_host or not p.path.endswith(("/records/query","/internal/records/query/batch","/records/lookup")):
                raise Refused("unapproved metadata path")
            if len(g.body_hash)!=64 or (g.url,g.body_hash) in keys or len(keys)>=16:
                raise Refused("invalid metadata grant")
            keys.add((g.url,g.body_hash))
        if not keys:raise Refused("empty metadata scope")
        self._grants=keys;self._mode="metadata"

    def authorize_prepared(self,req,kwargs):
        if self._clock()-self._start>=MAX_SECONDS or self._count>=MAX_REQUESTS:
            raise Refused("request deadline or count budget")
        p=endpoint(req.url);method=req.method;data=body_bytes(req)
        for name,value in req.headers.items():
            if name.lower()=="host" and value.lower() not in {p.hostname,p.netloc.lower()}:
                raise Refused("prepared host mismatch")
            if name.lower() in {"proxy-authorization","transfer-encoding"}:
                raise Refused("unsafe prepared header")
        # Requests Session.send kwargs are internal, not an externally provided route.
        if kwargs.get("verify",True) is not True or kwargs.get("proxies") or kwargs.get("cert"):
            raise Refused("unsafe prepared TLS transport")
        if self._mode=="auth":
            key=(method,p.hostname,p.path)
            if key not in AUTH_ROUTES and not(self._adp and key in ADP_ROUTES):
                raise Refused("auth destination not allowlisted")
            params=parse_qsl(p.query,keep_blank_values=True,max_num_fields=8,strict_parsing=True)
            if len(params)!=len({k for k,v in params}):raise Refused("duplicate query key")
            for k,v in params:
                if key==("POST",AUTH,A+"/signin/complete") and k=="isRememberMeEnabled" and v=="true":
                    continue
                if p.hostname!=SETUP or k not in {"clientBuildNumber","clientMasteringNumber","clientId"} or not 1<=len(v)<=128:
                    raise Refused("unexpected auth query")
        else:
            if method!="POST":raise Refused("metadata only")
            key=(req.url,hashlib.sha256(data).hexdigest())
            if key not in self._grants:raise Refused("prepared metadata grant refused")
            self._grants.remove(key)
        self._count+=1
        kwargs["verify"]=True;kwargs["proxies"]={}
        kwargs["allow_redirects"]=False;kwargs["stream"]=True
        # Hard wall timer belongs to native Job Object/controller.
        kwargs["timeout"]=10
        req.headers["Accept-Encoding"]="identity"
        return kwargs

    def bound(self,response):
        try:
            if 300<=response.status_code<400:raise Refused("redirect refused")
            if response.headers.get("Content-Encoding","identity").lower()!="identity":
                raise Refused("compressed response refused")
            if self._mode=="metadata" and (response.status_code!=200 or
                    response.headers.get("Content-Type","").split(";")[0].lower()!="application/json"):
                raise Refused("nonmetadata response")
            cap=min(MAX_RESPONSE,MAX_AGGREGATE-self._bytes)
            length=response.headers.get("Content-Length")
            if length is not None:
                if not length.isascii() or not length.isdecimal() or len(length)>9 or int(length)>cap:
                    raise Refused("response length budget")
            content=bytearray()
            for chunk in response.iter_content(chunk_size=4096):
                if self._clock()-self._start>=MAX_SECONDS or not chunk or len(chunk)>4096 or len(chunk)>cap-len(content):
                    raise Refused("response byte/time budget")
                content.extend(chunk)
                self._bytes+=len(chunk)
            if length is not None and int(length)!=len(content):raise Refused("response length mismatch")
            response._content=bytes(content);response._content_consumed=True
            return response
        except BaseException:
            response.close();raise
