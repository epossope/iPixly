"""Distinct zero-network V4 native fixture child. No Apple/provider modules."""
import ctypes as c
from ctypes import wintypes as w
import hashlib,hmac,json,os,pathlib,stat,struct,sys,time
from worker_ipc import HEADER,MAGIC,Type as OldType,Result,Status,State,Phase,Prompt,ProtocolError,parse_login,parse_code,ack,validate_payload as old_validate
from worker_ipc_winpipe import Endpoint
from multi_fixture_media import resources
from fixture_session_material import seal,verify,MAX_CIPHER,CHUNK

COUNT=65;PAGE_ROWS=16;MAX_PAGES=4;MAX_FRAME=4096;MAX_FRAMES=512;MAX_TOTAL=256*1024
ROLES={1:"original_still",2:"original_video",3:"original_live_motion"}
UTIS={1:"public.jpeg",2:"public.png",3:"public.heic",4:"public.heif",5:"com.apple.quicktime-movie"}
PARENT={1,3,5,6,13,14,20,22,25,27,29,30,31,34,37,38}
CHILD={2,4,7,21,23,24,26,28,32,33,35,36,39}
CHECKPOINT=struct.Struct("<32s32s32sQI32s32s")
def _mac(key,*parts):return hmac.new(key,json.dumps(parts,ensure_ascii=False,separators=(",",":")).encode("utf8"),hashlib.sha256).digest()
def _nonzero(raw):return type(raw) is bytes and len(raw)==32 and any(raw)
def _guard(event,args):
    if event.startswith("socket.") or event in ("subprocess.Popen","os.system","os.startfile"):
        raise PermissionError("synthetic fixture has no network/process capability")
sys.addaudithook(_guard)

def zero_capability_container():
    k=c.WinDLL("kernel32",use_last_error=True);a=c.WinDLL("advapi32",use_last_error=True)
    k.GetCurrentProcess.restype=w.HANDLE;k.CloseHandle.argtypes=[w.HANDLE];k.CloseHandle.restype=w.BOOL
    a.OpenProcessToken.argtypes=[w.HANDLE,w.DWORD,c.POINTER(w.HANDLE)];a.OpenProcessToken.restype=w.BOOL
    a.GetTokenInformation.argtypes=[w.HANDLE,c.c_int,c.c_void_p,w.DWORD,c.POINTER(w.DWORD)];a.GetTokenInformation.restype=w.BOOL
    token=w.HANDLE();size=w.DWORD();value=w.DWORD()
    if not a.OpenProcessToken(k.GetCurrentProcess(),8,c.byref(token)):return False
    try:
        if not a.GetTokenInformation(token,29,c.byref(value),c.sizeof(value),c.byref(size)) or value.value!=1:return False
        size=w.DWORD()
        a.GetTokenInformation(token,30,None,0,c.byref(size))
        if not 4<=size.value<=4096:return False
        buf=c.create_string_buffer(size.value)
        if not a.GetTokenInformation(token,30,buf,size.value,c.byref(size)):return False
        return int.from_bytes(buf.raw[:4],"little")==0
    finally:k.CloseHandle(token)

