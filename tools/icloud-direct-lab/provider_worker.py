"""Feature-disabled actual pinned provider worker, tested with mocked HTTP only.

No executable entry, no live modal or IPC, no credential persistence. A fixed
owner-selected reference and immutable typed schedule are established before
authentication. Tests patch existing owner console/auth source gates with
synthetic data; production start remains unconditionally refused.
"""
from dataclasses import dataclass
from enum import Enum
import queue,threading,time,re
from offline_lab import Refused
from metadata_login_child import owner_authenticated,owner_authenticated_native
from worker_ipc import Grant,ConnectGrant
from worker_native_input import NativePromptReader,NativeCancel
from metadata_probe import primary_count_plan,MAX_COUNT
from one_original import (OwnerReference,build_list_plan,rank0_body,select_original,
    OneShotOriginalGrant,download_exact)
import one_original
from one_original_entry import ONE_PHASES

LIVE_PROVIDER_WORKER_ENABLED=False
MAX_LIFETIME=300
MAX_OP_SECONDS=60
class Command(Enum):
    COUNT="count"
    VALIDATE_SELECTED="validate_selected"
    FETCH_SELECTED="fetch_selected"
    CLOSE="close"
@dataclass(frozen=True)
class FixtureGrant:
    slot:str
    epoch:int
    def validate(self):
        if type(self.slot) is not str or not re.fullmatch(r"fixture-[a-z0-9]{1,32}",self.slot) or type(self.epoch) is not int or not 0<self.epoch<2**32:
            raise Refused("fixture grant")
@dataclass(frozen=True)
class Result:
    status:str
    state:str
    phase:str
    count:int|None=None
    verified_bytes:int|None=None
    stage_sha:bytes|None=None
class Cancelled(Exception):pass
class Deadline(Exception):pass

