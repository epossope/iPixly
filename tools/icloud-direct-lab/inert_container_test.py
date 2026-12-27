"""One-time native AppContainer inert isolation test; never Apple login.
Creates only uniquely owned profile and ACLs on unique test scratch.
"""
import ctypes as c
from ctypes import wintypes as w
import pathlib,sys,uuid,os,subprocess,shutil,json,hashlib,winreg,socket,zipfile
from job_limit import EmptyJob
from offline_lab import Refused

ROOT=pathlib.Path(__file__).resolve().parents[2]
BASE=ROOT/"target/wheel-audit"
SOURCE=BASE/"python314-audit"
class SI(c.Structure):
    _fields_=[("cb",w.DWORD),("lpReserved",w.LPWSTR),("lpDesktop",w.LPWSTR),("lpTitle",w.LPWSTR),("dwX",w.DWORD),("dwY",w.DWORD),("dwXSize",w.DWORD),("dwYSize",w.DWORD),("dwXCountChars",w.DWORD),("dwYCountChars",w.DWORD),("dwFillAttribute",w.DWORD),("dwFlags",w.DWORD),("wShowWindow",w.WORD),("cbReserved2",w.WORD),("lpReserved2",c.c_void_p),("hStdInput",w.HANDLE),("hStdOutput",w.HANDLE),("hStdError",w.HANDLE)]
class SX(c.Structure):_fields_=[("StartupInfo",SI),("lpAttributeList",c.c_void_p)]
class PI(c.Structure):_fields_=[("hProcess",w.HANDLE),("hThread",w.HANDLE),("dwProcessId",w.DWORD),("dwThreadId",w.DWORD)]
class SC(c.Structure):_fields_=[("AppContainerSid",c.c_void_p),("Capabilities",c.c_void_p),("CapabilityCount",w.DWORD),("Reserved",w.DWORD)]

def apis():
    k=c.WinDLL("kernel32",use_last_error=True);u=c.WinDLL("userenv",use_last_error=True)
    a=c.WinDLL("advapi32",use_last_error=True);o=c.WinDLL("ole32",use_last_error=True)
    for dll,name,args,rest in [
        (u,"DeriveAppContainerSidFromAppContainerName",[w.LPCWSTR,c.POINTER(c.c_void_p)],c.c_long),
        (u,"CreateAppContainerProfile",[w.LPCWSTR,w.LPCWSTR,w.LPCWSTR,c.c_void_p,w.DWORD,c.POINTER(c.c_void_p)],c.c_long),
        (u,"DeleteAppContainerProfile",[w.LPCWSTR],c.c_long),
        (u,"GetAppContainerFolderPath",[w.LPCWSTR,c.POINTER(c.c_void_p)],c.c_long),
        (a,"ConvertSidToStringSidW",[c.c_void_p,c.POINTER(c.c_void_p)],w.BOOL),
        (a,"FreeSid",[c.c_void_p],c.c_void_p),
        (k,"LocalFree",[c.c_void_p],c.c_void_p),
        (o,"CoTaskMemFree",[c.c_void_p],None),
        (k,"InitializeProcThreadAttributeList",[c.c_void_p,w.DWORD,w.DWORD,c.POINTER(c.c_size_t)],w.BOOL),
        (k,"UpdateProcThreadAttribute",[c.c_void_p,w.DWORD,c.c_size_t,c.c_void_p,c.c_size_t,c.c_void_p,c.c_void_p],w.BOOL),
        (k,"DeleteProcThreadAttributeList",[c.c_void_p],None),
        (k,"CreateProcessW",[w.LPCWSTR,w.LPWSTR,c.c_void_p,c.c_void_p,w.BOOL,w.DWORD,c.c_void_p,w.LPCWSTR,c.POINTER(SX),c.POINTER(PI)],w.BOOL),
        (k,"AssignProcessToJobObject",[w.HANDLE,w.HANDLE],w.BOOL),
        (k,"IsProcessInJob",[w.HANDLE,w.HANDLE,c.POINTER(w.BOOL)],w.BOOL),
        (k,"ResumeThread",[w.HANDLE],w.DWORD),
        (k,"WaitForSingleObject",[w.HANDLE,w.DWORD],w.DWORD),
        (k,"TerminateProcess",[w.HANDLE,w.UINT],w.BOOL),
        (k,"GetExitCodeProcess",[w.HANDLE,c.POINTER(w.DWORD)],w.BOOL),
        (k,"CloseHandle",[w.HANDLE],w.BOOL),
    ]:
        f=getattr(dll,name);f.argtypes=args;f.restype=rest
    return k,u,a,o

