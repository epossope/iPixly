"""Native Windows Job Object containment primitive; deliberately no launcher.
Only caller-owned suspended process could be assigned later. A Job Object
does not protect filesystem/network; no account execution without OS isolation.
"""
import ctypes as c
from ctypes import wintypes as w
import time
from offline_lab import Refused

KILL_ON_CLOSE=0x2000
ACTIVE_PROCESS=0x8
PROCESS_MEMORY=0x100
DIE_ON_EXCEPTION=0x400
EXTENDED=9
LIMITS=KILL_ON_CLOSE|ACTIVE_PROCESS|PROCESS_MEMORY|DIE_ON_EXCEPTION
MEMORY_LIMIT=512*1024*1024

class BASIC(c.Structure):
    _fields_=[("PerProcessUserTimeLimit",c.c_longlong),("PerJobUserTimeLimit",c.c_longlong),
              ("LimitFlags",w.DWORD),("MinimumWorkingSetSize",c.c_size_t),
              ("MaximumWorkingSetSize",c.c_size_t),("ActiveProcessLimit",w.DWORD),
              ("Affinity",c.c_size_t),("PriorityClass",w.DWORD),("SchedulingClass",w.DWORD)]
class IO(c.Structure):
    _fields_=[(k,c.c_ulonglong) for k in ("ReadOperationCount","WriteOperationCount","OtherOperationCount","ReadTransferCount","WriteTransferCount","OtherTransferCount")]
class EXT(c.Structure):
    _fields_=[("BasicLimitInformation",BASIC),("IoInfo",IO),("ProcessMemoryLimit",c.c_size_t),
              ("JobMemoryLimit",c.c_size_t),("PeakProcessMemoryUsed",c.c_size_t),("PeakJobMemoryUsed",c.c_size_t)]

def api():
    dll=c.WinDLL("kernel32",use_last_error=True)
    for name,types,rest in [
        ("CreateJobObjectW",[c.c_void_p,w.LPCWSTR],w.HANDLE),
        ("SetInformationJobObject",[w.HANDLE,c.c_int,c.c_void_p,w.DWORD],w.BOOL),
        ("QueryInformationJobObject",[w.HANDLE,c.c_int,c.c_void_p,w.DWORD,c.POINTER(w.DWORD)],w.BOOL),
        ("CloseHandle",[w.HANDLE],w.BOOL),
    ]:
        f=getattr(dll,name);f.argtypes=types;f.restype=rest
    return dll

class EmptyJob:
    """Empty anonymous native job only. No process creation/assignment API yet."""
    def __init__(self):
        self._api=api()
        self._h=self._api.CreateJobObjectW(None,None)
        if not self._h:raise Refused("job create failed")
        try:
            limits=EXT()
            limits.BasicLimitInformation.LimitFlags=LIMITS
            limits.BasicLimitInformation.ActiveProcessLimit=1
            limits.ProcessMemoryLimit=MEMORY_LIMIT
            if not self._api.SetInformationJobObject(self._h,EXTENDED,c.byref(limits),c.sizeof(limits)):
                raise Refused("job limits refused")
            actual=self.query()
            if (actual.BasicLimitInformation.LimitFlags & LIMITS!=LIMITS or
                actual.BasicLimitInformation.ActiveProcessLimit!=1 or
                actual.ProcessMemoryLimit!=MEMORY_LIMIT):
                raise Refused("job limits mismatch")
        except BaseException:
            self.close();raise
    def query(self):
        if not self._h:raise Refused("job closed")
        result=EXT();size=w.DWORD()
        if not self._api.QueryInformationJobObject(self._h,EXTENDED,c.byref(result),c.sizeof(result),c.byref(size)):
            raise Refused("job query failed")
        return result
    def close(self):
        if self._h:
            self._api.CloseHandle(self._h);self._h=None
    def __enter__(self):return self
    def __exit__(self,*_):self.close()

def wait_controller(wait_once,cancel_and_close,*,cancelled,clock=time.monotonic,seconds=300):
    """Synthetic controller contract. Native future caller must hold process
    assigned to its exact job before resume. No process/PID arguments here."""
    if not 0<seconds<=300:raise Refused("deadline invalid")
    start=clock()
    while True:
        try:
            stopping=cancelled() or clock()-start>=seconds
            state="waiting" if stopping else wait_once(100)
        except BaseException:
            cancel_and_close()
            raise
        if stopping:
            cancel_and_close()
            return "stopped"
        if state=="exited":return "exited"
        if state!="waiting":
            cancel_and_close();return "failed"
