"""Offline V4 wire contract and provider broker fixture; no live process entry."""
from dataclasses import dataclass,field
from enum import IntEnum
import struct,hmac,hashlib,json,os,sys,time,pathlib
from worker_ipc import (HEADER,MAGIC,ProtocolError,Status,State,Phase,Result,Prompt,parse_login,parse_code,ack,
                        Type as OldType,validate_payload as old_validate)
from offline_lab import Refused
from multi_original_broker import FixtureBroker,BrokerState,MediaUnavailable
from multi_original_iteration import Scope,Ticket,Role,Receipt,MAX_SIZE
from provider_ipc_child import PHASE

LIVE_V4_IPC=False
LIVE_V4_NATIVE_ENABLED=False
MAX_FRAME=4096;MAX_FRAMES=512;MAX_TOTAL=256*1024
MAX_FIRST_STAGE=MAX_SIZE
MAX_CIPHER=16*1024
SESSION_CHUNK=4092
class Type(IntEnum):
    HELLO=1;HELLO_ACK=2;SIGN_IN=3;PROMPT=4;LOGIN_SECRET=5;CODE_SECRET=6;RESULT=7
    CANCEL=13;CLOSE=14;SOURCE=20;SOURCE_RESULT=21;PAGE=22;PAGE_HEADER=23;TICKET=24
    SKIP=25;RECEIPT_ACK=26;FETCH=27;PROOF=28;COMMIT=29;DEFER=30;RESUME=31;RESUME_RESULT=32;CHECKPOINT=33;SAVE_SESSION=34;SAVE_RESULT=35;SESSION_CHUNK=36;RESTORE_BEGIN=37;RESTORE_CHUNK=38;RESTORE_RESULT=39;PAGE_REFUSAL=40;MEDIA_UNAVAILABLE=41
PARENT=frozenset((Type.HELLO,Type.SIGN_IN,Type.LOGIN_SECRET,Type.CODE_SECRET,Type.CANCEL,Type.CLOSE,Type.SOURCE,Type.PAGE,Type.SKIP,Type.FETCH,Type.COMMIT,Type.DEFER,Type.RESUME,Type.SAVE_SESSION,Type.RESTORE_BEGIN,Type.RESTORE_CHUNK))
CHILD=frozenset((Type.HELLO_ACK,Type.PROMPT,Type.RESULT,Type.SOURCE_RESULT,Type.PAGE_HEADER,Type.TICKET,Type.RECEIPT_ACK,Type.PROOF,Type.RESUME_RESULT,Type.CHECKPOINT,Type.SAVE_RESULT,Type.SESSION_CHUNK,Type.RESTORE_RESULT,Type.PAGE_REFUSAL,Type.MEDIA_UNAVAILABLE))
ROLES={Role.STILL:1,Role.VIDEO:2,Role.LIVE_MOTION:3}
UTIS={"public.jpeg":1,"public.png":2,"public.heic":3,"public.heif":4,"com.apple.quicktime-movie":5,"public.mpeg-4":6}
def _bytes32(x):
    if type(x) is not bytes or len(x)!=32 or not any(x):raise ProtocolError("wire commitment")
    return x
@dataclass(frozen=True)
class Grant:
    operation:bytes=field(repr=False)
    epoch:int
    key:bytes=field(repr=False)
    def pack(self):
        if type(self.epoch) is not int or not 0<self.epoch<2**64:raise ProtocolError("epoch")
        return struct.pack("<32sQ32s",_bytes32(self.operation),self.epoch,_bytes32(self.key))
    @classmethod
    def unpack(cls,p):
        if len(p)!=72:raise ProtocolError("hello")
        x=cls(*struct.unpack("<32sQ32s",p));x.pack();return x
