"""Feature-off bounded authenticated PrimarySync resource planner.

No provider requests, credentials, disk writes or live entry here. Trusted native
owner grant and exact prepared POST transport must be supplied separately.
"""
from dataclasses import dataclass,field
from enum import Enum
import hashlib,hmac,json,re,struct
from offline_lab import Refused
from metadata_probe import primary_count_plan,MAX_COUNT
from prepared_gate import MetadataGrant
from one_original import (KEYS,VISIBLE_LIST,STILL,VISIBILITY_FLAGS,false_flag,val,opaque,exact_cdn)

LIVE_MULTI_ORIGINAL=False
MAX_PAGES=4
PAGE_RECORDS=16
MAX_RESOURCES=MAX_PAGES*PAGE_RECORDS*2
MAX_SIZE=32*1024**3
# V3 currently proves transport for ordinary stills only, 16 MiB.
STAGING_LIMIT=16*1024*1024
ALLOWED_KEYS=tuple(dict.fromkeys((*KEYS,"recordChangeTag","resOriginalAltFileType","resOriginalVidComplFileType")))
class Role(Enum):
    STILL="original_still"
    VIDEO="original_video"
    LIVE_MOTION="original_live_motion"
class Decision(Enum):
    FETCH="fetch"
    SAVED="saved"
    DEFER="unsupported_transport"
class State(Enum):
    SCANNED="bounded_scan_complete"
    MORE="more_pages_required"
    UNSTABLE="source_changed"

def _mac(key,*parts):
    raw=json.dumps(parts,separators=(",",":"),ensure_ascii=False).encode("utf8")
    return hmac.new(key,raw,hashlib.sha256).hexdigest()
def _hex(s):return type(s) is str and re.fullmatch(r"[0-9a-f]{64}",s) is not None
def _id(v):
    v=opaque(v)
    if not v.isascii():raise Refused("noncanonical technical identity")
    return v
def capture_utc_ms(fields):
    # Pinned PhotosService assetDate is UNIX milliseconds UTC, not upload
    # date or a local timezone. Absence/malformed values are unknown.
    raw=fields.get("assetDate") if type(fields) is dict else None
    value=raw.get("value") if type(raw) is dict else None
    return value if type(value) is int and -62135596800000<=value<253402300800000 else None
def _dsid(v):
    if type(v) is int:v=str(v)
    if type(v) is not str or not re.fullmatch(r"[1-9][0-9]{0,31}",v):raise Refused("account scope")
    return v

@dataclass(frozen=True)
class Scope:
    account:str=field(repr=False)
    library:str=field(repr=False)
    zone:str=field(repr=False)

@dataclass(frozen=True)
class Resource:
    scope:Scope=field(repr=False)
    asset:str=field(repr=False)
    master:str=field(repr=False)
    generation:str=field(repr=False)
    role:Role
    size:int
    uti:str
    # Private in-memory transport capability; never in ticket, logs or receipt.
    url:str=field(repr=False,compare=False)
    rank:int=field(repr=False)
    capture_utc_ms:int|None=field(default=None,repr=False,compare=False)
    @property
    def key(self):return self.scope,self.asset,self.master,self.role,self.generation,self.size,self.uti

@dataclass(frozen=True)
class Ticket:
    scope:Scope=field(repr=False)
    asset:str=field(repr=False)
    master:str=field(repr=False)
    generation:str=field(repr=False)
    role:Role
    size:int
    uti:str
    capture_utc_ms:int|None=field(default=None,repr=False,compare=False)
    @property
    def key(self):return self.scope,self.asset,self.master,self.role,self.generation,self.size,self.uti

@dataclass(frozen=True)
class Receipt:
    # Supplied by trusted native parent only, after independent retained-file
    # proof. Never interpret provider opaque upload signature as SHA.
    ticket:Ticket=field(repr=False)
    local_sha256:str=field(repr=False)
    retained_reverified:bool
    def validate(self):
        t=self.ticket
        if (type(t) is not Ticket or type(t.scope) is not Scope or not all(_hex(x) for x in (t.scope.account,t.scope.library,t.scope.zone,t.asset,t.master,t.generation))
            or type(t.role) is not Role or type(t.size) is not int or not 0<t.size<=MAX_SIZE
            or not ((t.role is Role.STILL and t.uti in STILL) or (t.role is Role.VIDEO and t.uti in ("com.apple.quicktime-movie","public.mpeg-4")) or (t.role is Role.LIVE_MOTION and t.uti=="com.apple.quicktime-movie")) or not _hex(self.local_sha256)
            or type(self.retained_reverified) is not bool):
            raise Refused("receipt shape")

