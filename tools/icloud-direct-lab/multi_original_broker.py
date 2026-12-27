"""Feature-off native owner session broker for V4 typed resource operations.

No entry point, no real provider auth or network enabled. Tests inject mock
same-session HTTP and a sterile mocked content transport. The broker cannot
publish originals, modify catalog, persist cookies, or request caller URLs.
"""
from dataclasses import dataclass,field
from enum import Enum
import hashlib,hmac,secrets,time
from pathlib import Path
from offline_lab import Refused
from metadata_probe import primary_count_plan,fetch_count
from multi_original_iteration import Iteration,FixturePageGate,Ticket,Receipt,State,Role,MAX_SIZE
from multi_original_stream import stage_fixture
from one_original import exact_cdn,same_prepared_target

LIVE_BROKER=False
MAX_SESSION_BYTES=64*1024**3
MAX_SESSION_SECONDS=3600
MAX_RETRIES=1
class BrokerState(Enum):
    READY="ready"
    OFFERED="offered"
    STAGED="staged"
    RETRY="retry"
    PAUSED="paused"
    COMPLETE="bounded_complete"
    MORE="more"
    FAILED="failed"
    CLOSED="closed"

@dataclass(frozen=True)
class Offer:
    token:bytes=field(repr=False)
    ticket:Ticket=field(repr=False)

@dataclass(frozen=True)
class StageProof:
    token:bytes=field(repr=False)
    size:int
    sha256:bytes=field(repr=False)