def payload(kind,p):
    if type(p) is not bytes or len(p)>MAX_FRAME:raise ProtocolError("frame")
    if kind is Type.HELLO:Grant.unpack(p)
    elif kind in (Type.SOURCE,Type.PAGE):
        if p:raise ProtocolError("payload")
    elif kind in (Type.SIGN_IN,Type.CANCEL,Type.CLOSE,Type.HELLO_ACK,Type.PROMPT,Type.LOGIN_SECRET,Type.CODE_SECRET,Type.RESULT):
        old_validate(OldType(kind.value),p,3)
    elif kind is Type.SOURCE_RESULT:
        if len(p)!=104 or any(not any(p[i:i+32]) for i in (0,32,64)) or struct.unpack("<Q",p[96:])[0]>1_000_000:raise ProtocolError("source")
    elif kind is Type.PAGE_HEADER:
        if len(p)<12:raise ProtocolError("page")
        rank,rows,n,final,gaps,res=struct.unpack("<IHHBB2s",p[:12])
        offered=rows-gaps
        if rank>1_000_000 or rows>16 or final not in (1,2,3) or res!=b"\0"*2 or not offered<=n<=offered*2 or len(p)!=12+98*gaps or (rows==0 and (rank!=0 or final!=2)):raise ProtocolError("page")
        previous=-1
        for offset,why,a,m,g in struct.iter_unpack("<BB32s32s32s",p[12:]):
            if not previous<offset<rows or not 1<=why<=5:raise ProtocolError("gap")
            _bytes32(a);_bytes32(m);_bytes32(g);previous=offset
    elif kind is Type.PAGE_REFUSAL:
        if len(p)!=1 or not 6<=p[0]<=15:raise ProtocolError("page failure")
    elif kind is Type.TICKET:
        if len(p) not in (172,184) or any(not any(p[i:i+32]) for i in (0,32,64,96,128)):raise ProtocolError("ticket")
        size,role,uti,res=struct.unpack("<QBB2s",p[160:172])
        if len(p)==184:
            ms,known,pad=struct.unpack("<qB3s",p[172:])
            if pad!=b"\0"*3 or not ((known==0 and ms==0) or (known==1 and -62135596800000<=ms<253402300800000)):raise ProtocolError("capture date")
        if not 0<size<=MAX_SIZE or role not in (1,2,3) or uti not in (1,2,3,4,5,6) or res!=b"\0"*2 or not ((role==1 and uti in (1,2,3,4)) or (role==2 and uti in (5,6)) or (role==3 and uti==5)):raise ProtocolError("ticket")
    elif kind in (Type.SKIP,Type.COMMIT):
        if len(p)!=64 or not any(p[:32]) or not any(p[32:]):raise ProtocolError("receipt")
    elif kind in (Type.FETCH,Type.MEDIA_UNAVAILABLE):_bytes32(p)
    elif kind in (Type.DEFER,Type.RECEIPT_ACK):
        if len(p)!=36 or not any(p[:32]) or p[32] not in (1,2,3) or p[33:]!=b"\0"*3:raise ProtocolError("decision")
    elif kind in (Type.RESUME,Type.CHECKPOINT):
        if len(p)!=172:raise ProtocolError("checkpoint length")
        if kind is Type.CHECKPOINT:
            from multi_original_iteration import Checkpoint
            Checkpoint.unpack(p)
    elif kind is Type.RESUME_RESULT:
        if len(p)!=8:raise ProtocolError("resume result")
        status,res,rank=struct.unpack("<B3sI",p)
        if status not in (1,2) or res!=b"\0"*3 or rank>1_000_000 or (status==1)!=(rank>0):raise ProtocolError("resume result")
    elif kind is Type.SAVE_SESSION:_bytes32(p)
    elif kind in (Type.SESSION_CHUNK,Type.RESTORE_CHUNK):
        if not 5<=len(p)<=4096:raise ProtocolError("session chunk")
        i,n=struct.unpack("<HH",p[:4])
        if not 1<=n<=5 or i>=n:raise ProtocolError("session chunk index")
    elif kind is Type.SAVE_RESULT:
        if len(p)!=48 or p[0] not in (1,2,3,4) or not (p[1]<=15 or 19<=p[1]<=32) or (p[0]==1 and p[1]) or p[2:4]!=b"\0"*2:raise ProtocolError("save result")
        n,expiry,sha=struct.unpack("<IQ32s",p[4:])
        if p[0]==1:
            if not 0<n<=MAX_CIPHER or not 946684800<=expiry<4102444800 or not any(sha):raise ProtocolError("save metadata")
        elif any(p[4:]):raise ProtocolError("refused save metadata")
    elif kind is Type.RESTORE_BEGIN:
        if len(p)!=172 or any(not any(p[i:i+32]) for i in (0,32,64,96,140)):raise ProtocolError("restore scope")
        n,expiry=struct.unpack("<IQ",p[128:140])
        if not 0<n<=MAX_CIPHER or not 946684800<=expiry<4102444800:raise ProtocolError("restore metadata")
    elif kind is Type.RESTORE_RESULT:
        if len(p)!=4 or p[0] not in (1,2,3,4) or p[1:]!=b"\0"*3:raise ProtocolError("restore result")
    elif kind is Type.PROOF:
        if len(p)!=104 or not any(p[:32]) or not 0<struct.unpack("<Q",p[32:40])[0]<=MAX_FIRST_STAGE or not any(p[40:72]) or not any(p[72:]):raise ProtocolError("proof")
    else:raise ProtocolError("type")
