"""Synthetic child ONLY. No provider import, no actual credentials/network."""
import os,sys,time,hashlib
from worker_ipc import *
from worker_ipc_winpipe import Endpoint
from inert_container_child import token_is_container
LIVE_PROVIDER_CHILD_ENABLED=False

def result(channel,status,state,phase,**kwargs):
    channel.send(Type.RESULT,Result(status,state,phase,**kwargs).pack())

def run(channel,pid):
    if LIVE_IPC_ENABLED or LIVE_PROVIDER_CHILD_ENABLED:raise ProtocolError("disabled")
    kind,raw=channel.receive()
    if kind is not Type.HELLO:raise ProtocolError("handshake")
    g=Grant.unpack(raw)
    if g!=fixture_grant(g.operation,g.epoch):raise ProtocolError("fixture grant")
    channel.send(Type.HELLO_ACK,ack(g.operation,pid))
    state="signed_out"
    while True:
        kind,raw=channel.receive()
        if kind is Type.CANCEL:
            result(channel,Status.OK,State.CANCELLED,Phase.CANCELLED);return
        if kind is Type.CLOSE:
            result(channel,Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED);return
        if state=="signed_out" and kind is Type.SIGN_IN:
            channel.send(Type.PROMPT,bytes((Prompt.LOGIN,)))
            k,secret=channel.receive()
            if k is Type.CANCEL:
                result(channel,Status.OK,State.CANCELLED,Phase.CANCELLED);return
            if k is not Type.LOGIN_SECRET:raise ProtocolError("unexpected login frame")
            # Never real; fixture only. Release temporary references after check.
            account,password=parse_login(secret);del secret
            ok=account=="fixture@example.invalid" and password=="synthetic-only"
            del account,password
            if not ok:raise ProtocolError("synthetic login mismatch")
            channel.send(Type.PROMPT,bytes((Prompt.CODE,)))
            k,secret=channel.receive()
            if k is Type.CANCEL:
                result(channel,Status.OK,State.CANCELLED,Phase.CANCELLED);return
            if k is not Type.CODE_SECRET:raise ProtocolError("unexpected code frame")
            code=parse_code(secret);del secret
            ok=code=="123456";del code
            if not ok:raise ProtocolError("synthetic code mismatch")
            state="count";result(channel,Status.OK,State.READY,Phase.AUTHENTICATED)
        elif kind in (Type.LOGIN_SECRET,Type.CODE_SECRET,Type.HELLO):
            raise ProtocolError("unexpected secret or handshake")
        elif state=="count" and kind is Type.COUNT:
            state="validate";result(channel,Status.OK,State.READY,Phase.COUNT,count=42)
        elif state=="validate" and kind is Type.VALIDATE:
            state="fetch";result(channel,Status.OK,State.READY,Phase.SELECTED)
        elif state=="fetch" and kind is Type.FETCH:
            if len(FIXTURE_DATA)!=g.size or hashlib.sha256(FIXTURE_DATA).digest()!=g.sha256:raise ProtocolError("fixture hash")
            state="finished";result(channel,Status.OK,State.READY,Phase.VERIFIED,verified=g.size)
        else:
            result(channel,Status.REFUSED,State.READY if state!="signed_out" else State.AUTHENTICATING,Phase.WRONG_ORDER)

def main(argv):
    if len(argv)!=3 or argv[0]!="--synthetic-child" or not token_is_container():return 1
    if not all(s.isascii() and s.isdecimal() and 0<len(s)<=20 for s in argv[1:]):return 1
    endpoint=None
    try:
        endpoint=Endpoint(int(argv[1]),int(argv[2]),time.monotonic()+15)
        run(Channel(endpoint.read,endpoint.write,parent=False),os.getpid())
        return 0
    except BaseException:return 1
    finally:
        if endpoint:endpoint.close()
if __name__=="__main__":raise SystemExit(main(sys.argv[1:]))