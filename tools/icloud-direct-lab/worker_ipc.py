"""Binary IPC V1, offline proof. No live listener, arbitrary paths or URLs."""
from dataclasses import dataclass
from enum import IntEnum
import struct,re,unicodedata,hashlib

LIVE_IPC_ENABLED=False
HEADER=struct.Struct("<4sBBHII")
MAGIC=b"IPX1"; VERSION=1; MAX_FRAME=4096; MAX_FRAMES=64; MAX_TOTAL=65536
MAX_BYTES=16*1024*1024
class ProtocolError(Exception):pass
class Type(IntEnum):
    HELLO=1; HELLO_ACK=2; SIGN_IN=3; PROMPT=4; LOGIN_SECRET=5; CODE_SECRET=6; RESULT=7; STAGE_PROOF=8
    COUNT=10; VALIDATE=11; FETCH=12; CANCEL=13; CLOSE=14
class Prompt(IntEnum):
    LOGIN=1; CODE=2
class Status(IntEnum):
    OK=1; REFUSED=2; UNAVAILABLE=3
class State(IntEnum):
    AUTHENTICATING=1; READY=2; BUSY=3; BLOCKED=4; CLOSING=5; CLOSED=6; CANCELLED=7; EXPIRED=8; FAILED=9
class Phase(IntEnum):
    AUTHENTICATED=1; COUNT=2; SELECTED=3; VERIFIED=4; WRONG_ORDER=5; BLOCKED=6
    CLOSE_ACCEPTED=7; CANCELLED=8; DEADLINE=9; PROVIDER_REFUSED=10; NOT_READY=11
    WRONG_GRANT=12; BOOTSTRAP=13; AUTH_FAILED=14
    DETAIL_ACCOUNT_CONSOLE_ECHO=15
    DETAIL_ACCOUNT_CONSOLE_HANDLES=16
    DETAIL_ACCOUNT_CONSOLE_LINE=17
    DETAIL_ACCOUNT_CONSOLE_PROMPT=18
    DETAIL_ACCOUNT_CONSOLE_READ=19
    DETAIL_ACCOUNT_CONSOLE_RESTORE=20
    DETAIL_ACCOUNT_CONSOLE_VISIBILITY=21
    DETAIL_ACCOUNT_INPUT=22
    DETAIL_ACCOUNT_SHAPE=23
    DETAIL_AUTHENTICATION=24
    DETAIL_BUSY=25
    DETAIL_CHILD_CLEANUP=26
    DETAIL_CHILD_TOKEN=27
    DETAIL_CODE_CONSOLE_ECHO=28
    DETAIL_CODE_CONSOLE_HANDLES=29
    DETAIL_CODE_CONSOLE_LINE=30
    DETAIL_CODE_CONSOLE_PROMPT=31
    DETAIL_CODE_CONSOLE_READ=32
    DETAIL_CODE_CONSOLE_RESTORE=33
    DETAIL_CODE_CONSOLE_VISIBILITY=34
    DETAIL_CODE_INPUT=35
    DETAIL_COUNT_PLAN=36
    DETAIL_COUNT_REQUEST=37
    DETAIL_DEPENDENCY_IMPORT=38
    DETAIL_DISABLED=39
    DETAIL_INDEX_REQUEST=40
    DETAIL_LIST_PLAN=41
    DETAIL_LIST_REQUEST=42
    DETAIL_MEDIA_BYTES=43
    DETAIL_MEDIA_ENCODING=44
    DETAIL_MEDIA_LENGTH=45
    DETAIL_MEDIA_PREPARE=46
    DETAIL_MEDIA_RANGE=47
    DETAIL_MEDIA_RANGE_END=48
    DETAIL_MEDIA_RANGE_MISSING=49
    DETAIL_MEDIA_RANGE_START=50
    DETAIL_MEDIA_RANGE_SYNTAX=51
    DETAIL_MEDIA_RANGE_TOTAL=52
    DETAIL_MEDIA_REQUEST=53
    DETAIL_MEDIA_SHA=54
    DETAIL_MEDIA_STATUS=55
    DETAIL_MEDIA_TRANSPORT=56
    DETAIL_MEDIA_TYPE=57
    DETAIL_PASSWORD_CONSOLE_ECHO=58
    DETAIL_PASSWORD_CONSOLE_HANDLES=59
    DETAIL_PASSWORD_CONSOLE_LINE=60
    DETAIL_PASSWORD_CONSOLE_PROMPT=61
    DETAIL_PASSWORD_CONSOLE_READ=62
    DETAIL_PASSWORD_CONSOLE_RESTORE=63
    DETAIL_PASSWORD_CONSOLE_VISIBILITY=64
    DETAIL_PASSWORD_INPUT=65
    DETAIL_RANK0_ASSET_ISDELETED_ABSENT=66
    DETAIL_RANK0_ASSET_ISDELETED_INVALID=67
    DETAIL_RANK0_ASSET_ISDELETED_TRUE=68
    DETAIL_RANK0_ASSET_ISEXPUNGED_ABSENT=69
    DETAIL_RANK0_ASSET_ISEXPUNGED_INVALID=70
    DETAIL_RANK0_ASSET_ISEXPUNGED_TRUE=71
    DETAIL_RANK0_ASSET_ISHIDDEN_ABSENT=72
    DETAIL_RANK0_ASSET_ISHIDDEN_INVALID=73
    DETAIL_RANK0_ASSET_ISHIDDEN_TRUE=74
    DETAIL_RANK0_CDN=75
    DETAIL_RANK0_CDN_CONTAINER=76
    DETAIL_RANK0_CDN_HEADERS=77
    DETAIL_RANK0_CDN_HOST=78
    DETAIL_RANK0_CDN_PATH=79
    DETAIL_RANK0_CDN_PREPARED_TARGET=80
    DETAIL_RANK0_CDN_QUERY=81
    DETAIL_RANK0_CDN_SCHEME=82
    DETAIL_RANK0_CDN_TEMPLATE=83
    DETAIL_RANK0_CDN_ZONE=84
    DETAIL_RANK0_CHECKSUM=85
    DETAIL_RANK0_IDENTITY=86
    DETAIL_RANK0_LIVE_OR_ALTERNATE=87
    DETAIL_RANK0_MASTER_ISDELETED_ABSENT=88
    DETAIL_RANK0_MASTER_ISDELETED_INVALID=89
    DETAIL_RANK0_MASTER_ISDELETED_TRUE=90
    DETAIL_RANK0_MASTER_ISEXPUNGED_ABSENT=91
    DETAIL_RANK0_MASTER_ISEXPUNGED_INVALID=92
    DETAIL_RANK0_MASTER_ISEXPUNGED_TRUE=93
    DETAIL_RANK0_MASTER_ISHIDDEN_ABSENT=94
    DETAIL_RANK0_MASTER_ISHIDDEN_INVALID=95
    DETAIL_RANK0_MASTER_ISHIDDEN_TRUE=96
    DETAIL_RANK0_MINUTE=97
    DETAIL_RANK0_MINUTE_FIELD=98
    DETAIL_RANK0_NAME=99
    DETAIL_RANK0_NAME_FIELD=100
    DETAIL_RANK0_ORIGINAL_FIELDS=101
    DETAIL_RANK0_SHAPE=102
    DETAIL_RANK0_SIZE=103
    DETAIL_RANK0_TYPE=104
    DETAIL_RANK0_VISIBILITY=105
    DETAIL_REFERENCE=106
    DETAIL_STAGE=107
    DETAIL_UNKNOWN_COMMAND=108
    DETAIL_VERIFICATION=109
    DETAIL_WAIT_BUDGET=110
    DETAIL_WORKER_CLOSED=111