class Channel:
    def __init__(self,read,write,*,parent):
        if type(parent) is not bool:raise ProtocolError("direction")
        self._read=read;self._write=write;self.parent=parent;self.sent=self.received=self.sb=self.rb=0;self.failed=False
    def exact(self,n):
        out=bytearray()
        while len(out)<n:
            b=self._read(n-len(out))
            if type(b) is not bytes or not 0<len(b)<=n-len(out):raise ProtocolError("pipe eof")
            out.extend(b)
        return bytes(out)
    def send(self,k,p=b""):
        if self.failed:raise ProtocolError("closed channel")
        try:
            if type(k) is not Type or k not in (PARENT if self.parent else CHILD):raise ProtocolError("direction")
            payload(k,p);self.sent+=1;self.sb+=HEADER.size+len(p)
            if self.sent>MAX_FRAMES or self.sb>MAX_TOTAL:raise ProtocolError("budget")
            self._write(HEADER.pack(MAGIC,4,int(k),0,self.sent,len(p))+p)
        except BaseException:self.failed=True;raise
    def recv(self):
        if self.failed:raise ProtocolError("closed channel")
        try:
            magic,v,k,res,seq,n=HEADER.unpack(self.exact(HEADER.size))
            if magic!=MAGIC or v!=4 or res or seq!=self.received+1 or seq>MAX_FRAMES or n>MAX_FRAME:raise ProtocolError("header")
            self.rb+=HEADER.size+n
            if self.rb>MAX_TOTAL:raise ProtocolError("budget")
            try:k=Type(k)
            except ValueError:raise ProtocolError("type") from None
            if k not in (CHILD if self.parent else PARENT):raise ProtocolError("direction")
            p=self.exact(n);payload(k,p);self.received=seq;return k,p
        except BaseException:self.failed=True;raise

def page_failure(error):
    # Only a fixed classification crosses the boundary. Never serialize a
    # provider exception or include its URL, fields, headers or IDs.
    if isinstance(error,Refused):
        return {"page shape":6,"page record type":6,"record fields":6,"source identity invalid":6,
                "duplicate record":7,"source changed or budget":7,
                "master reference":8,"orphan masters":8,"unreferenced master":8,
                "source visibility field absent":9,"source visibility field invalid":9,"source visibility not confirmed":9,
                "nonmetadata response":10,"response length budget":11,"response byte/time budget":11,
                "request deadline or count budget":11,"unconsumed metadata grant":12,"unissued page grant":12,
                "page replay":12,"prepared metadata grant refused":12}.get(str(error),13)
    from requests.exceptions import RequestException
    return 14 if isinstance(error,(RequestException,TimeoutError,ConnectionError)) else 15

def send_result(channel,status,state,phase):
    channel.send(Type.RESULT,Result(status,state,phase).pack())
def _url_grant(grant,offer,resource):
    raw=json.dumps(("url-grant-v1",grant.operation.hex(),grant.epoch,offer.token.hex(),resource.url),separators=(",",":")).encode("utf8")
    return hmac.new(grant.key,raw,hashlib.sha256).digest()
def _ticket(grant,offer,resource):
    t=offer.ticket
    date=t.capture_utc_ms
    if date!=resource.capture_utc_ms:raise ProtocolError("capture source mismatch")
    return struct.pack("<32s32s32s32s32sQBB2sqB3s",offer.token,bytes.fromhex(t.asset),bytes.fromhex(t.master),bytes.fromhex(t.generation),_url_grant(grant,offer,resource),t.size,ROLES[t.role],UTIS[t.uti],b"\0"*2,date if date is not None else 0,int(date is not None),b"\0"*3)
