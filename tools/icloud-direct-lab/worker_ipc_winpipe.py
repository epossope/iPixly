"""Exact native anonymous pipe handles for synthetic zero-capability IPC."""
import ctypes as c,time
from ctypes import wintypes as w
from worker_ipc import ProtocolError,MAX_FRAME,HEADER
PIPE=3;INHERIT=1;BUFFER=8192
class SA(c.Structure):
    _fields_=[("nLength",w.DWORD),("lpSecurityDescriptor",c.c_void_p),("bInheritHandle",w.BOOL)]

def api():
    k=c.WinDLL("kernel32",use_last_error=True)
    for name,args,rest in [
        ("CreatePipe",[c.POINTER(w.HANDLE),c.POINTER(w.HANDLE),c.POINTER(SA),w.DWORD],w.BOOL),
        ("SetHandleInformation",[w.HANDLE,w.DWORD,w.DWORD],w.BOOL),
        ("GetHandleInformation",[w.HANDLE,c.POINTER(w.DWORD)],w.BOOL),
        ("GetFileType",[w.HANDLE],w.DWORD),
        ("PeekNamedPipe",[w.HANDLE,c.c_void_p,w.DWORD,c.c_void_p,c.POINTER(w.DWORD),c.c_void_p],w.BOOL),
        ("ReadFile",[w.HANDLE,c.c_void_p,w.DWORD,c.POINTER(w.DWORD),c.c_void_p],w.BOOL),
        ("WriteFile",[w.HANDLE,c.c_void_p,w.DWORD,c.POINTER(w.DWORD),c.c_void_p],w.BOOL),
        ("CloseHandle",[w.HANDLE],w.BOOL)]:
        f=getattr(k,name);f.argtypes=args;f.restype=rest
    return k

def checked(k,handle,*,inherit=None):
    if type(handle) is not int or not 0<handle<2**64 or k.GetFileType(handle)!=PIPE:raise ProtocolError("pipe handle")
    flags=w.DWORD()
    if not k.GetHandleInformation(handle,c.byref(flags)):raise ProtocolError("pipe handle flags")
    if inherit is not None and bool(flags.value&INHERIT)!=inherit:raise ProtocolError("pipe inherit flag")

class PipePair:
    # Parent-to-child and child-to-parent: exactly two inheritable child ends.
    def __init__(self):
        self.k=api();self.handles=[]
        try:
            sa=SA(c.sizeof(SA),None,True)
            for _ in range(2):
                r,w_=w.HANDLE(),w.HANDLE()
                if not self.k.CreatePipe(c.byref(r),c.byref(w_),c.byref(sa),BUFFER):raise ProtocolError("pipe create")
                self.handles.extend((r.value,w_.value))
            self.child_read,self.parent_write,self.parent_read,self.child_write=self.handles
            for h in (self.parent_read,self.parent_write):
                if not self.k.SetHandleInformation(h,INHERIT,0):raise ProtocolError("parent pipe inherit")
                checked(self.k,h,inherit=False)
            for h in (self.child_read,self.child_write):checked(self.k,h,inherit=True)
            if len(set(self.handles))!=4:raise ProtocolError("pipe identity")
        except BaseException:self.close();raise
    def close_child_ends(self):
        for h in (self.child_read,self.child_write):
            if h in self.handles:self.k.CloseHandle(h);self.handles.remove(h)
    def close(self):
        for h in self.handles:self.k.CloseHandle(h)
        self.handles.clear()

class Endpoint:
    """Single sequential small-frame pipe. Parent Job is hard timeout authority."""
    def __init__(self,read,write,deadline):
        self.k=api();checked(self.k,read);checked(self.k,write)
        if read==write:raise ProtocolError("pipe endpoints")
        self.rd=read;self.wr=write;self.deadline=deadline
    def read(self,n):
        if not 0<n<=MAX_FRAME+HEADER.size:raise ProtocolError("read budget")
        while time.monotonic()<self.deadline:
            available=w.DWORD()
            if not self.k.PeekNamedPipe(self.rd,None,0,None,c.byref(available),None):raise ProtocolError("pipe closed")
            if available.value:
                want=min(n,available.value);buf=c.create_string_buffer(want);got=w.DWORD()
                if not self.k.ReadFile(self.rd,buf,want,c.byref(got),None) or not 0<got.value<=want:raise ProtocolError("pipe read")
                return buf.raw[:got.value]
            time.sleep(0.005)
        raise ProtocolError("pipe deadline")
    def write(self,raw):
        # One sequential frame <=4112 bytes, pipe buffer 8192; no backlog.
        # Future real runner must also use independent native watchdog Job
        # to terminate peer if it stops reading synchronous anonymous pipe.
        if time.monotonic()>=self.deadline or type(raw) is not bytes or not 0<len(raw)<=MAX_FRAME+HEADER.size:
            raise ProtocolError("write budget")
        sent=w.DWORD();buf=c.create_string_buffer(raw)
        if not self.k.WriteFile(self.wr,buf,len(raw),c.byref(sent),None) or sent.value!=len(raw):
            raise ProtocolError("pipe write")
    def close(self):
        for h in (self.rd,self.wr):self.k.CloseHandle(h)