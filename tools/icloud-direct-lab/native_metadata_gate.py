"""Native internetClient capability construction proof; no profile/launch."""
import ctypes as c
from ctypes import wintypes as w
from offline_lab import Refused

class SID_AND_ATTRIBUTES(c.Structure):
    _fields_=[("Sid",c.c_void_p),("Attributes",w.DWORD)]
class SECURITY_CAPABILITIES(c.Structure):
    _fields_=[("AppContainerSid",c.c_void_p),("Capabilities",c.POINTER(SID_AND_ATTRIBUTES)),
              ("CapabilityCount",w.DWORD),("Reserved",w.DWORD)]

def internet_client_sid():
    # Microsoft documented WinCapabilityInternetClientSid = 85.
    a=c.WinDLL("advapi32",use_last_error=True);k=c.WinDLL("kernel32",use_last_error=True)
    a.CreateWellKnownSid.argtypes=[c.c_int,c.c_void_p,c.c_void_p,c.POINTER(w.DWORD)]
    a.CreateWellKnownSid.restype=w.BOOL
    a.ConvertSidToStringSidW.argtypes=[c.c_void_p,c.POINTER(c.c_void_p)]
    a.ConvertSidToStringSidW.restype=w.BOOL
    k.LocalFree.argtypes=[c.c_void_p];k.LocalFree.restype=c.c_void_p
    buf=c.create_string_buffer(68);size=w.DWORD(c.sizeof(buf))
    if not a.CreateWellKnownSid(85,None,buf,c.byref(size)):
        raise Refused("internet capability SID unavailable")
    value=c.c_void_p()
    if not a.ConvertSidToStringSidW(buf,c.byref(value)):
        raise Refused("internet capability SID validation failed")
    try:
        if c.wstring_at(value)!="S-1-15-3-1":
            raise Refused("unexpected capability SID")
    finally:k.LocalFree(value)
    return buf

def capability_for_new_profile(package_sid):
    # Caller must keep buf and array alive until CreateProcessW completes.
    # No InternetServer/privateNetwork/enterprise/credentials capabilities.
    buf=internet_client_sid()
    array=(SID_AND_ATTRIBUTES*1)(SID_AND_ATTRIBUTES(c.cast(buf,c.c_void_p),4))
    return SECURITY_CAPABILITIES(package_sid,array,1,0),array,buf

def launch_metadata_trial():
    # No profile creation, launch or user prompt until reviewed and explicitly
    # activated independent of this code. internetClient permits broad native
    # outbound traffic; only application prepared-send policy is host-specific.
    raise Refused("native authenticated trial not integrated")