class _OfflineProviderWorker:
    """Actual PyiCloudService retained inside one owner_authenticated callback.

    Fixture entry only; normal child source gates remain OFF. No dynamic
    credentials, provider endpoint, rank, URL, path or operation body from
    request() and no media/raw metadata returned.
    """
    def __init__(self,reference,output,grant,*,lifetime=MAX_LIFETIME,operation_seconds=MAX_OP_SECONDS,clock=time.monotonic,native_input=None,auto_stage=False):
        connect=type(grant) is ConnectGrant
        if connect:
            if reference is not None or native_input is None:raise Refused("connect grant")
        else:
            if type(reference) is not OwnerReference:raise Refused("owner reference")
            reference.validate()
        if type(auto_stage) is not bool or (auto_stage and not connect):raise Refused("automatic stage scope")
        self._connect=connect;self._auto_stage=auto_stage
        if native_input is None:
            if LIVE_PROVIDER_WORKER_ENABLED or type(grant) is not FixtureGrant:raise Refused("offline worker only")
        else:
            if not LIVE_PROVIDER_WORKER_ENABLED or type(grant) not in (Grant,ConnectGrant) or type(native_input) is not NativePromptReader or not native_input.bound_to(grant):
                raise Refused("native worker disabled or grant mismatch")
            if not connect and (reference.filename,reference.size,reference.sha256,reference.capture_utc_minute_ms)!=(grant.filename,grant.size,grant.sha256.hex(),grant.minute):
                raise Refused("native reference mismatch")
        grant.validate();self._native_input=native_input
        if type(lifetime) not in (int,float) or not 0<lifetime<=MAX_LIFETIME:raise Refused("lifetime")
        if type(operation_seconds) not in (int,float) or not 0<operation_seconds<=MAX_OP_SECONDS:raise Refused("operation deadline")
        self._reference=reference;self._output=output;self._grant=grant
        self._clock=clock;self._deadline=clock()+lifetime;self._operation_seconds=operation_seconds
        self._cancel=threading.Event();self._ready=threading.Event();self._done=threading.Event()
        self._lock=threading.Lock();self._inflight=threading.Lock();self._requests=queue.Queue(maxsize=1)
        self._state="authenticating";self._phase="bootstrap"
        self._thread=threading.Thread(target=self._run,daemon=True,name="offline-actual-provider-worker")
        self._thread.start()
    def _set(self,state=None,phase=None):
        with self._lock:
            if state is not None:self._state=state
            if phase is not None:self._phase=phase
    def snapshot(self):
        with self._lock:return Result("ok" if self._state=="ready" else "unavailable",self._state,self._phase)
    def _result(self,status,phase,**kwargs):
        with self._lock:return Result(status,self._state,phase,**kwargs)
    def _report(self,phase):
        if phase not in ONE_PHASES:raise Refused("unknown provider phase")
        if phase=="child_cleanup" and self.snapshot().state in ("cancelled","expired","failed"):return
        self._set(phase=phase)
    def _check(self,deadline):
        if self._cancel.is_set():raise Cancelled()
        if self._clock()>=min(self._deadline,deadline):raise Deadline()
    def wait_ready(self,timeout=MAX_OP_SECONDS):
        if type(timeout) not in (int,float) or not 0<timeout<=MAX_LIFETIME:return self._result("refused","wait_budget")
        if not self._ready.wait(timeout):
            self._cancel.set();return self._result("unavailable","caller_deadline")
        return self.snapshot()
    def request(self,command,grant,*,timeout=None):
        if type(command) is not Command:return self._result("refused","unknown_command")
        if type(grant) is not type(self._grant) or grant!=self._grant:return self._result("refused","wrong_grant")
        if timeout is None:timeout=self._operation_seconds
        if type(timeout) not in (int,float) or not 0<timeout<=self._operation_seconds:return self._result("refused","wait_budget")
        if self.snapshot().state=="busy":return self._result("refused","busy")
        if self._done.is_set() or self.snapshot().state not in ("ready","blocked"):
            return self._result("refused","not_ready")
        if self._cancel.is_set():return self._result("unavailable","cancel_requested")
        if not self._inflight.acquire(blocking=False):return self._result("refused","busy")
        try:
            reply=queue.Queue(maxsize=1)
            try:self._requests.put_nowait((command,reply))
            except queue.Full:return self._result("refused","busy")
            stop=time.monotonic()+timeout
            while True:
                remaining=stop-time.monotonic()
                if remaining<=0:
                    self._cancel.set();return self._result("unavailable","caller_deadline")
                try:return reply.get(timeout=min(0.02,remaining))
                except queue.Empty:
                    if self._cancel.is_set():return self._result("unavailable","cancel_requested")
                    if self._done.is_set():return self._result("refused","worker_closed")
        finally:self._inflight.release()
    def cancel(self,grant):
        if type(grant) is not type(self._grant) or grant!=self._grant:return False
        self._cancel.set();return True
    def join(self,timeout=1):
        self._thread.join(timeout);return self._done.is_set()
    def _action(self,service,gate,report):
        self._check(self._deadline)
        report("list_plan")
        # Trusted account/endpoint from same authenticated provider client,
        # not from renderer, fixture grant, caller or owner reference.
        root=service._get_webservice_url("ckdatabasews")
        dsid=service.data["dsInfo"]["dsid"]
        count_plan=primary_count_plan(root,service.params,authenticated_dsid=dsid)
        list_plan=None
        if self._connect and not self._auto_stage:
            gate.metadata_only(count_plan.grants(),trusted_host=count_plan.host)
        else:
            list_plan=build_list_plan(root,service.params,dsid)
            if (count_plan.host,count_plan.index_url,count_plan.index_body)!=(list_plan.host,list_plan.url,list_plan.index_body) or list_plan.list_body!=rank0_body():
                raise Refused("schedule scope")
            gate.metadata_only((*list_plan.grants(),count_plan.grants()[1]),trusted_host=list_plan.host)
        state="count";selected=None
        self._set("ready","authenticated");self._ready.set()
        while True:
            self._check(self._deadline)
            try:command,reply=self._requests.get(timeout=0.02)
            except queue.Empty:continue
            deadline=min(self._deadline,self._clock()+self._operation_seconds)
            terminate=False
            try:
                self._check(deadline)
                if command is Command.CLOSE:
                    self._set("closing","child_cleanup");result=self._result("ok","close_accepted");terminate=True
                elif state=="blocked":
                    result=self._result("refused","schedule_blocked")
                elif command.value!=state:
                    result=self._result("refused","wrong_order_or_consumed")
                else:
                    # Consume one-shot state BEFORE network; no repeat grant
                    # even after transient failure or caller timeout.
                    state="blocked";self._set("busy")
                    if command is Command.COUNT:
                        report("index_request")
                        response=service.session.post(count_plan.index_url,data=count_plan.index_body,headers={"Content-type":"text/plain"}).json()
                        if response["records"][0]["fields"]["state"]["value"]!="FINISHED":raise Refused("index")
                        self._check(deadline);report("count_request")
                        response=service.session.post(count_plan.count_url,data=count_plan.count_body,headers={"Content-type":"text/plain"}).json()
                        count=response["batch"][0]["records"][0]["fields"]["itemCount"]["value"]
                        if type(count) is not int or not (0 if self._connect else 1)<=count<=MAX_COUNT:raise Refused("count")
                        self._check(deadline);state="finished" if (self._connect and (not self._auto_stage or not count)) else Command.VALIDATE_SELECTED.value
                        self._set("ready","count_request");result=self._result("ok","count",count=count)
                    elif command is Command.VALIDATE_SELECTED:
                        report("list_request")
                        response=service.session.post(list_plan.url,data=list_plan.list_body,headers={"Content-type":"text/plain"}).json()
                        selected=select_original(response,self._reference,report=report,_visible_rank0=True,_automatic_rank0=self._auto_stage)
                        self._check(deadline);state=Command.FETCH_SELECTED.value
                        self._set("ready","selection_validated");result=self._result("ok","selection_validated")
                    elif command is Command.FETCH_SELECTED:
                        if selected is None:raise Refused("no selected proof")
                        report("media_request")
                        stage_sha=None
                        if self._auto_stage:
                            original=selected;selected=None
                            data=one_original.download_automatic(original,clock=self._clock,report=report)
                            self._check(deadline);report("stage")
                            proof,stage_sha=one_original.stage_automatic(self._output,original,data,_parent_held=True)
                            size=original.size;del original
                        else:
                            grant=OneShotOriginalGrant(selected,self._reference,owner_confirmed=True)
                            selected=None
                            data=download_exact(grant,clock=self._clock,report=report)
                            self._check(deadline);report("stage")
                            proof=one_original.stage_verified_bytes(self._output,self._reference,data,_parent_held=True)
                            size=self._reference.size
                        del data
                        if proof!={"status":"ok","verified_original_bytes":size,"sha256_match":True}:raise Refused("stage result")
                        self._check(deadline);state="finished"
                        self._set("ready","original_verified");result=self._result("ok","original_verified",verified_bytes=size,stage_sha=stage_sha)
                    else:raise Refused("operation")
            except Cancelled:
                self._set("cancelled","cancelled");result=self._result("unavailable","cancelled");terminate=True
            except Deadline:
                self._set("expired","deadline");result=self._result("unavailable","deadline");terminate=True
            except BaseException:
                # No raw error or provider response. One-shot grant consumed;
                # context may be closed by owner but cannot broaden/reissue.
                phase=self.snapshot().phase
                self._set("blocked",phase);state="blocked";selected=None
                result=self._result("unavailable",phase)
            reply.put_nowait(result)
            if terminate:return
    def _run(self):
        try:
            if self._native_input is None:owner_authenticated(self._action,self._report)
            else:owner_authenticated_native(self._action,self._report,self._native_input)
            if self.snapshot().state=="closing":self._set("closed","closed")
        except (Cancelled,NativeCancel):self._set("cancelled","cancelled")
        except Deadline:self._set("expired","deadline")
        except BaseException:
            # Authentication/cleanup failure, not a signal to retry password.
            self._set("failed",self.snapshot().phase)
        finally:self._ready.set();self._done.set()