class Channel:
    def __init__(self,read,write):self.read=read;self.write=write;self.sent=self.received=self.sb=self.rb=0;self.failed=False
    def exact(self,n):
        out=bytearray()
        while len(out)<n:
            b=self.read(n-len(out))
            if type(b) is not bytes or not 0<len(b)<=n-len(out):raise ProtocolError("pipe eof")
            out.extend(b)
        return bytes(out)
    def recv(self):
        if self.failed:raise ProtocolError("closed")
        try:
            magic,version,k,res,seq,n=HEADER.unpack(self.exact(HEADER.size))
            if magic!=MAGIC or version!=4 or res or k not in PARENT or seq!=self.received+1 or seq>MAX_FRAMES or n>MAX_FRAME:raise ProtocolError("frame")
            self.rb+=HEADER.size+n
            if self.rb>MAX_TOTAL:raise ProtocolError("budget")
            p=self.exact(n);self.received=seq
            if k==1:
                if len(p)!=72 or not _nonzero(p[:32]) or not _nonzero(p[40:]) or not int.from_bytes(p[32:40],"little"):raise ProtocolError("hello")
            elif k in (3,5,6,13,14):old_validate(OldType(k),p,3)
            elif k in (20,22):
                if p:raise ProtocolError("empty")
            elif k in (25,29):
                if len(p)!=64 or not _nonzero(p[:32]) or not _nonzero(p[32:]):raise ProtocolError("receipt")
            elif k==27:
                if not _nonzero(p):raise ProtocolError("token")
            elif k==30:
                if len(p)!=36 or not _nonzero(p[:32]) or p[32] not in (1,2,3) or p[33:]!=b"\0"*3:raise ProtocolError("defer")
            elif k==31:
                if len(p)!=172:raise ProtocolError("checkpoint")
            elif k==34:
                if not _nonzero(p):raise ProtocolError("save entropy")
            elif k==37:
                if len(p)!=172 or any(not any(p[i:i+32]) for i in (0,32,64,96,140)):raise ProtocolError("restore metadata")
                size,expiry=struct.unpack("<IQ",p[128:140])
                if not 0<size<=MAX_CIPHER or not 946684800<=expiry<4102444800:raise ProtocolError("restore metadata")
            elif k==38:
                if not 5<=len(p)<=4096:raise ProtocolError("restore chunk")
                i,n=struct.unpack("<HH",p[:4])
                if not 1<=n<=5 or i>=n:raise ProtocolError("restore chunk")
            return k,p
        except BaseException:self.failed=True;raise
    def send(self,k,p=b""):
        if self.failed:raise ProtocolError("closed")
        try:
            if k not in CHILD or type(p) is not bytes or len(p)>MAX_FRAME:raise ProtocolError("send")
            self.sent+=1;self.sb+=HEADER.size+len(p)
            if self.sent>MAX_FRAMES or self.sb>MAX_TOTAL:raise ProtocolError("send budget")
            self.write(HEADER.pack(MAGIC,4,k,0,self.sent,len(p))+p)
        except BaseException:self.failed=True;raise

class Fixture:
    def __init__(self,key,operation,epoch):
        self.key=key;self.op=operation;self.epoch=epoch
        self.account=hmac.new(key,b"iPixly apple-account v1\0"+b"777777777",hashlib.sha256).digest()
        self.library=_mac(key,"library-v1",self.account.hex(),"com.apple.photos.cloud","production","private")
        self.zone=_mac(key,"zone-v1",self.library.hex(),"PrimarySync")
    def items(self,rank):
        aid=_mac(self.key,"asset-v1",self.account.hex(),self.zone.hex(),f"synthetic-CPLAsset-{rank:03d}")
        mid=_mac(self.key,"master-v1",self.account.hex(),self.zone.hex(),f"synthetic-CPLMaster-{rank:03d}")
        out=[]
        for role,uti,data in resources(rank):
            generation=_mac(self.key,"generation-v1",aid.hex(),mid.hex(),f"synthetic-asset-gen-{rank:03d}",f"synthetic-master-gen-{rank:03d}",ROLES[role],UTIS[uti],len(data),f"synthetic-opaque-{rank:03d}-{role}")
            token=_mac(self.key,"fixture-token-v1",self.op.hex(),self.epoch,rank,role)
            urlgrant=_mac(self.key,"url-grant-v1",self.op.hex(),self.epoch,token.hex(),f"https://fixture.invalid/synthetic/{rank}/{role}")
            out.append((aid,mid,generation,token,urlgrant,role,uti,data))
        return out
    def boundary(self,rank):
        rows=self.items(rank);asset=rows[0][0]
        details=sorted((mid.hex(),gen.hex(),ROLES[role],len(data),UTIS[uti]) for _,mid,gen,_,_,role,uti,data in rows)
        return _mac(self.key,"boundary-v1",self.account.hex(),self.library.hex(),self.zone.hex(),rank,asset.hex(),details)
    def checkpoint(self,rank):
        if not 0<rank<=COUNT:raise ProtocolError("checkpoint rank")
        boundary=self.boundary(rank-1)
        mac=_mac(self.key,"checkpoint-v1",self.account.hex(),self.library.hex(),self.zone.hex(),COUNT,rank,boundary.hex())
        return CHECKPOINT.pack(self.account,self.library,self.zone,COUNT,rank,boundary,mac)
    def resume(self,raw):
        try:a,l,z,count,rank,boundary,mac=CHECKPOINT.unpack(raw)
        except struct.error:return 0
        if (a,l,z,count)!=(self.account,self.library,self.zone,COUNT) or not 0<rank<COUNT:return 0
        return rank if hmac.compare_digest(raw,self.checkpoint(rank)) else 0