class OwnerCancel(Exception):pass
class FixturePromptReader:
    def __init__(self,ch):self.ch=ch;self.phase="account";self.password=None
    def _expect(self,kind):
        k,p=self.ch.recv()
        if k is Type.CANCEL:raise OwnerCancel()
        if k is not kind:raise ProtocolError("input phase")
        return p
    def read(self,prompt,limit,report=lambda _:None):
        if LIVE_V4_IPC:raise Refused("fixture input only")
        if self.phase=="account" and limit==254:
            self.ch.send(Type.PROMPT,bytes((Prompt.LOGIN,)))
            account,password=parse_login(self._expect(Type.LOGIN_SECRET))
            if len(account.encode("utf-16-le"))//2>254 or len(password.encode("utf-16-le"))//2>256:raise Refused("input length")
            self.password=password;self.phase="password";return account
        if self.phase=="password" and limit==256:
            p=self.password;self.password=None;self.phase="code";return p
        if self.phase=="code" and limit==6:
            self.phase="done";self.ch.send(Type.PROMPT,bytes((Prompt.CODE,)))
            return parse_code(self._expect(Type.CODE_SECRET))
        raise Refused("prompt phase")
    def close(self):self.password=None;self.phase="done"

def _save_session(channel,service,grant,scope,entropy,*,restored_type=None):
    from remembered_session_candidate import save_local_candidate
    reasons=[]
    status,expiry,cipher=save_local_candidate(service,grant.key,scope,entropy,owner_authorized=True,restored_type=restored_type,diagnose=reasons.append)
    if int(status)==1:
        if type(cipher) is not bytes or not 0<len(cipher)<=MAX_CIPHER or type(expiry) is not int or not int(time.time())<expiry<4102444800:raise ProtocolError("save result")
        digest=hashlib.sha256(cipher).digest()
        channel.send(Type.SAVE_RESULT,struct.pack("<B3xIQ32s",1,len(cipher),expiry,digest))
        n=(len(cipher)+SESSION_CHUNK-1)//SESSION_CHUNK
        for i in range(n):channel.send(Type.SESSION_CHUNK,struct.pack("<HH",i,n)+cipher[i*SESSION_CHUNK:(i+1)*SESSION_CHUNK])
    else:
        if int(status) not in (2,3,4) or expiry!=0 or cipher!=b"":raise ProtocolError("refused save result")
        channel.send(Type.SAVE_RESULT,struct.pack("<BB2xIQ32s",int(status),int(reasons[0]) if reasons else 0,0,0,b"\0"*32))

def _restore_session(channel,grant,p):
    from remembered_session_candidate import restore_local_candidate,Status as SessionStatus
    a,l,z,entropy,n,expiry,digest=struct.unpack("<32s32s32s32sIQ32s",p)
    expected=Scope(a.hex(),l.hex(),z.hex());count=(n+SESSION_CHUNK-1)//SESSION_CHUNK
    cipher=bytearray()
    try:
        for i in range(count):
            k,raw=channel.recv()
            if k is Type.CANCEL:raise OwnerCancel()
            need=min(SESSION_CHUNK,n-len(cipher))
            if k is not Type.RESTORE_CHUNK or len(raw)!=4+need or raw[:4]!=struct.pack("<HH",i,count):raise ProtocolError("restore chunk")
            cipher.extend(raw[4:])
        if len(cipher)!=n or not hmac.compare_digest(hashlib.sha256(cipher).digest(),digest) or not int(time.time())<expiry<4102444800:
            channel.send(Type.RESTORE_RESULT,struct.pack("<B3x",int(SessionStatus.UNAVAILABLE)));return None,None,None
        status,service,gate=restore_local_candidate(bytes(cipher),grant.key,expected,entropy,owner_authorized=True,expected_expiry=expiry)
        if int(status)==1 and (service is None or gate is None):raise ProtocolError("restore service")
        if int(status)!=1 and (service is not None or gate is not None):raise ProtocolError("failed restore service")
        channel.send(Type.RESTORE_RESULT,struct.pack("<B3x",int(status)))
        return service,gate,expected
    finally:
        for i in range(len(cipher)):cipher[i]=0

