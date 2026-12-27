"""Separate offline rendition transport. No network client or production wire."""
from dataclasses import dataclass,field
import hashlib,hmac,secrets,tempfile,time
from offline_lab import Refused
from rendition_candidate import Candidate,Tier,fixture_candidates
from multi_original_iteration import _mac,STAGING_LIMIT
from one_original import STILL,val,exact_cdn
from multi_original_stream import _headers,_signature,MAX_CHUNK

LIVE_RENDITION_TRANSPORT=False
MAX_SECONDS=60
MAX_FIXTURE_CHUNKS=4096

@dataclass(frozen=True)
class Grant:
    operation:bytes=field(repr=False)
    epoch:int
    token:bytes=field(repr=False)
    candidate:Candidate=field(repr=False)

@dataclass(frozen=True)
class Receipt:
    candidate:Candidate=field(repr=False)
    size:int
    sha256:bytes=field(repr=False)
    @property
    def original_pending(self):return True

@dataclass(frozen=True)
class FixtureResponse:
    url:str=field(repr=False)
    status_code:int
    headers:dict=field(repr=False)
    chunks:tuple=field(repr=False)
    is_redirect:bool=False

class FixtureTransport:
    # All credentials/network omitted. Uses only internally staged synthetic
    # fixture data; callers cannot provide arbitrary path/URL to a GET method.
    def __init__(self,it,req,response,operation,epoch,*,clock=time.monotonic):
        if LIVE_RENDITION_TRANSPORT or type(operation) is not bytes or len(operation)!=32 or not any(operation) or type(epoch) is not int or not 0<epoch<2**64:
            raise Refused("rendition transport grant")
        self._it=it;self._req=req;self._operation=operation;self._epoch=epoch
        self._clock=clock;self._deadline=clock()+MAX_SECONDS
        self._closed=False;self._offers={};self._staged=None;self._remaining=32*1024*1024
        # Snapshot exact validated immutable URL and candidate from the same
        # page; no reuse of original tickets or their receipts.
        for c in fixture_candidates(it,req,response):
            asset=next(r for r in response["records"] if r["recordType"]=="CPLAsset" and _mac(it._key,"asset-v1",it.scope.account,it.scope.zone,r["recordName"])==c.asset)
            master=next(r for r in response["records"] if r["recordType"]=="CPLMaster" and r["recordName"]==val(asset["fields"],"masterRef")["recordName"])
            p="resJPEGMed" if c.tier is Tier.MEDIUM else "resJPEGThumb"
            f=next(r["fields"] for r in (asset,master) if p+"Res" in r["fields"])
            url=exact_cdn(val(f,p+"Res")["downloadURL"])
            g=Grant(operation,epoch,secrets.token_bytes(32),c);self._offers[g.token]=(g,url)
    def _current(self,cancelled):
        if self._closed or self._it._pending is not self._req or self._it._failed or cancelled() or self._clock()>=self._deadline:
            raise Refused("stale rendition page")
    def grants(self):
        self._current(lambda:False)
        return tuple(g for g,_ in self._offers.values())
    def stage(self,grant,response,*,cancelled=lambda:False):
        self._current(cancelled)
        if self._staged is not None or type(grant) is not Grant or type(response) is not FixtureResponse or type(grant.token) is not bytes:
            raise Refused("rendition stage state")
        expected=self._offers.pop(grant.token,None)
        if expected is None or expected[0] is not grant or grant.operation!=self._operation or grant.epoch!=self._epoch:
            raise Refused("rendition grant mismatch")
        c=grant.candidate
        if c.size>self._remaining:raise Refused("rendition session budget")
        self._remaining-=c.size
        # Strict exact endpoint + no redirect + exact size, MIME and range.
        if response.url!=expected[1] or exact_cdn(response.url)!=expected[1]:
            raise Refused("rendition target mismatch")
        _headers(response,c)
        mime=response.headers.get("Content-Type","").split(";")[0].lower()
        if mime not in STILL[c.uti]:raise Refused("rendition MIME")
        if type(response.chunks) is not tuple or len(response.chunks)>MAX_FIXTURE_CHUNKS:raise Refused("rendition chunks")
        f=tempfile.TemporaryFile(mode="w+b");sha=hashlib.sha256();n=0;prefix=b"";suffix=b""
        try:
            for chunk in response.chunks:
                self._current(cancelled)
                if type(chunk) is not bytes or not 0<len(chunk)<=MAX_CHUNK or n+len(chunk)>c.size:
                    raise Refused("rendition byte bounds")
                if f.write(chunk)!=len(chunk):raise Refused("rendition write")
                sha.update(chunk);n+=len(chunk);prefix=(prefix+chunk)[:4096];suffix=(suffix+chunk)[-16:]
            if n!=c.size or not _signature(prefix,suffix,c):raise Refused("rendition integrity")
            self._current(cancelled);f.flush();f.seek(0)
            self._staged=(grant,f,n,sha.digest())
        except BaseException:
            f.close();raise
    def verify(self,grant,*,cancelled=lambda:False,_fixture_export=None):
        """Independent read of retained synthetic handle; no archive publish."""
        self._current(cancelled)
        if self._staged is None or self._staged[0] is not grant:raise Refused("rendition proof mismatch")
        _,f,n,child_sha=self._staged
        self._staged=None
        try:
            f.seek(0);actual=hashlib.sha256();length=0
            while (b:=f.read(MAX_CHUNK)):
                self._current(cancelled)
                length+=len(b)
                if length>n:raise Refused("rendition retained size")
                actual.update(b)
            if length!=n or not hmac.compare_digest(actual.digest(),child_sha):raise Refused("rendition retained digest")
            receipt=Receipt(grant.candidate,n,actual.digest())
            if _fixture_export is not None:
                f.seek(0);_fixture_export(receipt,f)
            return receipt
        finally:f.close()
    def close(self):
        self._closed=True;self._offers.clear()
        if self._staged is not None:
            self._staged[1].close();self._staged=None
    def __enter__(self):return self
    def __exit__(self,*_):self.close()