@dataclass(frozen=True)
class PageRequest:
    rank:int
    url:str=field(repr=False)
    body:str=field(repr=False)
    refresh:bool=False
    resume:bool=False
    def grant(self):return MetadataGrant(self.url,hashlib.sha256(self.body.encode("utf8")).hexdigest())

CHECKPOINT=struct.Struct("<32s32s32sQI32s32s")
@dataclass(frozen=True)
class Checkpoint:
    scope:Scope=field(repr=False)
    count:int
    rank:int
    boundary:str=field(repr=False)
    mac:str=field(repr=False)
    def pack(self):
        if (type(self.scope) is not Scope or not all(_hex(x) for x in (self.scope.account,self.scope.library,self.scope.zone,self.boundary,self.mac))
            or type(self.count) is not int or type(self.rank) is not int or not 0<self.rank<=self.count<=MAX_COUNT):
            raise Refused("checkpoint shape")
        return CHECKPOINT.pack(bytes.fromhex(self.scope.account),bytes.fromhex(self.scope.library),bytes.fromhex(self.scope.zone),self.count,self.rank,bytes.fromhex(self.boundary),bytes.fromhex(self.mac))
    @classmethod
    def unpack(cls,raw):
        if type(raw) is not bytes or len(raw)!=CHECKPOINT.size:raise Refused("checkpoint length")
        a,l,z,n,r,b,m=CHECKPOINT.unpack(raw);c=cls(Scope(a.hex(),l.hex(),z.hex()),n,r,b.hex(),m.hex());c.pack();return c

def _body(rank):
    if type(rank) is not int or not 0<=rank<MAX_COUNT:raise Refused("rank budget")
    # Pinned pyicloud_ipd PhotosService _list_query_gen uses startRank counting
    # CPLAsset (not CPLMaster), resultsLimit twice page size, ascending.
    return json.dumps({"query":{"filterBy":[
        {"fieldName":"startRank","fieldValue":{"type":"INT64","value":rank},"comparator":"EQUALS"},
        {"fieldName":"direction","fieldValue":{"type":"STRING","value":"ASCENDING"},"comparator":"EQUALS"}],
        "recordType":VISIBLE_LIST},"resultsLimit":PAGE_RECORDS,"desiredKeys":list(ALLOWED_KEYS),
        "zoneID":{"zoneName":"PrimarySync"}})

@dataclass(frozen=True)
class UnavailableAsset:
    # Exact logical row only. No URL, size, resource ticket or fetch authority.
    rank:int
    reason:int
    asset:str=field(repr=False)
    master:str=field(repr=False)
    generation:str=field(repr=False)
    def pack(self,start):
        return struct.pack("<BB32s32s32s",self.rank-start,self.reason,bytes.fromhex(self.asset),
                           bytes.fromhex(self.master),bytes.fromhex(self.generation))