PARENT_TYPES=frozenset((Type.HELLO,Type.SIGN_IN,Type.LOGIN_SECRET,Type.CODE_SECRET,Type.COUNT,Type.VALIDATE,Type.FETCH,Type.CANCEL,Type.CLOSE))
CHILD_TYPES=frozenset((Type.HELLO_ACK,Type.PROMPT,Type.RESULT,Type.STAGE_PROOF))
EMPTY_TYPES=frozenset((Type.SIGN_IN,Type.COUNT,Type.VALIDATE,Type.FETCH,Type.CANCEL,Type.CLOSE))
# No actual media; independent fixture identity used by synthetic child only.
FIXTURE_DATA=b"synthetic-worker-ipc-one-original"

@dataclass(frozen=True)
class Grant:
    operation:bytes
    epoch:int
    size:int
    minute:int
    sha256:bytes
    filename:str
    def validate(self):
        if (type(self.operation) is not bytes or len(self.operation)!=32 or not any(self.operation)
            or type(self.epoch) is not int or not 0<self.epoch<2**64
            or type(self.size) is not int or not 0<self.size<=MAX_BYTES
            or type(self.minute) is not int or self.minute%60000 or not 946684800000<=self.minute<=4102444800000-60000
            or type(self.sha256) is not bytes or len(self.sha256)!=32
            or type(self.filename) is not str or not re.fullmatch(r"[A-Za-z0-9_.-]{1,120}\.(?:jpe?g|heic|heif|png)",self.filename,re.I)
            or ".." in self.filename):raise ProtocolError("grant")
    def pack(self):
        self.validate();name=self.filename.encode("ascii")
        return struct.pack("<32sQIQ32sH",self.operation,self.epoch,self.size,self.minute,self.sha256,len(name))+name
    @staticmethod
    def unpack(raw):
        h=struct.Struct("<32sQIQ32sH")
        if len(raw)<h.size:raise ProtocolError("grant")
        op,epoch,size,minute,sha,n=h.unpack(raw[:h.size])
        if n!=len(raw)-h.size:raise ProtocolError("grant")
        try:name=raw[h.size:].decode("ascii")
        except UnicodeError:raise ProtocolError("grant") from None
        result=Grant(op,epoch,size,minute,sha,name);result.validate();return result

