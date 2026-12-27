"""Owner-only visible console input. No getpass fallback or transcript."""
import ctypes as c
from ctypes import wintypes as w
from offline_lab import Refused

CONSOLE_STAGES=frozenset(("handles","visibility","echo","prompt","read","line","restore"))

def parse_console_line(value,limit):
    # Accept precisely one platform line terminator, never trim actual input.
    if value.endswith("\r\n"): value=value[:-2]
    elif value.endswith(("\r","\n")): value=value[:-1]
    else:raise Refused("console line incomplete")
    if not 0<len(value)<=limit or any(ord(ch)<32 or ord(ch)==127 for ch in value):
        raise Refused("invalid console input length or control")
    return value

def local_secret(prompt,limit,report=lambda _:None):
    if not 1<=limit<=256:raise Refused("invalid console input limit")
    report("handles")
    k=c.WinDLL("kernel32",use_last_error=True);u=c.WinDLL("user32",use_last_error=True)
    k.GetStdHandle.argtypes=[w.DWORD];k.GetStdHandle.restype=w.HANDLE
    k.GetConsoleMode.argtypes=[w.HANDLE,c.POINTER(w.DWORD)];k.GetConsoleMode.restype=w.BOOL
    k.SetConsoleMode.argtypes=[w.HANDLE,w.DWORD];k.SetConsoleMode.restype=w.BOOL
    k.GetConsoleWindow.restype=w.HWND
    u.IsWindowVisible.argtypes=[w.HWND];u.IsWindowVisible.restype=w.BOOL
    k.ReadConsoleW.argtypes=[w.HANDLE,c.c_void_p,w.DWORD,c.POINTER(w.DWORD),c.c_void_p]
    k.ReadConsoleW.restype=w.BOOL
    h=k.GetStdHandle(-10&0xffffffff);hout=k.GetStdHandle(-11&0xffffffff)
    mode=w.DWORD();out_mode=w.DWORD()
    if not (k.GetConsoleMode(h,c.byref(mode)) and k.GetConsoleMode(hout,c.byref(out_mode))):
        raise Refused("console handles required")
    report("visibility")
    window=k.GetConsoleWindow()
    if not (window and u.IsWindowVisible(window)):
        raise Refused("local visible console required")
    previous=mode.value;buf=c.create_unicode_buffer(limit+3)
    checked=w.DWORD();got=w.DWORD()
    report("echo")
    # Same owner-visible Win32 console guard; no pseudoconsole/pipe fallback.
    if not k.SetConsoleMode(h,(previous|2)&~4):raise Refused("console echo control failed")
    try:
        if not k.GetConsoleMode(h,c.byref(checked)) or checked.value&4 or not checked.value&2:
            raise Refused("console no-echo line mode not verified")
        report("prompt")
        print(prompt,flush=True)
        report("read")
        if not k.ReadConsoleW(h,buf,len(buf),c.byref(got),None):
            raise Refused("console input failed")
        report("line")
        if not 0<got.value<=limit+2:
            raise Refused("console input exceeded limit")
        return parse_console_line(buf[:got.value],limit)
    finally:
        c.memset(c.addressof(buf),0,c.sizeof(buf))
        if not k.SetConsoleMode(h,previous):
            report("restore")
            raise Refused("console restoration failed")