def _result(ch,status,state,phase):ch.send(7,Result(status,state,phase).pack())
class Cancelled(Exception):pass
def _recv(ch,expected):
    k,p=ch.recv()
    if k==13:raise Cancelled()
    if k!=expected:raise ProtocolError("operation order")
    return p
def _stage(out,data):
    out=pathlib.Path(out);s=out.lstat()
    if not out.is_absolute() or out.name!="output" or not stat.S_ISDIR(s.st_mode) or stat.S_ISLNK(s.st_mode) or getattr(s,"st_file_attributes",0)&0x400 or any(out.iterdir()):
        raise ProtocolError("fixture stage")
    target=out/"one-original.stage";created=None
    try:
        with target.open("x+b") as f:
            created=os.fstat(f.fileno())
            if not stat.S_ISREG(created.st_mode) or created.st_nlink!=1 or f.write(data)!=len(data):raise ProtocolError("stage write")
            f.flush();os.fsync(f.fileno());after=os.fstat(f.fileno())
            if not os.path.samestat(created,after) or after.st_size!=len(data) or after.st_nlink!=1 or not os.path.samestat(s,out.lstat()):raise ProtocolError("stage identity")
        final=target.lstat()
        if not os.path.samestat(created,final) or final.st_nlink!=1:raise ProtocolError("stage name")
        return hashlib.sha256(data).digest()
    except BaseException:
        if created is not None:
            try:
                now=target.lstat()
                if os.path.samestat(created,now) and now.st_nlink==1 and os.path.samestat(s,out.lstat()) and not stat.S_ISLNK(now.st_mode):target.unlink()
            except OSError:pass
        raise
def _save(ch,f,entropy):
    if f.op==bytes([3])*32:
        ch.send(35,struct.pack("<B3xIQ32s",2,0,0,b"\0"*32));return
    try:expiry,cipher=seal(f.account+f.library+f.zone,entropy)
    except ProtocolError:
        ch.send(35,struct.pack("<B3xIQ32s",4,0,0,b"\0"*32));return
    digest=hashlib.sha256(cipher).digest()
    ch.send(35,struct.pack("<B3xIQ32s",1,len(cipher),expiry,digest))
    n=(len(cipher)+CHUNK-1)//CHUNK
    for i in range(n):ch.send(36,struct.pack("<HH",i,n)+cipher[i*CHUNK:(i+1)*CHUNK])
def _restore(ch,f,p):
    a,l,z,entropy,size,expiry,digest=struct.unpack("<32s32s32s32sIQ32s",p)
    n=(size+CHUNK-1)//CHUNK;cipher=bytearray()
    try:
        for i in range(n):
            raw=_recv(ch,38);need=min(CHUNK,size-len(cipher))
            if len(raw)!=need+4 or raw[:4]!=struct.pack("<HH",i,n):raise ProtocolError("fixture restore chunk")
            cipher.extend(raw[4:])
        ok=(a,l,z)==(f.account,f.library,f.zone) and len(cipher)==size and hmac.compare_digest(hashlib.sha256(cipher).digest(),digest) and verify(bytes(cipher),a+l+z,entropy,expiry)
        ch.send(39,struct.pack("<B3x",1 if ok else 3));return ok
    finally:
        for i in range(len(cipher)):cipher[i]=0