class Iteration:
    """In-memory owner-bound scan. No live activation, dynamic arbitrary URLs,
    album switching, raw identity export, broad metadata or durable state."""
    def __init__(self,*,service_root,params,authenticated_dsid,binding_key,count):
        if type(binding_key) is not bytes or len(binding_key)!=32 or not any(binding_key):raise Refused("binding key")
        if type(count) is not int or not 0<=count<=MAX_COUNT:raise Refused("count")
        # Reuse proven authenticated DSID and private PrimarySync host/URL gate.
        plan=primary_count_plan(service_root,params,authenticated_dsid=authenticated_dsid)
        dsid=_dsid(authenticated_dsid);self._key=binding_key
        account=hmac.new(binding_key,b"iPixly apple-account v1\0"+dsid.encode("ascii"),hashlib.sha256).hexdigest()
        library=_mac(binding_key,"library-v1",account,"com.apple.photos.cloud","production","private")
        self.scope=Scope(account,library,_mac(binding_key,"zone-v1",library,"PrimarySync"))
        self._url=plan.index_url;self._count=count;self._cursor=0;self._pages=0
        self._pending=None;self._seen=set();self._resources={};self._retry=set()
        self._failed=False;self._refresh_target=None
        self._resume_attempted=False;self._resume_target=None;self._resumed=False;self._last_boundary=None
        self.gaps=();self._incomplete=False
    @property
    def status(self):
        if self._failed:return State.UNSTABLE
        if self._cursor==self._count:return State.SCANNED
        return State.MORE
    @property
    def scanned(self):return self._cursor
    def _boundary(self,rank,asset,resources):
        details=sorted((r.master,r.generation,r.role.value,r.size,r.uti) for r in resources if r.asset==asset and r.rank==rank)
        if not details:
            for gap in self.gaps:
                if gap.asset==asset and gap.rank==rank:
                    return _mac(self._key,"unavailable-v1",self.scope.account,self.scope.library,self.scope.zone,
                                rank,asset,gap.master,gap.generation,gap.reason)
            raise Refused("checkpoint boundary")
        return _mac(self._key,"boundary-v1",self.scope.account,self.scope.library,self.scope.zone,rank,asset,details)
    def _checkpoint_mac(self,count,rank,boundary):
        return _mac(self._key,"checkpoint-v1",self.scope.account,self.scope.library,self.scope.zone,count,rank,boundary)
    def checkpoint(self):
        # Only the native broker may emit after all page tickets settled.
        if self._failed or self._pending is not None or self._pages==0 or not self._last_boundary:
            raise Refused("checkpoint unsettled")
        return Checkpoint(self.scope,self._count,self._cursor,self._last_boundary,self._checkpoint_mac(self._count,self._cursor,self._last_boundary))
    def resume_request(self,checkpoint):
        if self._failed or self._pending is not None or self._pages or self._cursor or self._resume_attempted:raise Refused("resume order")
        self._resume_attempted=True
        # Missing/torn/stale/foreign checkpoint safely causes rank-zero restart.
        try:
            c=Checkpoint.unpack(checkpoint)
            if c.scope!=self.scope or c.count!=self._count or c.rank>=self._count or not hmac.compare_digest(c.mac,self._checkpoint_mac(c.count,c.rank,c.boundary)):
                return None
        except (Refused,ValueError,TypeError):return None
        self._resume_target=c
        rank=c.rank-1
        self._pending=PageRequest(rank,self._url,_body(rank),resume=True)
        return self._pending
    def next_request(self):
        if self._failed or self._pending is not None:raise Refused("scan state")
        if self._cursor==self._count or self._pages>=MAX_PAGES:return None
        self._pending=PageRequest(self._cursor,self._url,_body(self._cursor))
        return self._pending
    def refresh_request(self,ticket):
        # Only refresh an already selected exact resource, once, by its prior
        # rank. If order moved, refuse instead of searching other entries.
        if self._failed or self._pending is not None or type(ticket) is not Ticket or ticket.key not in self._resources or ticket.key in self._retry:
            raise Refused("refresh scope")
        self._retry.add(ticket.key);self._refresh_target=ticket.key
        rank=self._resources[ticket.key].rank
        self._pending=PageRequest(rank,self._url,_body(rank),True);return self._pending
    def _resource(self,asset,master,af,mf,prefix,role,rank):
        source=[]
        for fields in (af,mf):
            if prefix+"Res" in fields or prefix+"FileType" in fields:
                r=val(fields,prefix+"Res");uti=val(fields,prefix+"FileType")
                if type(r) is not dict:raise Refused("resource shape")
                source.append((r,uti))
        if not source or any(x!=source[0] for x in source[1:]):raise Refused("resource ambiguity")
        r,uti=source[0];size=r.get("size");signature=r.get("fileChecksum")
        if type(size) is not int or not 0<size<=MAX_SIZE or type(signature) is not str or not 1<=len(signature)<=256 or not signature.isascii() or any(ord(c)<33 or ord(c)>126 for c in signature):
            raise Refused("resource version")
        if (role is Role.STILL and uti not in STILL) or (role is Role.VIDEO and uti not in ("com.apple.quicktime-movie","public.mpeg-4")) or (role is Role.LIVE_MOTION and uti!="com.apple.quicktime-movie"):
            raise Refused("role type")
        aid=_mac(self._key,"asset-v1",self.scope.account,self.scope.zone,_id(asset["recordName"]))
        mid=_mac(self._key,"master-v1",self.scope.account,self.scope.zone,_id(master["recordName"]))
        # Opaque version, not byte equivalence. Include both record generations,
        # exact role+size+signature; URL intentionally excluded for refresh.
        generation=_mac(self._key,"generation-v1",aid,mid,_id(asset.get("recordChangeTag")),_id(master.get("recordChangeTag")),role.value,uti,size,signature)
        return Resource(self.scope,aid,mid,generation,role,size,uti,exact_cdn(r.get("downloadURL")),rank,capture_utc_ms(af))
    def _parse(self,req,response):
        if type(response) is not dict or type(response.get("records")) is not list or len(response["records"])>PAGE_RECORDS:
            raise Refused("page shape")
        assets=[];masters={};all_ids=set()
        for record in response["records"]:
            if type(record) is not dict or record.get("recordType") not in ("CPLAsset","CPLMaster"):raise Refused("page record type")
            rid=_id(record.get("recordName"))
            if rid in all_ids:raise Refused("duplicate record")
            all_ids.add(rid);_id(record.get("recordChangeTag"))
            fields=record.get("fields")
            if type(fields) is not dict:raise Refused("record fields")
            if record["recordType"]=="CPLAsset":assets.append(record)
            else:masters[rid]=record
        if not assets and masters:raise Refused("orphan masters")
        used=set();resources=[];asset_keys=[];gaps=[]
        for i,asset in enumerate(assets):
            af=asset["fields"];ref=val(af,"masterRef")
            if type(ref) is not dict:raise Refused("master reference")
            mid=_id(ref.get("recordName"));master=masters.get(mid)
            # Index position is a logical CPLAsset even when a master
            # is not repeated at a page boundary. Do not infer any bytes,
            # borrow a previous master, or silently drop the row from counts.
            aid=_mac(self._key,"asset-v1",self.scope.account,self.scope.zone,asset["recordName"])
            asset_keys.append(aid)
            if master is not None:used.add(mid)
            # Validate visibility before issuing *any* capability for the row.
            # Fail closed on an ambiguous privacy signal for the whole page.
            for flag in VISIBILITY_FLAGS:
                false_flag(af,flag,side="asset",optional=flag!="isHidden",report=lambda _:None)
                if master is not None:false_flag(master["fields"],flag,side="master",optional=True,report=lambda _:None)
            reason=1
            try:
                if master is None:raise Refused("master absent")
                mf=master["fields"]
                reason=2
                if any("resOriginalAltRes" in f or "resOriginalAltFileType" in f for f in (af,mf)):
                    raise Refused("alternate resource")
                reason=3
                item=val(mf,"itemType")
                if type(item) is not str:raise Refused("unsupported source media")
                if item in STILL:role=Role.STILL
                elif item in ("com.apple.quicktime-movie","public.mpeg-4"):role=Role.VIDEO
                else:raise Refused("unsupported source media")
                reason=4
                primary=self._resource(asset,master,af,mf,"resOriginal",role,req.rank+i)
                if primary.uti!=item:raise Refused("original type disagreement")
                group=[primary]
                if any("resOriginalVidComplRes" in f or "resOriginalVidComplFileType" in f for f in (af,mf)):
                    reason=5
                    if role is not Role.STILL:raise Refused("unexpected motion complement")
                    group.append(self._resource(asset,master,af,mf,"resOriginalVidCompl",Role.LIVE_MOTION,req.rank+i))
                resources.extend(group)
            except Refused:
                master_key=_mac(self._key,"master-v1",self.scope.account,self.scope.zone,mid)
                revision=_mac(self._key,"unavailable-generation-v1",aid,master_key,asset["recordChangeTag"],
                              master["recordChangeTag"] if master is not None else None)
                gaps.append(UnavailableAsset(req.rank+i,reason,aid,master_key,revision))
        if set(masters)!=used:raise Refused("unreferenced master")
        self.gaps=tuple(gaps)
        return asset_keys,resources
    def accept_page(self,request,response):
        if self._failed or request is not self._pending or type(request) is not PageRequest:raise Refused("page token")
        self._pending=None
        try:
            assets,resources=self._parse(request,response)
            if request.resume:
                c=self._resume_target;self._resume_target=None
                if c is None or request.rank!=c.rank-1 or not assets or not hmac.compare_digest(self._boundary(request.rank,assets[0],resources),c.boundary):return False
                self._cursor=c.rank;self._seen.add(assets[0]);self._resumed=True;self._last_boundary=c.boundary
                return True
            if request.refresh:
                match=[r for r in resources if r.key==self._refresh_target]
                # Require same rank and exact identity/version; newer URL only.
                if len(match)!=1 or match[0].rank!=request.rank:raise Refused("resource changed on refresh")
                self._resources[match[0].key]=match[0];self._refresh_target=None
                return (self.ticket(match[0]),)
            if (not assets or self._cursor+len(assets)>self._count or set(assets)&self._seen or len(self._resources)+len(resources)>MAX_RESOURCES):
                raise Refused("source changed or budget")
            self._last_boundary=self._boundary(request.rank+len(assets)-1,assets[-1],resources)
            self._incomplete|=bool(self.gaps)
            self._seen.update(assets);self._cursor+=len(assets);self._pages+=1
            for r in resources:
                if r.key in self._resources:raise Refused("duplicate resource")
                self._resources[r.key]=r
            return tuple(self.ticket(r) for r in resources)
        except Refused:
            if request.resume:
                self._resume_target=None;return False
            self._failed=True;self._refresh_target=None;raise
        except BaseException:
            self._failed=True;self._refresh_target=None;raise
    @staticmethod
    def ticket(r):return Ticket(r.scope,r.asset,r.master,r.generation,r.role,r.size,r.uti,r.capture_utc_ms)
    def decide(self,ticket,receipts):
        if self._failed or type(ticket) is not Ticket or ticket.key not in self._resources:raise Refused("unknown ticket")
        saved=False
        for receipt in receipts:
            if type(receipt) is not Receipt:raise Refused("receipt type")
            receipt.validate()
            if receipt.ticket==ticket and receipt.retained_reverified:saved=True
        if saved:return Decision.SAVED
        if ticket.role is not Role.STILL or ticket.size>STAGING_LIMIT:return Decision.DEFER
        return Decision.FETCH
    def resolve_private(self,ticket):
        # The eventual reviewed transport adapter gets only immutable selected
        # resource, never caller URL; no active download from this module.
        if self._failed or type(ticket) is not Ticket or ticket.key not in self._resources:raise Refused("unknown ticket")
        return self._resources[ticket.key]
    def no_new(self,receipts):
        # No stable Apple library revision has been demonstrated. This result
        # is only about fully scanned bounded snapshot, never global parity.
        return not self._incomplete and not self._resumed and self.status is State.SCANNED and all(self.decide(self.ticket(r),receipts) is Decision.SAVED for r in self._resources.values())
    def start_live(self,*_args,**_kwargs):
        raise Refused("multi-original native integration disabled")

