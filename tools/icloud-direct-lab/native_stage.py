"""Windows exact held staging boundary for disabled one-original proof.
No profile, process, account, network or archive action in this module.
"""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import os,re,json,hashlib
from offline_lab import Refused
from one_original import MAX_BYTES,MAX_CHUNK

READ_ATTR=0x80
LIST_DIRECTORY=1
GENERIC_READ=0x80000000
DELETE=0x00010000
SHARE_READ=1
SHARE_WRITE=2
OPEN_EXISTING=3
BACKUP_SEMANTICS=0x02000000
OPEN_REPARSE_POINT=0x00200000
REPARSE=0x400
DIRECTORY=0x10
FILE_TYPE_DISK=1
INVALID=c.c_void_p(-1).value
class INFO(c.Structure):
    _fields_=[("attributes",w.DWORD),("creation",w.FILETIME),("access",w.FILETIME),
              ("write",w.FILETIME),("volume",w.DWORD),("size_hi",w.DWORD),("size_lo",w.DWORD),
              ("links",w.DWORD),("index_hi",w.DWORD),("index_lo",w.DWORD)]
class DISPOSITION(c.Structure):_fields_=[("delete",w.BOOL)]

def api():
    k=c.WinDLL("kernel32",use_last_error=True)
    for name,args,rest in (
        ("CreateFileW",[w.LPCWSTR,w.DWORD,w.DWORD,c.c_void_p,w.DWORD,w.DWORD,w.HANDLE],w.HANDLE),
        ("GetFileInformationByHandle",[w.HANDLE,c.POINTER(INFO)],w.BOOL),
        ("GetFinalPathNameByHandleW",[w.HANDLE,w.LPWSTR,w.DWORD,w.DWORD],w.DWORD),
        ("GetFileType",[w.HANDLE],w.DWORD),
        ("ReadFile",[w.HANDLE,c.c_void_p,w.DWORD,c.POINTER(w.DWORD),c.c_void_p],w.BOOL),
        ("SetFilePointerEx",[w.HANDLE,c.c_longlong,c.POINTER(c.c_longlong),w.DWORD],w.BOOL),
        ("SetFileInformationByHandle",[w.HANDLE,c.c_int,c.c_void_p,w.DWORD],w.BOOL),
        ("CloseHandle",[w.HANDLE],w.BOOL),
    ):
        f=getattr(k,name);f.argtypes=args;f.restype=rest
    return k

def lexical_local(path):
    p=Path(path)
    if not p.is_absolute() or not re.fullmatch(r"[A-Za-z]:",p.drive) or p.anchor!=p.drive+"\\":
        raise Refused("local absolute stage required")
    for name in p.parts[1:]:
        if name in (".","..") or name.endswith((" ",".")) or ":" in name or any(ord(x)<32 for x in name):
            raise Refused("unsafe stage component")
    return p

def identity(info):return (info.volume,info.index_hi,info.index_lo)
def size(info):return (info.size_hi<<32)|info.size_lo

def final_path(k,h):
    buf=c.create_unicode_buffer(32768)
    n=k.GetFinalPathNameByHandleW(h,buf,len(buf),0)
    if not 0<n<len(buf) or not buf.value.startswith("\\\\?\\"):
        raise Refused("held final path unavailable")
    value=buf.value[4:]
    return lexical_local(value)

def same_path(a,b):
    return os.path.normcase(os.path.normpath(str(a)))==os.path.normcase(os.path.normpath(str(b)))

class Handle:
    def __init__(self,path,*,directory=False,delete=False):
        self.path=lexical_local(path);self.k=api();self.h=None
        access=(READ_ATTR|LIST_DIRECTORY) if directory else (GENERIC_READ|(DELETE if delete else 0))
        share=SHARE_READ|SHARE_WRITE if directory else SHARE_READ
        flags=OPEN_REPARSE_POINT|(BACKUP_SEMANTICS if directory else 0)
        self.h=self.k.CreateFileW(str(self.path),access,share,None,OPEN_EXISTING,flags,None)
        if not self.h or self.h==INVALID:self.h=None;raise Refused("exact stage handle refused")
        try:
            self.initial=self.info()
            if bool(self.initial.attributes&DIRECTORY)!=directory or self.initial.attributes&REPARSE:
                raise Refused("linked or wrong stage object")
            if self.k.GetFileType(self.h)!=FILE_TYPE_DISK or not same_path(final_path(self.k,self.h),self.path):
                raise Refused("stage final path mismatch")
            if not directory and self.initial.links!=1:raise Refused("linked stage file")
        except BaseException:self.close();raise
    def info(self):
        if not self.h:raise Refused("stage handle closed")
        i=INFO()
        if not self.k.GetFileInformationByHandle(self.h,c.byref(i)):raise Refused("stage info unavailable")
        return i
    def verify(self,*,file=False):
        i=self.info()
        if identity(i)!=identity(self.initial) or i.attributes&REPARSE or not same_path(final_path(self.k,self.h),self.path):
            raise Refused("stage object changed")
        if file and (i.attributes&DIRECTORY or i.links!=1):raise Refused("stage file linked or changed")
        return i
    def read(self,limit):
        before=self.verify(file=True)
        n=size(before)
        if not 0<n<=limit:raise Refused("stage file length budget")
        if not self.k.SetFilePointerEx(self.h,0,None,0):raise Refused("stage seek failed")
        out=bytearray();buf=c.create_string_buffer(MAX_CHUNK)
        while len(out)<n:
            got=w.DWORD();wanted=min(MAX_CHUNK,n-len(out))
            if not self.k.ReadFile(self.h,buf,wanted,c.byref(got),None) or not 0<got.value<=wanted:
                raise Refused("stage read failed")
            out.extend(buf.raw[:got.value])
        got=w.DWORD()
        if not self.k.ReadFile(self.h,buf,1,c.byref(got),None) or got.value:
            raise Refused("stage trailing bytes")
        if size(self.verify(file=True))!=n:raise Refused("stage length changed")
        return bytes(out)
    def delete_exact(self):
        self.verify(file=True)
        disposition=DISPOSITION(1)
        if not self.k.SetFileInformationByHandle(self.h,4,c.byref(disposition),c.sizeof(disposition)):
            raise Refused("exact stage cleanup refused")
    def close(self):
        if self.h:self.k.CloseHandle(self.h);self.h=None
    def __enter__(self):return self
    def __exit__(self,*_):self.close()

