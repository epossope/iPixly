"""Disabled real pinned provider child on the private native IPC V1 channel.

No generic public entry or renderer secret setter. Actual launcher/package
must be separately verified; all source gates are OFF. Tests exercise this
same adapter with mocked Apple HTTP and synthetic private pipe frames only.
"""
import os,sys,time,pathlib,struct
sys.path.insert(0,str(pathlib.Path(__file__).resolve().parent))
from worker_ipc import Channel,Grant,ConnectGrant,Type,Status,State,Phase,Result,ProtocolError,ack
from worker_native_input import NativePromptReader
from provider_worker import Command,start_reviewed_native_worker
from worker_ipc_winpipe import Endpoint
from inert_container_child import token_is_container
from offline_lab import Refused

LIVE_NATIVE_PROVIDER_IPC_ENABLED=False
STATUS={"ok":Status.OK,"refused":Status.REFUSED,"unavailable":Status.UNAVAILABLE}
STATE={"authenticating":State.AUTHENTICATING,"ready":State.READY,"busy":State.BUSY,
       "blocked":State.BLOCKED,"closing":State.CLOSING,"closed":State.CLOSED,
       "cancelled":State.CANCELLED,"expired":State.EXPIRED,"failed":State.FAILED}
PHASE={
    "authenticated":Phase.AUTHENTICATED,"count":Phase.COUNT,"selection_validated":Phase.SELECTED,
    "original_verified":Phase.VERIFIED,"wrong_order_or_consumed":Phase.WRONG_ORDER,
    "schedule_blocked":Phase.BLOCKED,"close_accepted":Phase.CLOSE_ACCEPTED,"closed":Phase.CLOSE_ACCEPTED,
    "cancelled":Phase.CANCELLED,"cancel_requested":Phase.CANCELLED,"deadline":Phase.DEADLINE,
    "caller_deadline":Phase.DEADLINE,"not_ready":Phase.NOT_READY,"wrong_grant":Phase.WRONG_GRANT,
    "bootstrap":Phase.BOOTSTRAP,
}
COMMAND={Type.COUNT:Command.COUNT,Type.VALIDATE:Command.VALIDATE_SELECTED,Type.FETCH:Command.FETCH_SELECTED,Type.CLOSE:Command.CLOSE}

def wire_result(r):
    # Only known finite enum entries. Unknown phase never exported as text.
    status=STATUS[r.status];state=STATE[r.state]
    phase=PHASE.get(r.phase)
    if phase is None:phase=Phase.__members__.get("DETAIL_"+r.phase.upper(),Phase.PROVIDER_REFUSED)
    return Result(status,state,phase,count=r.count,verified=r.verified_bytes)

def send_result(channel,r):
    channel.send(Type.RESULT,r.pack())

def run_reviewed_native_child(channel,pid,output):
    if not LIVE_NATIVE_PROVIDER_IPC_ENABLED:raise Refused("native provider IPC disabled")
    if type(channel) is not Channel or channel._parent is not False:raise Refused("child channel")
    kind,raw=channel.receive()
    if kind is not Type.HELLO:raise ProtocolError("missing native grant")
    grant=(ConnectGrant if channel.version in (2,3) else Grant).unpack(raw);del raw
    # Exact ACK lets native parent verify handle-bound child PID and op scope.
    channel.send(Type.HELLO_ACK,ack(grant.operation,pid))
    kind,_=channel.receive()
    if kind is Type.CANCEL:
        send_result(channel,Result(Status.OK,State.CANCELLED,Phase.CANCELLED));return
    if kind is not Type.SIGN_IN:raise ProtocolError("sign-in required")
    reader=NativePromptReader(channel,grant);worker=None
    try:
        worker=start_reviewed_native_worker(grant,output,reader,auto_stage=channel.version==3)
        # Worker exclusively owns channel prompts during authentication.
        # Parent Job independently handles unresponsive prompt/provider.
        ready=worker.wait_ready(180)
        if ready.state!="ready":
            worker.cancel(grant)
            if not worker.join(2):raise ProtocolError("worker termination unconfirmed")
            final=worker.snapshot()
            send_result(channel,wire_result(final))
            return
        send_result(channel,Result(Status.OK,State.READY,Phase.AUTHENTICATED))
        while True:
            kind,_=channel.receive()
            if kind is Type.CANCEL:
                worker.cancel(grant)
                if not worker.join(2):raise ProtocolError("cancel termination unconfirmed")
                send_result(channel,Result(Status.OK,State.CANCELLED,Phase.CANCELLED));return
            if kind not in COMMAND:raise ProtocolError("unexpected authenticated frame")
            r=worker.request(COMMAND[kind],grant)
            if kind is Type.CLOSE:
                if not worker.join(2) or worker.snapshot().state!="closed":
                    raise ProtocolError("close termination unconfirmed")
                send_result(channel,Result(Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED));return
            if r.phase in ("caller_deadline","cancel_requested"):
                worker.cancel(grant)
                if not worker.join(2):raise ProtocolError("timed out worker still active")
                send_result(channel,wire_result(worker.snapshot()));return
            send_result(channel,wire_result(r))
            if r.stage_sha is not None:
                if channel.version!=3 or r.phase!="original_verified" or type(r.stage_sha) is not bytes or len(r.stage_sha)!=32:raise ProtocolError("stage digest scope")
                channel.send(Type.STAGE_PROOF,struct.pack("<Q32s",r.verified_bytes,r.stage_sha))
            if r.state in ("cancelled","expired","failed"):return
    finally:
        reader.close()
        if worker is not None:
            worker.cancel(grant)
            if not worker.join(2):raise ProtocolError("native worker remains active")

def bootstrap_provider():
    # Exact pinned embedded runtime; no user site/PATH fallback.
    from metadata_entry import bootstrap
    bootstrap()


def main(argv):
    # No actual launcher installed; source flags cannot be enabled via CLI.
    if not LIVE_NATIVE_PROVIDER_IPC_ENABLED:return 1
    if len(argv)!=4 or argv[0]!="--reviewed-native-child" or not token_is_container():return 1
    if not all(s.isascii() and s.isdecimal() and 0<len(s)<=20 for s in argv[1:3]):return 1
    runtime=pathlib.Path(__file__).resolve().parent
    output=pathlib.Path(argv[3])
    if (not output.is_absolute() or output.name!="output" or runtime.name!="runtime"
        or output.parent!=runtime.parent or not runtime.parent.name.startswith("provider-ipc-live-")):
        return 1
    endpoint=None
    try:
        bootstrap_provider()
        endpoint=Endpoint(int(argv[1]),int(argv[2]),time.monotonic()+300)
        run_reviewed_native_child(Channel(endpoint.read,endpoint.write,parent=False,version=None),os.getpid(),output)
        return 0
    except BaseException:return 1
    finally:
        if endpoint:endpoint.close()
if __name__=="__main__":raise SystemExit(main(sys.argv[1:]))