"""Inert child only: own synthetic paths and console, no external network."""
import ctypes as c
from ctypes import wintypes as w
import json,pathlib,sys,time,socket

def console():
    k=c.WinDLL("kernel32",use_last_error=True)
    u=c.WinDLL("user32",use_last_error=True)
    k.GetStdHandle.argtypes=[w.DWORD];k.GetStdHandle.restype=w.HANDLE
    k.GetConsoleMode.argtypes=[w.HANDLE,c.POINTER(w.DWORD)];k.GetConsoleMode.restype=w.BOOL
    k.SetConsoleMode.argtypes=[w.HANDLE,w.DWORD];k.SetConsoleMode.restype=w.BOOL
    k.GetConsoleWindow.restype=w.HWND
    u.IsWindowVisible.argtypes=[w.HWND];u.IsWindowVisible.restype=w.BOOL
    h=k.GetStdHandle(-10 & 0xffffffff);out=k.GetStdHandle(-11 & 0xffffffff)
    mode=w.DWORD();omode=w.DWORD()
    input_console=bool(k.GetConsoleMode(h,c.byref(mode)))
    output_console=bool(k.GetConsoleMode(out,c.byref(omode)))
    visible=bool(k.GetConsoleWindow() and u.IsWindowVisible(k.GetConsoleWindow()))
    echo=False;benign=False
    if input_console:
        previous=mode.value
        # Only our new console, never the user's existing one.
        if k.SetConsoleMode(h,(previous|2)&~4):
            try:
                checked=w.DWORD()
                echo=bool(k.GetConsoleMode(h,c.byref(checked)) and not checked.value&4)
                class KEY(c.Structure):
                    _fields_=[("down",w.BOOL),("repeat",w.WORD),("vk",w.WORD),
                              ("scan",w.WORD),("char",w.WCHAR),("controls",w.DWORD)]
                class UNION(c.Union):_fields_=[("key",KEY),("raw",c.c_byte*16)]
                class REC(c.Structure):_fields_=[("event",w.WORD),("u",UNION)]
                events=(REC*2)()
                for e,char,vk in zip(events,("x","\r"),(88,13)):
                    e.event=1;e.u.key=KEY(True,1,vk,0,char,0)
                n=w.DWORD();got=w.DWORD();buf=c.create_unicode_buffer(8)
                k.WriteConsoleInputW.argtypes=[w.HANDLE,c.POINTER(REC),w.DWORD,c.POINTER(w.DWORD)]
                k.WriteConsoleInputW.restype=w.BOOL
                k.ReadConsoleW.argtypes=[w.HANDLE,c.c_void_p,w.DWORD,c.POINTER(w.DWORD),c.c_void_p]
                k.ReadConsoleW.restype=w.BOOL
                if echo and k.WriteConsoleInputW(h,events,2,c.byref(n)) and n.value==2:
                    if k.ReadConsoleW(h,buf,8,c.byref(got),None):
                        benign=(buf.value.strip()=="x")
            finally:k.SetConsoleMode(h,previous)
    return {"input_console":input_console,"output_console":output_console,
            "visible_console":visible,"echo_off":echo,"benign_input":benign}

def token_is_container():
    k=c.WinDLL("kernel32",use_last_error=True);a=c.WinDLL("advapi32",use_last_error=True)
    k.GetCurrentProcess.restype=w.HANDLE
    k.CloseHandle.argtypes=[w.HANDLE];k.CloseHandle.restype=w.BOOL
    a.OpenProcessToken.argtypes=[w.HANDLE,w.DWORD,c.POINTER(w.HANDLE)];a.OpenProcessToken.restype=w.BOOL
    a.GetTokenInformation.argtypes=[w.HANDLE,c.c_int,c.c_void_p,w.DWORD,c.POINTER(w.DWORD)]
    a.GetTokenInformation.restype=w.BOOL
    h=w.HANDLE()
    if not a.OpenProcessToken(k.GetCurrentProcess(),8,c.byref(h)):return False
    try:
        v=w.DWORD();size=w.DWORD()
        return bool(a.GetTokenInformation(h,29,c.byref(v),c.sizeof(v),c.byref(size)) and v.value)
    finally:k.CloseHandle(h)

def main():
    allowed,denied,result,port=sys.argv[1:]
    checks={"token_appcontainer":token_is_container()}
    try:checks["allowed_read"]=pathlib.Path(allowed).read_bytes()==b"allowed-synthetic"
    except OSError:checks["allowed_read"]=False
    try:
        with open(denied,"rb"):pass
        checks["denied_read"]=False
    except PermissionError:checks["denied_read"]=True
    except OSError:checks["denied_read"]=False
    try:
        with open(denied,"r+b"):pass
        checks["denied_write"]=False
    except PermissionError:checks["denied_write"]=True
    except OSError:checks["denied_write"]=False
    phase="socket"
    try:
        with socket.socket() as sock:
            phase="connect"
            sock.settimeout(2);sock.connect(("127.0.0.1",int(port)))
        checks["loopback_denied"]=False
    except OSError as e:
        checks["loopback_error"]={"phase":phase,"errno":getattr(e,"errno",None),
                                   "winerror":getattr(e,"winerror",None)}
        checks["loopback_denied"]=(isinstance(e,PermissionError) or
            10013 in (getattr(e,"errno",None),getattr(e,"winerror",None)))
    print("iPixly isolation test: harmless synthetic input. No account data.",flush=True)
    checks.update(console())
    with open(result,"x",encoding="utf8") as f:json.dump(checks,f)
    time.sleep(1)
if __name__=="__main__":main()