class FixturePageGate:
    """Feature-off adapter for actual pinned prepared-send tests only.

    Wraps existing gate and allows the exact currently issued page grant once,
    after the initial authenticated index/count have both been consumed. The
    native production integration must construct this in its reviewed owner
    callback; there is no public API for callers to submit metadata bodies.
    """
    def __init__(self,gate,iteration):
        from prepared_gate import PreparedGate
        # Exact reviewed restore gate may enter metadata after independent scope proof.
        from remembered_session_candidate import RestoreGate
        if LIVE_MULTI_ORIGINAL or type(gate) not in (PreparedGate,RestoreGate) or type(iteration) is not Iteration:
            raise Refused("fixture adapter only")
        if gate._mode!="metadata" or gate._grants:raise Refused("initial grant not settled")
        self._gate=gate;self._iteration=iteration;self._issued=set()
    def _arm(self,request):
        if (request is not self._iteration._pending or type(request) is not PageRequest
            or self._gate._mode!="metadata" or self._gate._grants
            or request.url!=self._iteration._url or request.body!=_body(request.rank)):
            raise Refused("unissued page grant")
        # Bounded exact request shape; each refresh has a distinct operation
        # identity even when body is identical. Never reset gate auth/budgets.
        k=(request.rank,request.refresh,request.resume)
        if k in self._issued or len(self._issued)>=MAX_PAGES+MAX_RESOURCES:raise Refused("page replay")
        self._issued.add(k);g=request.grant()
        self._gate._grants.add((g.url,g.body_hash))
    def fetch(self,session,request):
        self._arm(request)
        try:
            # Session is the original pinned in-memory provider session.
            if getattr(getattr(session,"service",None),"prepared_gate",None) is not self._gate:
                raise Refused("not same authenticated session gate")
            response=session.post(request.url,data=request.body,headers={"Content-type":"text/plain"}).json()
            if self._gate._grants:raise Refused("unconsumed metadata grant")
            return self._iteration.accept_page(request,response)
        except BaseException:
            self._gate._grants.clear();self._iteration._failed=True
            raise