def _run_child(channel,pid,stage,*,_parent_held=False):
    """Actual pinned auth callback can be exercised under mock HTTP only.
    Feature-off independent child; never called by production provider main.
    """
    if LIVE_V4_IPC or type(channel) is not Channel or channel.parent:raise Refused("fixture child")
    k,p=channel.recv()
    if k is not Type.HELLO:raise ProtocolError("hello")
    grant=Grant.unpack(p);channel.send(Type.HELLO_ACK,ack(grant.operation,pid))
    k,initial=channel.recv()
    if k is Type.CANCEL:send_result(channel,Status.OK,State.CANCELLED,Phase.CANCELLED);return
    if k not in (Type.SIGN_IN,Type.RESTORE_BEGIN):raise ProtocolError("signin or restore")
    initial_kind=k
    reader=FixturePromptReader(channel);phase="bootstrap"
    def report(p):
        nonlocal phase;phase=p
    def action(service,gate,_report,restored_scope=None):
        if restored_scope is None:send_result(channel,Status.OK,State.READY,Phase.AUTHENTICATED)
        k,_=channel.recv()
        if k is Type.CANCEL:raise OwnerCancel()
        if k is not Type.SOURCE:raise ProtocolError("source")
        _report("count_request")
        broker=FixtureBroker(service=service,gate=gate,binding_key=grant.key,operation=grant.operation,epoch=grant.epoch,stage=stage,_parent_held=_parent_held)
        s=broker.scope
        if restored_scope is not None and s!=restored_scope:raise Refused("restored source mismatch")
        channel.send(Type.SOURCE_RESULT,struct.pack("<32s32s32sQ",bytes.fromhex(s.account),bytes.fromhex(s.library),bytes.fromhex(s.zone),broker.count))
        save_used=False;scan_started=False
        try:
            while True:
                k,p=channel.recv()
                # One optional native-approved save before any PAGE/RESUME,
                # so a later failed transfer or Job timeout does not lose it.
                if k is Type.SAVE_SESSION:
                    if save_used or scan_started:raise ProtocolError("save boundary")
                    save_used=True
                    _save_session(channel,service,grant,s,p,restored_type=type(service) if restored_scope is not None else None)
                    continue
                if k is Type.RESUME:
                    scan_started=True
                    _report("list_request")
                    try:rank=broker.resume(p)
                    except Exception as error:
                        channel.send(Type.PAGE_REFUSAL,bytes([page_failure(error)]))
                        return
                    channel.send(Type.RESUME_RESULT,struct.pack("<B3sI",1 if rank else 2,b"\0"*3,rank))
                    continue
                if k is Type.CANCEL:raise OwnerCancel()
                if k is Type.CLOSE:
                    broker.close();send_result(channel,Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED);return
                if k is not Type.PAGE:raise ProtocolError("page")
                scan_started=True
                _report("list_request")
                try:rank,rows,final,offers=broker.next_page()
                except Exception as error:
                    channel.send(Type.PAGE_REFUSAL,bytes([page_failure(error)]))
                    return
                gaps=broker._plan.gaps if rows else ()
                channel.send(Type.PAGE_HEADER,struct.pack("<IHHBB2x",rank,rows,len(offers),final,len(gaps))+
                             b"".join(g.pack(rank) for g in gaps))
                for offer in offers:
                    resource=broker._plan.resolve_private(offer.ticket)
                    channel.send(Type.TICKET,_ticket(grant,offer,resource))
                for offer in offers:
                    current=broker.next_offer()
                    if current!=offer:raise ProtocolError("page ordering")
                    url_grant=_url_grant(grant,offer,broker._plan.resolve_private(offer.ticket))
                    k,p=channel.recv()
                    if k is Type.CANCEL:raise OwnerCancel()
                    if p[:32]!=offer.token:raise ProtocolError("ticket token")
                    if k is Type.SKIP:
                        broker.skip(offer.token,Receipt(offer.ticket,p[32:].hex(),True));decision=1
                    elif k is Type.DEFER:
                        broker.defer(offer.token);decision=2
                    elif k is Type.FETCH:
                        if offer.ticket.role not in ROLES or offer.ticket.size>MAX_FIRST_STAGE:raise ProtocolError("transport scope")
                        _report("media_request")
                        try:proof=broker.fetch(offer.token)
                        except MediaUnavailable:
                            channel.send(Type.MEDIA_UNAVAILABLE,offer.token)
                            k,p=channel.recv()
                            if k is Type.CANCEL:raise OwnerCancel()
                            if k is not Type.DEFER or p!=offer.token+bytes([3,0,0,0]):raise ProtocolError("unavailable decision")
                            broker.defer(offer.token);decision=2
                        except BaseException:
                            send_result(channel,Status.UNAVAILABLE,State.BLOCKED,Phase.PROVIDER_REFUSED)
                            return
                        else:
                            channel.send(Type.PROOF,struct.pack("<32sQ32s32s",offer.token,proof.size,proof.sha256,url_grant))
                            k,p=channel.recv()
                            if k is Type.CANCEL:raise OwnerCancel()
                            if k is not Type.COMMIT or p[:32]!=offer.token or p[32:]!=proof.sha256:raise ProtocolError("stage commit")
                            broker.ack_stage(offer.token,Receipt(offer.ticket,proof.sha256.hex(),True));decision=3
                    else:raise ProtocolError("ticket decision")
                    channel.send(Type.RECEIPT_ACK,struct.pack("<32sB3s",offer.token,decision,b"\0"*3))
                if rows:channel.send(Type.CHECKPOINT,broker.finish_page(final))
                if final!=1:
                    k,p=channel.recv()
                    if k is Type.SAVE_SESSION:
                        if save_used:raise ProtocolError("save already attempted")
                        save_used=True
                        _save_session(channel,service,grant,s,p,restored_type=type(service) if restored_scope is not None else None)
                        k,p=channel.recv()
                    if k is Type.CANCEL:raise OwnerCancel()
                    if k is not Type.CLOSE:raise ProtocolError("bounded close")
                    broker.close();send_result(channel,Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED);return
        finally:broker.close()
    try:
        from metadata_login_child import _owner_authenticated
        # Same pinned auth callback; fixture-only prompt reader accepts only
        # exact binary native-frame shape. No console/env/password storage.
        if initial_kind is Type.SIGN_IN:
            _owner_authenticated(action,report,reader.read,native_input=reader)
        else:
            import logging
            logging.disable(100)
            from remembered_session_candidate import _close
            service=None
            try:
                service,gate,expected=_restore_session(channel,grant,initial)
                if service is None:return
                action(service,gate,report,restored_scope=expected)
            finally:_close(service)
    except OwnerCancel:send_result(channel,Status.OK,State.CANCELLED,Phase.CANCELLED)
    except BaseException:
        if not channel.failed:
            code=PHASE.get(phase,Phase.__members__.get("DETAIL_"+phase.upper(),Phase.PROVIDER_REFUSED))
            send_result(channel,Status.UNAVAILABLE,State.FAILED,code)
        raise
    finally:reader.close()