@dataclass(frozen=True)
class ConnectGrant:
    operation:bytes
    epoch:int
    def validate(self):
        if (type(self.operation) is not bytes or len(self.operation)!=32 or not any(self.operation)
            or type(self.epoch) is not int or not 0<self.epoch<2**64):raise ProtocolError("connect grant")
    def pack(self):
        self.validate();return struct.pack("<32sQ",self.operation,self.epoch)
    @staticmethod
    def unpack(raw):
        if len(raw)!=40:raise ProtocolError("connect grant")
        result=ConnectGrant(*struct.unpack("<32sQ",raw));result.validate();return result


def fixture_grant(operation,epoch=1):
    return Grant(operation,epoch,len(FIXTURE_DATA),1798329600000,hashlib.sha256(FIXTURE_DATA).digest(),"IMG_FIXTURE.HEIC")

def ack(operation,pid):
    if type(operation) is not bytes or len(operation)!=32 or type(pid) is not int or not 0<pid<2**32:raise ProtocolError("ack")
    return struct.pack("<32sI",operation,pid)
def check_ack(payload,operation,pid):
    if payload!=ack(operation,pid):raise ProtocolError("child identity")

@dataclass(frozen=True)
class Result:
    status:Status
    state:State
    phase:Phase
    count:int|None=None
    verified:int|None=None
    def pack(self):
        if type(self.status) is not Status or type(self.state) is not State or type(self.phase) is not Phase:raise ProtocolError("result enum")
        if self.count is not None and (self.status is not Status.OK or self.phase is not Phase.COUNT or type(self.count) is not int or not 0<=self.count<=1_000_000):raise ProtocolError("result count")
        if self.verified is not None and (self.status is not Status.OK or self.phase is not Phase.VERIFIED or type(self.verified) is not int or not 0<self.verified<=MAX_BYTES):raise ProtocolError("result bytes")
        if self.status is Status.OK and ((self.phase is Phase.COUNT)!=(self.count is not None) or (self.phase is Phase.VERIFIED)!=(self.verified is not None)):raise ProtocolError("result missing")
        flags=(1 if self.count is not None else 0)|(2 if self.verified is not None else 0)
        return struct.pack("<BBBBIQQ",int(self.status),int(self.state),int(self.phase),flags,0,self.count or 0,self.verified or 0)
    @staticmethod
    def unpack(payload):
        if len(payload)!=24:raise ProtocolError("result length")
        x,y,z,flags,reserved,n,b=struct.unpack("<BBBBIQQ",payload)
        if reserved or flags not in (0,1,2) or (not flags&1 and n) or (not flags&2 and b):raise ProtocolError("result shape")
        try:r=Result(Status(x),State(y),Phase(z),n if flags&1 else None,b if flags&2 else None)
        except ValueError:raise ProtocolError("result enum") from None
        if r.pack()!=payload:raise ProtocolError("result canonical")
        return r

def _text(raw,limit):
    if not 0<len(raw)<=limit*2 or len(raw)%2:raise ProtocolError("secret length")
    try:s=bytes(raw).decode("utf-16-le","strict")
    except UnicodeError:raise ProtocolError("secret encoding") from None
    if not s or any(unicodedata.category(c).startswith("C") for c in s):raise ProtocolError("secret shape")
    return s
