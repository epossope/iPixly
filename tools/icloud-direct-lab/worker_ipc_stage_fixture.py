"""Synthetic native factory one-stage child. Zero account/network, test only."""
import hashlib, os, pathlib, sys, time
from worker_ipc import Channel, Type, Prompt, Status, State, Phase, Result, Grant, fixture_grant, ack, parse_login, parse_code, ProtocolError, FIXTURE_DATA
from worker_ipc_winpipe import Endpoint
from inert_container_child import token_is_container

def run(channel, output):
    kind, raw = channel.receive()
    if kind is not Type.HELLO: raise ProtocolError("fixture handshake")
    g = Grant.unpack(raw)
    if g != fixture_grant(g.operation, g.epoch): raise ProtocolError("fixture grant")
    channel.send(Type.HELLO_ACK, ack(g.operation, os.getpid()))
    kind, raw = channel.receive()
    if kind is not Type.SIGN_IN or raw: raise ProtocolError("fixture sign-in")
    channel.send(Type.PROMPT, bytes((Prompt.LOGIN,)))
    kind, raw = channel.receive()
    if kind is not Type.LOGIN_SECRET or parse_login(raw) != ("fixture@example.invalid", "synthetic-only"): raise ProtocolError("fixture input")
    del raw
    channel.send(Type.PROMPT, bytes((Prompt.CODE,)))
    kind, raw = channel.receive()
    if kind is not Type.CODE_SECRET or parse_code(raw) != "123456": raise ProtocolError("fixture code")
    del raw
    def result(phase, state=State.READY, **kw): channel.send(Type.RESULT, Result(Status.OK, state, phase, **kw).pack())
    result(Phase.AUTHENTICATED)
    for expected, phase in ((Type.COUNT, Phase.COUNT), (Type.VALIDATE, Phase.SELECTED), (Type.FETCH, Phase.VERIFIED), (Type.CLOSE, Phase.CLOSE_ACCEPTED)):
        kind, raw = channel.receive()
        if kind is not expected or raw: raise ProtocolError("fixture order")
        if kind is Type.COUNT: result(phase, count=42)
        elif kind is Type.VALIDATE: result(phase)
        elif kind is Type.FETCH:
            if len(FIXTURE_DATA) != g.size or hashlib.sha256(FIXTURE_DATA).digest() != g.sha256: raise ProtocolError("fixture hash")
            with (output / "one-original.stage").open("xb") as f:
                f.write(FIXTURE_DATA); f.flush(); os.fsync(f.fileno())
            result(phase, verified=g.size)
        else: result(phase, State.CLOSED)

def main(argv):
    if len(argv) != 4 or argv[0] != "--synthetic-stage-child" or not token_is_container(): return 1
    if not all(s.isascii() and s.isdecimal() and 0 < len(s) <= 20 for s in argv[1:3]): return 1
    runtime = pathlib.Path(__file__).resolve().parent
    output = pathlib.Path(argv[3])
    if not output.is_absolute() or output.name != "output" or runtime.name != "runtime" or output.parent != runtime.parent or not runtime.parent.name.startswith("provider-ipc-fixture-"): return 1
    endpoint = None
    try:
        endpoint = Endpoint(int(argv[1]), int(argv[2]), time.monotonic()+15)
        run(Channel(endpoint.read, endpoint.write, parent=False), output)
        return 0
    except BaseException: return 1
    finally:
        if endpoint: endpoint.close()
if __name__ == "__main__": raise SystemExit(main(sys.argv[1:]))
