"""Synthetic-only remembered session material; stdlib and OS DPAPI only."""
import ctypes as c
from ctypes import wintypes as w
import hashlib,hmac,struct,time
from worker_ipc import ProtocolError
MAGIC=b"IPXSMT02";ENVELOPE=b"IPXSME01";HEADER=struct.Struct("<8sBQQ96sHHB");COOKIE=struct.Struct("<BQBBH")
CLIENT=b"auth-11111111-1111-1111-1111-111111111111";TOKEN=b"fixture-header-token"
MAX_CIPHER=16*1024;MAX_PLAIN=12*1024;CHUNK=4092
def material(scope,issued):
    if type(scope) is not bytes or len(scope)!=96 or any(not any(scope[i:i+32]) for i in (0,32,64)) or type(issued) is not int or not 946684800<=issued<4102354800:
        raise ProtocolError("fixture scope/time")
    expiry=issued+90000
    data=bytearray(HEADER.pack(MAGIC,1,issued,expiry,scope,len(CLIENT),len(TOKEN),3));data.extend(CLIENT);data.extend(TOKEN)
    for i in range(1,4):
        value=("fixture-cookie-"+str(i)).encode("ascii");data.extend(COOKIE.pack(i,expiry,7,0,len(value)));data.extend(value)
    return data,expiry
class Blob(c.Structure):_fields_=[("len",w.DWORD),("data",c.POINTER(c.c_ubyte))]
def dpapi(data,entropy,protect):
    if type(entropy) is not bytes or len(entropy)!=32 or not any(entropy) or not 0<len(data)<=(MAX_PLAIN+44 if protect else MAX_CIPHER):raise ProtocolError("fixture DPAPI bounds")
    db=(c.c_ubyte*len(data)).from_buffer_copy(data);eb=(c.c_ubyte*32).from_buffer_copy(entropy)
    i=Blob(len(data),db);e=Blob(32,eb);o=Blob()
    a=c.WinDLL("crypt32",use_last_error=True);k=c.WinDLL("kernel32",use_last_error=True)
    a.CryptProtectData.argtypes=[c.POINTER(Blob),w.LPCWSTR,c.POINTER(Blob),c.c_void_p,c.c_void_p,w.DWORD,c.POINTER(Blob)];a.CryptProtectData.restype=w.BOOL
    a.CryptUnprotectData.argtypes=[c.POINTER(Blob),c.c_void_p,c.POINTER(Blob),c.c_void_p,c.c_void_p,w.DWORD,c.POINTER(Blob)];a.CryptUnprotectData.restype=w.BOOL
    k.LocalFree.argtypes=[c.c_void_p];k.LocalFree.restype=c.c_void_p
    try:
        fn=a.CryptProtectData if protect else a.CryptUnprotectData
        if not fn(c.byref(i),None,c.byref(e),None,None,1,c.byref(o)):raise ProtocolError("fixture DPAPI unavailable")
        if not o.data or not 0<o.len<=(MAX_CIPHER if protect else MAX_PLAIN+44):raise ProtocolError("fixture DPAPI bounds")
        return c.string_at(o.data,o.len) if protect else bytearray((c.c_ubyte*o.len).from_address(c.addressof(o.data.contents)))
    finally:
        c.memset(db,0,len(db));c.memset(eb,0,32)
        if o.data:
            if not protect:c.memset(o.data,0,o.len)
            k.LocalFree(o.data)
def seal(scope,entropy):
    data,expiry=material(scope,int(time.time()));plain=bytearray(ENVELOPE+entropy+struct.pack("<I",len(data)));plain.extend(data)
    try:return expiry,dpapi(plain,entropy,True)
    finally:
        for x in (data,plain):
            for i in range(len(x)):x[i]=0
def verify(cipher,scope,entropy,expiry):
    now=int(time.time())
    if not now<expiry<4102444800:return False
    plain=None;expected=None
    try:
        plain=dpapi(cipher,entropy,False)
        if len(plain)<44+HEADER.size or plain[:8]!=ENVELOPE or not hmac.compare_digest(plain[8:40],entropy) or struct.unpack("<I",plain[40:44])[0]!=len(plain)-44:return False
        magic,profile,issued,expires,raw_scope,cl,tl,n=HEADER.unpack_from(plain,44)
        if magic!=MAGIC or profile!=1 or n!=3 or expires!=expiry or issued>now or not hmac.compare_digest(raw_scope,scope):return False
        expected,want_expiry=material(scope,issued)
        return want_expiry==expiry and hmac.compare_digest(memoryview(plain)[44:],expected)
    except (ProtocolError,ValueError,struct.error):return False
    finally:
        for x in (plain,expected):
            if x is not None:
                for i in range(len(x)):x[i]=0