def sid_string(k,a,sid):
    p=c.c_void_p()
    if not a.ConvertSidToStringSidW(sid,c.byref(p)):raise Refused("SID conversion failed")
    try:return c.wstring_at(p)
    finally:k.LocalFree(p)

def folder(u,o,sid):
    p=c.c_void_p();hr=u.GetAppContainerFolderPath(sid,c.byref(p))
    if hr!=0:return None
    try:return pathlib.Path(c.wstring_at(p))
    finally:o.CoTaskMemFree(p)

def mapping_absent(sid):
    key=r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings"+chr(92)+sid
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER,key,0,winreg.KEY_READ):return False
    except FileNotFoundError:return True

def grant(directory,sid,rights):
    # Only caller-created unique scratch, exact SID. No shell or elevation.
    if not directory.is_relative_to(BASE) or not directory.is_dir():raise Refused("ACL scope")
    tool=pathlib.Path(os.environ["WINDIR"])/"System32/icacls.exe"
    r=subprocess.run([str(tool),str(directory),"/grant:r",f"*{sid}:(OI)(CI){rights}","/T","/Q"],
                     capture_output=True,timeout=15,check=False)
    if r.returncode:raise Refused("scratch ACL failed")

def tree_fingerprint(root):
    h=hashlib.sha256()
    for p in sorted(root.rglob("*")):
        if p.is_file():
            h.update(str(p.relative_to(root)).encode("utf8"))
            with p.open("rb") as f:
                while True:
                    block=f.read(64*1024)
                    if not block:break
                    h.update(block)
    return h.hexdigest()