def fixture_child(channel,pid,stage):
    if LIVE_V4_NATIVE_ENABLED:raise Refused("fixture entry disabled in active package")
    return _run_child(channel,pid,stage)

def bootstrap_provider():
    # Same exact embedded runtime bootstrap as working V3.
    from metadata_entry import bootstrap
    bootstrap()

def main(argv):
    # No arbitrary path or input. The native parent verifies image, exact tree,
    # AppContainer profile/SID, Job, inherited anonymous handles, held output
    # directory, local owner grant and hard deadline before this entry.
    if not LIVE_V4_NATIVE_ENABLED:return 1
    from inert_container_child import token_is_container
    if len(argv)!=4 or argv[0]!="--reviewed-native-v4-child" or not token_is_container():return 1
    if not all(s.isascii() and s.isdecimal() and 0<len(s)<=20 for s in argv[1:3]):return 1
    runtime=pathlib.Path(__file__).resolve().parent;output=pathlib.Path(argv[3])
    if (not output.is_absolute() or output.name!="output" or runtime.name!="runtime"
        or output.parent!=runtime.parent or not runtime.parent.name.startswith("provider-ipc-live-")):
        return 1
    endpoint=None
    try:
        bootstrap_provider()
        from worker_ipc_winpipe import Endpoint
        # This exact reviewed V4-only child has a matching 1800s native Job.
        # The base V3 module default, auth routes, request/byte/idle limits
        # and separate synthetic entry remain unchanged.
        import prepared_gate
        prepared_gate.MAX_SECONDS=1800
        endpoint=Endpoint(int(argv[1]),int(argv[2]),time.monotonic()+1800)
        _run_child(Channel(endpoint.read,endpoint.write,parent=False),os.getpid(),output,_parent_held=True)
        return 0
    except BaseException:return 1
    finally:
        if endpoint:endpoint.close()
if __name__=="__main__":raise SystemExit(main(sys.argv[1:]))