def start_offline_fixture(reference,output,grant,**kwargs):
    # Existing live metadata/media flags must still refuse outside synthetic
    # tests. This is not a production credential entry point.
    return _OfflineProviderWorker(reference,output,grant,**kwargs)

def start_reviewed_native_worker(grant,output,native_input,**kwargs):
    # Only reviewed native child may call, after private HELLO scope check.
    # Source gates OFF; no direct user or renderer endpoint.
    if not LIVE_PROVIDER_WORKER_ENABLED or type(grant) not in (Grant,ConnectGrant) or type(native_input) is not NativePromptReader:
        raise Refused("native provider worker disabled")
    from pathlib import Path
    import stat
    output=Path(output)
    if not output.is_absolute() or output.name!="output":raise Refused("native stage scope")
    info=output.lstat()
    if not stat.S_ISDIR(info.st_mode) or stat.S_ISLNK(info.st_mode) or getattr(info,"st_file_attributes",0)&0x400:
        raise Refused("native stage linked")
    ref=None if type(grant) is ConnectGrant else OwnerReference(grant.filename,grant.size,grant.sha256.hex(),grant.minute)
    return _OfflineProviderWorker(ref,output,grant,native_input=native_input,**kwargs)

def start_live(*_args,**_kwargs):
    raise Refused("direct live provider worker entry disabled")