def main(*, full_module=False):
    k,u,a,o=apis();name="iPixly.Inert."+uuid.uuid4().hex
    sid=c.c_void_p();actual=c.c_void_p()
    if u.DeriveAppContainerSidFromAppContainerName(name,c.byref(sid))!=0:raise Refused("derive failed")
    created=False;profile_path=None;pi=PI();job=None;attr=None;initialized=False
    token_sid=sid_string(k,a,sid)
    summary={"pre_absent":False,"created":False,"cleanup":False}
    run=BASE/("appcontainer-"+uuid.uuid4().hex)
    try:
        before=folder(u,o,token_sid)
        if not mapping_absent(token_sid) or (before is not None and before.exists()):
            raise Refused("profile preexists")
        summary["pre_absent"]=True
        hr=u.CreateAppContainerProfile(name,"iPixly inert test","Temporary no-account fixture",None,0,c.byref(actual))
        if hr!=0:raise Refused(f"create profile refused HRESULT {hr&0xffffffff:08x}")
        created=True;summary["created"]=True
        if sid_string(k,a,actual)!=token_sid:raise Refused("profile SID mismatch")
        profile_path=folder(u,o,token_sid)
        if profile_path is None:raise Refused("profile folder lookup failed")
        run.mkdir(exist_ok=False)
        runtime=run/"runtime";shutil.copytree(SOURCE,runtime)
        # Verify every copied runtime byte against the pinned PSF archive.
        archive=BASE/"python-3.14.11-embed-amd64.zip"
        if hashlib.sha256(archive.read_bytes()).hexdigest()!="52b9775fe08eb7344068fb2ea161482cd78fdccbbe921603271cd60aaaec5964":
            raise Refused("runtime archive mismatch")
        with zipfile.ZipFile(archive) as z:
            for item in z.infolist():
                if (runtime/item.filename).read_bytes()!=z.read(item):
                    raise Refused("runtime member mismatch")
        # Verify copied signed-runtime files against previous exact manifest.
        manifest=json.loads((ROOT/"tools/icloud-direct-lab/audit/python314-signatures.json").read_text(encoding="utf8"))
        for entry in manifest:
            if hashlib.sha256((runtime/entry["file"]).read_bytes()).hexdigest().upper()!=entry["sha256"].upper():
                raise Refused("runtime hash mismatch")
        # Child script own synthetic code, no credentials.
        shutil.copyfile(pathlib.Path(__file__).with_name("inert_container_child.py"),runtime/"inert.py")
        if full_module:
            from prepare_import import prepare
            prepare(ROOT,prepared=True,output=runtime/"packages")
            for n in ("inert_container_child.py","full_container_child.py","offline_lab.py",
                      "prepared_gate.py","metadata_probe.py","owner_console.py","metadata_login_child.py"):
                shutil.copyfile(pathlib.Path(__file__).with_name(n),runtime/n)
        allowed=runtime/"allowed.txt";allowed.write_bytes(b"allowed-synthetic")
        outside=run/"outside";outside.mkdir()
        denied=outside/"ordinary.txt";denied.write_bytes(b"denied-synthetic")
        output=run/"output";output.mkdir();result=output/"result.json"
        runtime_before=tree_fingerprint(runtime) if full_module else None
        grant(runtime,token_sid,"RX");grant(output,token_sid,"M")
        # No network capability, no changes to firewall/loopback exemption.
        with socket.socket() as listener:
            listener.bind(("127.0.0.1",0));listener.listen(1);listener.settimeout(.25)
            port=listener.getsockname()[1]
            # Positive control: the normal parent can actually reach this exact sentinel.
            with socket.socket() as probe:
                probe.settimeout(2);probe.connect(("127.0.0.1",port))
                accepted,_=listener.accept();accepted.close()
            summary["normal_parent_loopback"]=True
            size=c.c_size_t();k.InitializeProcThreadAttributeList(None,1,0,c.byref(size))
            attr=c.create_string_buffer(size.value)
            if not k.InitializeProcThreadAttributeList(attr,1,0,c.byref(size)):
                raise Refused("startup attributes failed")
            initialized=True
            capabilities=SC(actual,None,0,0)
            if not k.UpdateProcThreadAttribute(attr,0,0x00020009,c.byref(capabilities),c.sizeof(capabilities),None,None):
                raise Refused("security capabilities failed")
            sx=SX();sx.StartupInfo.cb=c.sizeof(SX);sx.StartupInfo.lpTitle="iPixly inert isolation test"
            sx.lpAttributeList=c.cast(attr,c.c_void_p)
            exe=runtime/"python.exe"
            args=[str(exe),"-I","-B",str(runtime/("full_container_child.py" if full_module else "inert.py")),str(allowed),str(denied),str(result),str(port)]
            cmd=c.create_unicode_buffer(subprocess.list2cmdline(args))
            env={"SYSTEMROOT":os.environ["WINDIR"],"WINDIR":os.environ["WINDIR"],
                 "PATH":str(pathlib.Path(os.environ["WINDIR"])/"System32"),
                 "LOCALAPPDATA":str(profile_path),"APPDATA":str(profile_path),
                 "USERPROFILE":str(profile_path),"HOMEDRIVE":profile_path.drive,
                 "HOMEPATH":str(profile_path.relative_to(profile_path.anchor)),
                 "SystemDrive":pathlib.Path(os.environ["WINDIR"]).drive,
                 "TEMP":str(output),"TMP":str(output),"PYTHON_JIT":"0"}
            block=c.create_unicode_buffer("\0".join(f"{key}={value}" for key,value in sorted(env.items()))+"\0\0")
            job=EmptyJob()
            flags=0x00080000|0x00000400|0x00000010|0x00000004
            if not k.CreateProcessW(str(exe),cmd,None,None,False,flags,block,str(runtime),c.byref(sx),c.byref(pi)):
                raise Refused(f"AppContainer process create refused Win32 {c.get_last_error()}")
            if not k.AssignProcessToJobObject(job._h,pi.hProcess):
                raise Refused("job assignment failed")
            held=w.BOOL()
            if not k.IsProcessInJob(pi.hProcess,job._h,c.byref(held)) or not held.value:
                raise Refused("job membership failed")
            summary["job_verified"]=True
            if k.ResumeThread(pi.hThread)!=1:raise Refused("resume refused")
            if full_module:
                import time
                deadline=time.monotonic()+15
                child_result=None
                while time.monotonic()<deadline:
                    if result.exists():
                        try:child_result=json.loads(result.read_text(encoding="utf8"))
                        except (OSError,ValueError):pass
                        if child_result is not None:break
                    if k.WaitForSingleObject(pi.hProcess,100)==0:
                        raise Refused("module child exited before result")
                if child_result is None:raise Refused("module child timeout")
                # Actual bounded cancellation of the exact held process via own Job.
                if k.WaitForSingleObject(pi.hProcess,0)==0:raise Refused("unexpected early exit")
                job.close()
                if k.WaitForSingleObject(pi.hProcess,5000)!=0:
                    raise Refused("Job cancellation not confirmed")
                summary["job_cancel_verified"]=True
            else:
                if k.WaitForSingleObject(pi.hProcess,15000)!=0:
                    raise Refused("inert child timeout")
                ec=w.DWORD()
                if not k.GetExitCodeProcess(pi.hProcess,c.byref(ec)) or ec.value!=0:
                    raise Refused(f"inert child failed code {ec.value}")
            try:
                conn,_=listener.accept();conn.close();summary["listener_contact"]=True
            except TimeoutError:summary["listener_contact"]=False
            summary["child"]=json.loads(result.read_text(encoding="utf8"))
            summary["outside_unchanged"]=denied.read_bytes()==b"denied-synthetic"
            if full_module:
                summary["runtime_unchanged"]=tree_fingerprint(runtime)==runtime_before
                summary["only_controlled_output"]=list(output.iterdir())==[result]
    except BaseException as exc:
        summary["failure"]=str(exc) if isinstance(exc,Refused) else type(exc).__name__
    finally:
        # Kill only exact own child if still suspended/running; close Job on timeout.
        if pi.hProcess:
            if k.WaitForSingleObject(pi.hProcess,0)!=0:
                if job:job.close()
                if k.WaitForSingleObject(pi.hProcess,2000)!=0:k.TerminateProcess(pi.hProcess,1)
                k.WaitForSingleObject(pi.hProcess,5000)
            summary["child_exited"]=k.WaitForSingleObject(pi.hProcess,0)==0
            k.CloseHandle(pi.hThread);k.CloseHandle(pi.hProcess)
        if job:job.close()
        if initialized:k.DeleteProcThreadAttributeList(attr)
        if actual.value:a.FreeSid(actual)
        if created:
            hr=u.DeleteAppContainerProfile(name)
            after=folder(u,o,token_sid)
            summary["delete_hresult"]=f"{hr&0xffffffff:08x}"
            summary["mapping_absent_after"]=mapping_absent(token_sid)
            summary["folder_absent_after"]=(after is None or not after.exists()) and (profile_path is None or not profile_path.exists())
            summary["cleanup"]=hr==0 and summary["mapping_absent_after"] and summary["folder_absent_after"]
        if sid.value:a.FreeSid(sid)
        # Exact scratch result retained for audit; no recursive destruction of OS paths.
        print(json.dumps(summary,sort_keys=True))
    if not summary["cleanup"]:raise SystemExit(2)
    child=summary.get("child",{})
    if full_module:
        required=("token_appcontainer","allowed_read","denied_read","denied_write","runtime_write_denied","input_console",
                  "output_console","visible_console","echo_off","benign_input","actual_import",
                  "no_password_writer","memory_only","disk_path_refused","synthetic_count",
                  "in_memory_token","live_gate_closed","no_new_audit_denial","import_only_subprocess_blocked","no_logs")
        if ("failure" in summary or not all(child.get(k) is True for k in required) or
                any(child.get(k)!=0 for k in ("audit_write_attempts","audit_network_attempts","audit_ambient_reads")) or
                summary.get("listener_contact") or not summary.get("outside_unchanged") or not summary.get("job_cancel_verified") or not summary.get("runtime_unchanged") or not summary.get("only_controlled_output")):
            raise SystemExit(3)
        return
    if "failure" in summary or not all(v for k,v in child.items() if k!="loopback_error") or not child or summary.get("listener_contact") or not summary.get("outside_unchanged"):
        raise SystemExit(3)
if __name__=="__main__":main()