class FixtureBroker:
    """Single trusted owner callback and one current resource, no renderer ABI."""
    def __init__(self,*,service,gate,binding_key,operation,epoch,stage,byte_budget=MAX_SESSION_BYTES,clock=time.monotonic,_parent_held=False):
        if LIVE_BROKER or type(operation) is not bytes or len(operation)!=32 or not any(operation) or type(epoch) is not int or not 0<epoch<2**64:
            raise Refused("fixture operation")
        if type(byte_budget) is not int or not 0<byte_budget<=MAX_SESSION_BYTES:raise Refused("batch byte budget")
        if getattr(service,"prepared_gate",None) is not gate:raise Refused("same provider gate required")
        if type(_parent_held) is not bool:raise Refused("stage authority")
        self._parent_held=_parent_held
        self._service=service;self._gate=gate;self._stage=Path(stage);self._clock=clock
        self._deadline=clock()+MAX_SESSION_SECONDS;self._budget=byte_budget;self._consumed_bytes=0
        root=service._get_webservice_url("ckdatabasews");dsid=service.data["dsInfo"]["dsid"]
        count_plan=primary_count_plan(root,service.params,authenticated_dsid=dsid)
        self.count=fetch_count(service.session,gate,count_plan)
        self._plan=Iteration(service_root=root,params=service.params,authenticated_dsid=dsid,binding_key=binding_key,count=self.count)
        self._transport=FixturePageGate(gate,self._plan)
        self._operation=operation;self._epoch=epoch;self._pending=[];self._current=None;self._proof=None
        self._retry=0;self._cancelled=False;self.state=BrokerState.READY;self.saved=0;self.staged=0;self.deferred=0
    @property
    def scope(self):return self._plan.scope
    @property
    def scanned(self):return self._plan.scanned
    def _check(self):
        if self._cancelled or self._clock()>=self._deadline or self.state in (BrokerState.CLOSED,BrokerState.FAILED,BrokerState.PAUSED):
            raise Refused("broker inactive")
    def _token(self,ticket):
        # Random per operation; no deterministic raw cloud ID or URL. Scope and
        # exact ticket stored in memory; no caller token reuse/replay.
        return secrets.token_bytes(32)
    def _check_token(self,token,allowed):
        self._check()
        if self.state not in allowed or self._current is None or type(token) is not bytes or not hmac.compare_digest(token,self._current.token):
            raise Refused("stale offer token")
        return self._current.ticket
    def resume(self,checkpoint):
        self._check()
        if self.state is not BrokerState.READY or self._current is not None or self._pending:raise Refused("resume order")
        request=self._plan.resume_request(checkpoint)
        if request is None:return 0
        try:accepted=self._transport.fetch(self._service.session,request)
        except BaseException:self.state=BrokerState.FAILED;raise
        return self._plan.scanned if accepted is True else 0
    def next_page(self):
        self._check()
        if self.state is not BrokerState.READY or self._current is not None or self._pending:raise Refused("unsettled resource")
        rank=self._plan.scanned
        try:
            request=self._plan.next_request()
            if request is None:
                self.state=BrokerState.COMPLETE if self._plan.status is State.SCANNED else BrokerState.MORE
                return rank,0,2 if self.state is BrokerState.COMPLETE else 3,()
            tickets=self._transport.fetch(self._service.session,request)
        except BaseException:self.state=BrokerState.FAILED;raise
        self._pending.extend(Offer(self._token(t),t) for t in tickets)
        finality=2 if self._plan.status is State.SCANNED else (3 if self._plan._pages>=4 else 1)
        return rank,self._plan.scanned-rank,finality,tuple(self._pending)
    def next_offer(self):
        self._check()
        if self.state is not BrokerState.READY or self._current is not None or not self._pending:raise Refused("unsettled resource")
        self._current=self._pending.pop(0);self._proof=None;self._retry=0;self.state=BrokerState.OFFERED
        return self._current
    def _settled(self):
        self._current=None;self._proof=None;self._retry=0;self.state=BrokerState.READY
    def skip(self,token,receipt):
        ticket=self._check_token(token,(BrokerState.OFFERED,))
        if type(receipt) is not Receipt:raise Refused("receipt type")
        receipt.validate()
        if receipt.ticket!=ticket or not receipt.retained_reverified:raise Refused("saved receipt mismatch")
        self.saved+=1;self._settled()
    def defer(self,token):
        # Native explicit defer (insufficient space/unsupported local writer).
        self._check_token(token,(BrokerState.OFFERED,BrokerState.RETRY))
        self.deferred+=1;self._settled()
    def fetch(self,token):
        ticket=self._check_token(token,(BrokerState.OFFERED,))
        if ticket.size>min(MAX_SIZE,self._budget-self._consumed_bytes):raise Refused("remaining byte budget")
        if self._stage.exists() and any(self._stage.iterdir()):raise Refused("unsettled stage")
        # Before every GET consume its maximum expected bytes (including failed
        # attempts). Never loop unbounded; explicit one refresh if exact version.
        self._consumed_bytes+=ticket.size
        try:
            original=self._plan.resolve_private(ticket)
            response=self._sterile_get(original)
            try:
                # No auth cookies are sent to the CDN. A local object refusal
                # says nothing about the authenticated library connection.
                if response.status_code in (403,404,410):raise MediaUnavailable("object unavailable")
                size,sha=stage_fixture(response,original,self._stage,cancelled=lambda:self._cancelled or self._clock()>=self._deadline,clock=self._clock,byte_budget=ticket.size,_parent_held=self._parent_held)
            finally:response.close()
            if size!=ticket.size or type(sha) is not bytes or len(sha)!=32:raise Refused("stage proof")
            self._proof=StageProof(token,size,sha);self.state=BrokerState.STAGED
            return self._proof
        except BaseException:
            self.state=BrokerState.RETRY if self._retry<MAX_RETRIES else BrokerState.FAILED
            raise
    def refresh(self,token):
        ticket=self._check_token(token,(BrokerState.RETRY,))
        if self._retry>=MAX_RETRIES:raise Refused("retry consumed")
        self._retry+=1
        try:
            request=self._plan.refresh_request(ticket)
            if self._transport.fetch(self._service.session,request)!=(ticket,):raise Refused("refresh mismatch")
        except BaseException:self.state=BrokerState.FAILED;raise
        self.state=BrokerState.OFFERED
    def ack_stage(self,token,receipt):
        ticket=self._check_token(token,(BrokerState.STAGED,))
        if type(receipt) is not Receipt or self._proof is None:raise Refused("receipt type")
        receipt.validate()
        if receipt.ticket!=ticket or not receipt.retained_reverified or receipt.local_sha256!=self._proof.sha256.hex():raise Refused("stage receipt mismatch")
        # Native must retain/publish independently and remove the exact stage
        # before ACK. Broker never deletes a staged file on parent's behalf.
        if not self._stage.is_dir() or any(self._stage.iterdir()):raise Refused("stage not released by native")
        self.staged+=1;self._settled()
    def _sterile_get(self,original):
        # Only fixture tests patch requests.Session.send; live entry is disabled.
        if LIVE_BROKER:raise Refused("live broker disabled")
        from requests import Session,Request
        url=exact_cdn(original.url)
        # Keep response/session ownership through stage; close both at EOF or
        # error. Never forward authenticated provider credentials/proxies.
        session=Session();session.trust_env=False;session.headers.clear();session.cookies.clear()
        try:
            req=Request("GET",url,headers={"Range":"bytes=0-","Accept-Encoding":"identity"}).prepare()
            exact_cdn(req.url)
            if not same_prepared_target(url,req.url) or req.method!="GET" or req.body is not None or set(k.lower() for k in req.headers)!={"range","accept-encoding"}:raise Refused("prepared media target")
            rsp=session.send(req,verify=True,proxies={},cert=None,allow_redirects=False,stream=True,timeout=10)
            return _OwnedResponse(rsp,session)
        except BaseException:session.close();raise
    def close(self):
        self._cancelled=True;self._current=None;self._pending.clear();self._proof=None
        self.state=BrokerState.CLOSED
    def finish_page(self,finality):
        if self.state is not BrokerState.READY or self._current is not None or self._pending:raise Refused("unsettled page")
        checkpoint=self._plan.checkpoint().pack()
        if finality==2:self.state=BrokerState.COMPLETE
        elif finality==3:self.state=BrokerState.MORE
        return checkpoint

    def summary(self):
        # Never claim global sync or no-new when deferred/partial/unstable.
        return {"count":self.count,"scanned":self.scanned,"saved":self.saved,"staged":self.staged,"deferred":self.deferred,
            "bounded_complete":self.state is BrokerState.COMPLETE,"global_complete":False}

class MediaUnavailable(Refused):
    """This exact sterile media GET has no currently accessible original."""

class _OwnedResponse:
    def __init__(self,response,session):self._response=response;self._session=session
    def __getattr__(self,name):return getattr(self._response,name)
    def close(self):
        try:self._response.close()
        finally:self._session.close()

def start_live(*_args,**_kwargs):raise Refused("native broker not enabled")