class HeldDirectory:
    """Root->leaf held handles, no FILE_SHARE_DELETE; no child path traversal."""
    def __init__(self,run,name):
        self.run=lexical_local(run)
        if name not in ("output","runtime","reference-input"):raise Refused("unexpected stage subdirectory")
        self.path=self.run/name;self.handles=[]
        try:
            for p in (*reversed(self.path.parents),self.path):
                self.handles.append(Handle(p,directory=True))
            self.verify()
        except BaseException:self.close();raise
    def verify(self):
        for h in self.handles:h.verify()
        return self.handles[-1].initial.volume
    def names(self):
        self.verify()
        with os.scandir(self.path) as entries:
            found=set()
            for entry in entries:
                if len(found)>=3 or entry.name in found:raise Refused("unexpected stage entries")
                found.add(entry.name)
        self.verify()
        return found
    def file(self,name):
        if not ((self.path.name=="output" and name in ("one-original.stage","aggregate.json","session-shape.json")) or
                (self.path.name=="reference-input" and name=="owner-reference.json")):
            raise Refused("unexpected stage file")
        volume=self.verify()
        h=Handle(self.path/name,delete=True)
        if h.initial.volume!=volume:
            h.close();raise Refused("stage file volume mismatch")
        return h
    def close(self):
        for h in reversed(self.handles):h.close()
        self.handles.clear()
    def __enter__(self):return self
    def __exit__(self,*_):self.close()

def exact_object(pairs):
    result={}
    for k,v in pairs:
        if k in result:raise Refused("duplicate aggregate field")
        result[k]=v
    return result

def verify_and_discard_synthetic_output(held,reference,exit_code):
    """After exact child process exit only. No unverified/path-based deletion."""
    reference.validate()
    if exit_code!=0 or held.names()!={"one-original.stage","aggregate.json"}:
        raise Refused("unexpected child output")
    with held.file("aggregate.json") as result,held.file("one-original.stage") as media:
        try:obj=json.loads(result.read(1024).decode("utf8"),object_pairs_hook=exact_object)
        except (ValueError,UnicodeError):raise Refused("invalid aggregate") from None
        if (type(obj) is not dict or set(obj)!={"status","verified_original_bytes","sha256_match"} or
            obj["status"]!="ok" or type(obj["verified_original_bytes"]) is not int or
            obj["verified_original_bytes"]!=reference.size or obj["sha256_match"] is not True):
            raise Refused("invalid aggregate shape")
        data=media.read(min(reference.size,MAX_BYTES))
        if len(data)!=reference.size or hashlib.sha256(data).hexdigest()!=reference.sha256:
            raise Refused("held original hash mismatch")
        if held.names()!={"one-original.stage","aggregate.json"}:
            raise Refused("stage entries changed")
        # This synthetic runner intentionally discards only verified own artifacts.
        media.delete_exact();result.delete_exact()
    if held.names():raise Refused("stage cleanup unconfirmed")
    return {"status":"ok","verified_original_bytes":reference.size,"sha256_match":True,"cleanup":True}

class RetainedProof:
    """Keep parent verified files held until final outcome. No deletion on success."""
    def __init__(self,held,reference,exit_code):
        self.media=None;self.aggregate=None;self.held=held;reference.validate()
        if exit_code!=0 or held.names()!={"one-original.stage","aggregate.json"}:
            raise Refused("unexpected child output")
        try:
            self.aggregate=held.file("aggregate.json");self.media=held.file("one-original.stage")
            obj=json.loads(self.aggregate.read(1024).decode("utf8"),object_pairs_hook=exact_object)
            if (type(obj) is not dict or set(obj)!={"status","verified_original_bytes","sha256_match"} or
                obj["status"]!="ok" or type(obj["verified_original_bytes"]) is not int or
                obj["verified_original_bytes"]!=reference.size or obj["sha256_match"] is not True):
                raise Refused("invalid aggregate shape")
            data=self.media.read(min(reference.size,MAX_BYTES))
            if len(data)!=reference.size or hashlib.sha256(data).hexdigest()!=reference.sha256:
                raise Refused("held original hash mismatch")
            if held.names()!={"one-original.stage","aggregate.json"}:raise Refused("stage entries changed")
            self.result={"status":"ok","verified_original_bytes":reference.size,"sha256_match":True}
        except BaseException:self.close();raise
    def close(self):
        if self.media:self.media.close();self.media=None
        if self.aggregate:self.aggregate.close();self.aggregate=None
    def __enter__(self):return self
    def __exit__(self,*_):self.close()