def run_fixture(ch,pid,out):
    try:
        raw=_recv(ch,1);op,epoch,key=struct.unpack("<32sQ32s",raw)
        ch.send(2,ack(op,pid));f=Fixture(key,op,epoch)
        kind,initial=ch.recv()
        if kind==13:raise Cancelled()
        if kind==37:
            if not _restore(ch,f,initial):return
        elif kind==3:
            ch.send(4,bytes((Prompt.LOGIN,)));account,password=parse_login(_recv(ch,5))
            if account!="synthetic@example.invalid" or password!="synthetic-only":raise ProtocolError("fixture login only")
            del account,password
            ch.send(4,bytes((Prompt.CODE,)))
            if parse_code(_recv(ch,6))!="123456":raise ProtocolError("fixture code only")
            _result(ch,Status.OK,State.READY,Phase.AUTHENTICATED)
        else:raise ProtocolError("fixture auth mode")
        _recv(ch,20);ch.send(21,struct.pack("<32s32s32sQ",f.account,f.library,f.zone,COUNT))
        cursor=0;pages=0;save_used=False;k,p=ch.recv()
        if k==34:
            save_used=True;_save(ch,f,p);k,p=ch.recv()
        if k==31:
            cursor=f.resume(p);ch.send(32,struct.pack("<B3sI",1 if cursor else 2,b"\0"*3,cursor));k,p=ch.recv()
        while True:
            if k==13:raise Cancelled()
            if k==14:_result(ch,Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED);return
            if k!=22 or cursor>=COUNT or pages>=MAX_PAGES:raise ProtocolError("fixture page")
            rows=min(PAGE_ROWS,COUNT-cursor);end=cursor+rows;pages+=1
            offers=[];dates={}
            for rank in range(cursor,end):
                items=f.items(rank);offers.extend(items)
                dates[items[0][0]]=None if rank==2 else (0 if rank==0 else -86400000 if rank==1 else 1577836800000+rank)
            final=2 if end==COUNT else (3 if pages==MAX_PAGES else 1)
            ch.send(23,struct.pack("<IHHB3s",cursor,rows,len(offers),final,b"\0"*3))
            for aid,mid,gen,token,urlgrant,role,uti,data in offers:
                date=dates[aid]
                ch.send(24,struct.pack("<32s32s32s32s32sQBB2sqB3s",token,aid,mid,gen,urlgrant,len(data),role,uti,b"\0"*2,date if date is not None else 0,int(date is not None),b"\0"*3))
            for aid,mid,gen,token,urlgrant,role,uti,data in offers:
                k,p=ch.recv()
                if k==13:raise Cancelled()
                if p[:32]!=token:raise ProtocolError("fixture token")
                sha=hashlib.sha256(data).digest()
                if k==25:
                    if not hmac.compare_digest(p[32:],sha):raise ProtocolError("fixture receipt SHA")
                    decision=1
                elif k==30:decision=2
                elif k==27:
                    if _stage(out,data)!=sha:raise ProtocolError("fixture stage proof")
                    ch.send(28,struct.pack("<32sQ32s32s",token,len(data),sha,urlgrant))
                    p=_recv(ch,29)
                    if p!=token+sha or any(pathlib.Path(out).iterdir()):raise ProtocolError("fixture commit")
                    decision=3
                else:raise ProtocolError("fixture decision")
                ch.send(26,struct.pack("<32sB3s",token,decision,b"\0"*3))
            cursor=end;ch.send(33,f.checkpoint(cursor));k,p=ch.recv()
            if final!=1:
                if k==34:
                    if save_used:raise ProtocolError("fixture save already attempted")
                    save_used=True;_save(ch,f,p);k,p=ch.recv()
                if k not in (13,14):raise ProtocolError("fixture window end")
    except Cancelled:_result(ch,Status.OK,State.CANCELLED,Phase.CANCELLED)

def main(argv):
    if len(argv)!=4 or argv[0]!="--reviewed-synthetic-remember-child" or not zero_capability_container():return 1
    if not all(s.isascii() and s.isdecimal() and 0<len(s)<=20 for s in argv[1:3]):return 1
    runtime=pathlib.Path(__file__).resolve().parent;out=pathlib.Path(argv[3])
    if (not out.is_absolute() or out.name!="output" or runtime.name!="runtime" or out.parent!=runtime.parent
        or not runtime.parent.name.startswith("provider-ipc-fixture-")):return 1
    endpoint=None
    try:
        endpoint=Endpoint(int(argv[1]),int(argv[2]),time.monotonic()+300)
        run_fixture(Channel(endpoint.read,endpoint.write),os.getpid(),out);return 0
    except BaseException:return 1
    finally:
        if endpoint:endpoint.close()
if __name__=="__main__":raise SystemExit(main(sys.argv[1:]))