def login_secret(account,password):
    # Synthetic encoder only. Real parent should encode native borrowed u16
    # buffers once; no webview string, no logging or immutable-copy guarantee.
    a=account.encode("utf-16-le","strict");b=password.encode("utf-16-le","strict")
    raw=struct.pack("<HH",len(a)//2,len(b)//2)+a+b
    parse_login(raw);return raw
def parse_login(raw):
    if len(raw)<4:raise ProtocolError("login secret")
    a,b=struct.unpack("<HH",raw[:4])
    if not 1<=a<=320 or not 1<=b<=1024 or len(raw)!=4+2*(a+b):raise ProtocolError("login secret")
    return _text(raw[4:4+2*a],320),_text(raw[4+2*a:],1024)
def parse_code(raw):
    if len(raw)!=12:raise ProtocolError("code")
    code=_text(raw,6)
    if not re.fullmatch(r"[0-9]{6}",code):raise ProtocolError("code")
    return code

def validate_payload(kind,payload,version=1):
    if type(payload) is not bytes or len(payload)>MAX_FRAME:raise ProtocolError("frame size")
    if version!=3 and kind is Type.STAGE_PROOF:raise ProtocolError("stage proof version")
    if version==2 and kind in (Type.VALIDATE,Type.FETCH):raise ProtocolError("connect-only operation")
    if kind in EMPTY_TYPES:
        if payload:raise ProtocolError("unexpected payload")
    elif kind is Type.HELLO:(ConnectGrant if version in (2,3) else Grant).unpack(payload)
    elif kind is Type.HELLO_ACK:
        if len(payload)!=36:raise ProtocolError("ack length")
    elif kind is Type.PROMPT:
        if len(payload)!=1 or payload[0] not in (Prompt.LOGIN,Prompt.CODE):raise ProtocolError("prompt")
    elif kind is Type.LOGIN_SECRET:
        # Structural bound only. Decode text AFTER receiver confirms exact
        # prompt phase, never on unsolicited credential frames.
        if len(payload)<4:raise ProtocolError("login secret")
        a,b=struct.unpack("<HH",payload[:4])
        if not 1<=a<=320 or not 1<=b<=1024 or len(payload)!=4+2*(a+b):raise ProtocolError("login secret")
    elif kind is Type.CODE_SECRET:
        if len(payload)!=12:raise ProtocolError("code")
    elif kind is Type.RESULT:Result.unpack(payload)
    elif kind is Type.STAGE_PROOF:
        if len(payload)!=40 or not 0<struct.unpack("<Q",payload[:8])[0]<=MAX_BYTES:raise ProtocolError("stage proof")
    else:raise ProtocolError("frame type")

class Channel:
    """Independent direction sequence and bounded bytes; no resynchronization."""
    def __init__(self,read,write,*,parent,version=1):
        self._read=read;self._write=write;self._send=0;self._recv=0
        self._sent=0;self._received=0;self._parent=parent;self._failed=False
        if type(parent) is not bool or version not in (1,2,3,None) or (version is None and parent):raise ProtocolError("direction/version")
        self.version=version
    def _exact(self,n):
        data=bytearray()
        while len(data)<n:
            part=self._read(n-len(data))
            if type(part) is not bytes or not 0<len(part)<=n-len(data):raise ProtocolError("pipe EOF")
            data.extend(part)
        return bytes(data)
    def send(self,kind,payload=b""):
        if self._failed:raise ProtocolError("closed channel")
        try:
            if type(kind) is not Type or kind not in (PARENT_TYPES if self._parent else CHILD_TYPES):raise ProtocolError("send direction")
            if self.version is None:raise ProtocolError("unnegotiated channel")
            validate_payload(kind,payload,self.version)
            self._send+=1;self._sent+=HEADER.size+len(payload)
            if self._send>MAX_FRAMES or self._sent>MAX_TOTAL:raise ProtocolError("send budget")
            raw=HEADER.pack(MAGIC,self.version,int(kind),0,self._send,len(payload))+payload
            self._write(raw)
        except BaseException:self._failed=True;raise
    def receive(self):
        if self._failed:raise ProtocolError("closed channel")
        try:
            magic,version,t,reserved,seq,n=HEADER.unpack(self._exact(HEADER.size))
            if self.version is None:
                if self._recv or version not in (1,2,3) or t!=int(Type.HELLO):raise ProtocolError("version negotiation")
                self.version=version
            if magic!=MAGIC or version!=self.version or reserved or seq!=self._recv+1 or seq>MAX_FRAMES or n>MAX_FRAME:raise ProtocolError("frame header")
            self._received+=HEADER.size+n
            if self._received>MAX_TOTAL:raise ProtocolError("receive budget")
            try:kind=Type(t)
            except ValueError:raise ProtocolError("frame type") from None
            if kind not in (CHILD_TYPES if self._parent else PARENT_TYPES):raise ProtocolError("receive direction")
            payload=self._exact(n);validate_payload(kind,payload,self.version);self._recv=seq
            return kind,payload
        except BaseException:self._failed=True;raise