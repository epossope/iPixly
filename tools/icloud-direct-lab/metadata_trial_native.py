"""Source-only complete native metadata count trial launcher, DISABLED.
No credentials accepted by parent. Explicit owner confirmation only after
two reviewed source gates activated. Not a production app feature.
"""
import ctypes as c
from ctypes import wintypes as w
import pathlib,sys,uuid,os,shutil,json,hashlib,zipfile,subprocess,time,signal
from offline_lab import Refused
from inert_container_test import (apis,SI,SX,PI,folder,mapping_absent,sid_string,grant,tree_fingerprint)
from job_limit import EmptyJob
from native_metadata_gate import capability_for_new_profile,SID_AND_ATTRIBUTES,internet_client_sid
from metadata_launcher_plan import (TRIAL_ACTIVATED,OwnerAcceptance,build_plan,authorize_launch)
from metadata_probe import LIVE_METADATA_ENABLED,MAX_COUNT
from metadata_entry import CHILD_PHASES

ROOT=pathlib.Path(__file__).resolve().parents[2]
BASE=ROOT/"target/wheel-audit"
TRIAL_MARKER_NAME="disabled-one-original-count-not-authorized.consumed"
# Audit lock digest pinned to exact CPython 3.14.11 resolution.
INVENTORY_SHA="78d48854d09b8ed22c03aa60ed48e083e54f7407bf399f0d9fd3007ad8ae6e0a"
RUNTIME_SHA="52b9775fe08eb7344068fb2ea161482cd78fdccbbe921603271cd60aaaec5964"
CHILD_MANIFEST_SHA="7b05f992a00d369d109f24da2885a7ddd6e8a180b15e735a0b2e65911c2db572"

def visible_parent_console():
    k=c.WinDLL("kernel32",use_last_error=True);u=c.WinDLL("user32",use_last_error=True)
    k.GetStdHandle.argtypes=[w.DWORD];k.GetStdHandle.restype=w.HANDLE
    k.GetConsoleMode.argtypes=[w.HANDLE,c.POINTER(w.DWORD)];k.GetConsoleMode.restype=w.BOOL
    k.GetConsoleWindow.restype=w.HWND
    u.IsWindowVisible.argtypes=[w.HWND];u.IsWindowVisible.restype=w.BOOL
    m=w.DWORD();n=w.DWORD()
    return bool(k.GetConsoleMode(k.GetStdHandle(-10&0xffffffff),c.byref(m)) and
                k.GetConsoleMode(k.GetStdHandle(-11&0xffffffff),c.byref(n)) and
                k.GetConsoleWindow() and u.IsWindowVisible(k.GetConsoleWindow()))

def verify_child_token(process,package_sid,cap_sid):
    a=c.WinDLL("advapi32",use_last_error=True);k=c.WinDLL("kernel32",use_last_error=True)
    a.OpenProcessToken.argtypes=[w.HANDLE,w.DWORD,c.POINTER(w.HANDLE)];a.OpenProcessToken.restype=w.BOOL
    a.GetTokenInformation.argtypes=[w.HANDLE,c.c_int,c.c_void_p,w.DWORD,c.POINTER(w.DWORD)];a.GetTokenInformation.restype=w.BOOL
    a.EqualSid.argtypes=[c.c_void_p,c.c_void_p];a.EqualSid.restype=w.BOOL
    k.CloseHandle.argtypes=[w.HANDLE];k.CloseHandle.restype=w.BOOL
    h=w.HANDLE()
    if not a.OpenProcessToken(process,8,c.byref(h)):raise Refused("child token query failed")
    try:
        is_app=w.DWORD();size=w.DWORD()
        if not a.GetTokenInformation(h,29,c.byref(is_app),c.sizeof(is_app),c.byref(size)) or not is_app.value:
            raise Refused("child not AppContainer")
        size=w.DWORD()
        a.GetTokenInformation(h,31,None,0,c.byref(size))
        if not 0<size.value<=4096:raise Refused("invalid package token info")
        package=c.create_string_buffer(size.value)
        if not a.GetTokenInformation(h,31,package,size.value,c.byref(size)):
            raise Refused("package token query failed")
        psid=c.cast(package,c.POINTER(c.c_void_p)).contents.value
        if not psid or not a.EqualSid(psid,package_sid):raise Refused("wrong package token")
        size=w.DWORD();a.GetTokenInformation(h,30,None,0,c.byref(size))
        if not 0<size.value<=4096:raise Refused("invalid capabilities info")
        buf=c.create_string_buffer(size.value)
        if not a.GetTokenInformation(h,30,buf,size.value,c.byref(size)):
            raise Refused("capability token query failed")
        class GROUP(c.Structure):_fields_=[("count",w.DWORD),("entries",SID_AND_ATTRIBUTES*1)]
        if size.value<c.sizeof(GROUP):raise Refused("capabilities buffer too small")
        v=c.cast(buf,c.POINTER(GROUP)).contents
        if v.count!=1 or not a.EqualSid(v.entries[0].Sid,cap_sid):
            raise Refused("unexpected token capability")
    finally:k.CloseHandle(h)

def verified_runtime(runtime):
    arc=BASE/"python-3.14.11-embed-amd64.zip"
    if hashlib.sha256(arc.read_bytes()).hexdigest()!=RUNTIME_SHA:raise Refused("runtime hash mismatch")
    runtime.mkdir(exist_ok=False)
    with zipfile.ZipFile(arc) as z:
        entries=z.infolist()
        if len(entries)!=37 or sum(i.file_size for i in entries)>64*1024*1024:
            raise Refused("runtime archive shape")
        for info in entries:
            name=info.filename
            if pathlib.PurePosixPath(name).name!=name or ":" in name or "\\" in name:
                raise Refused("runtime archive path")
            with (runtime/name).open("xb") as out:out.write(z.read(info))
    inventory=ROOT/"tools/icloud-direct-lab/audit/wheel-inventory-win314.json"
    if hashlib.sha256(inventory.read_bytes()).hexdigest()!=INVENTORY_SHA:
        raise Refused("dependency inventory mismatch")
    from prepare_import import prepare
    prepare(ROOT,prepared=True,output=runtime/"packages")
    manifest=ROOT/"tools/icloud-direct-lab/audit/metadata-child-manifest.json"
    data=manifest.read_bytes()
    if hashlib.sha256(data).hexdigest()!=CHILD_MANIFEST_SHA:
        raise Refused("child manifest mismatch")
    files=json.loads(data)
    expected={"offline_lab.py","prepared_gate.py","metadata_probe.py","owner_console.py",
              "metadata_login_child.py","inert_container_child.py","metadata_entry.py"}
    if set(files)!=expected:raise Refused("child manifest shape")
    for n,sha in files.items():
        raw=pathlib.Path(__file__).with_name(n).read_bytes()
        if hashlib.sha256(raw).hexdigest()!=sha:raise Refused("child code hash mismatch")
        with (runtime/n).open("xb") as f:f.write(raw)

PARENT_PHASES=frozenset(("authorization","trial_consumed","manifest_runtime","profile","acl",
    "startup_attributes","job","process_creation","job_membership","token_validation",
    "resume","child_wait","runtime_integrity","controlled_output","child_result"))

def validate_result(candidate,exit_code):
    if type(candidate) is not dict:raise Refused("invalid result")
    if (exit_code==0 and set(candidate)=={"status","visible_cloud_count"} and
        candidate["status"]=="ok" and type(candidate["visible_cloud_count"]) is int and
        0<=candidate["visible_cloud_count"]<=MAX_COUNT):
        return candidate
    if (exit_code==1 and set(candidate)=={"status","phase"} and
        candidate["status"]=="unavailable" and type(candidate["phase"]) is str and
        candidate["phase"] in CHILD_PHASES):
        return candidate
    raise Refused("invalid aggregate result")

def unavailable(phase):
    return {"status":"unavailable","phase":phase if phase in PARENT_PHASES else "authorization"}

def consume_one_time_trial(path):
    # An empty exclusive marker is neither credential nor account state.
    # It is deliberately never removed even when the trial fails.
    with path.open("xb"):
        pass

def run_confirmed(acceptance):
    # No profile/network/account operations prior to both source activation flags,
    # visible local explicit owner consent and exact manifest validation.
    if not (TRIAL_ACTIVATED and LIVE_METADATA_ENABLED):raise Refused("metadata trial disabled")
    if not visible_parent_console():raise Refused("owner visible console required")
    if c.WinDLL("shell32").IsUserAnAdmin():raise Refused("elevated execution refused")
    run=BASE/("metadata-trial-"+uuid.uuid4().hex)
    runtime=run/"runtime";output=run/"output"
    plan=build_plan(runtime,output);authorize_launch(plan,acceptance)
    try:
        consume_one_time_trial(BASE/TRIAL_MARKER_NAME)
    except BaseException:
        return unavailable("trial_consumed")
    try:
        run.mkdir(exist_ok=False);verified_runtime(runtime);output.mkdir(exist_ok=False)
        before_hash=tree_fingerprint(runtime)
        k,u,a,o=apis();profile="iPixly.Metadata."+uuid.uuid4().hex
    except BaseException:
        return unavailable("manifest_runtime")
    sid=c.c_void_p();actual=c.c_void_p();created=False;profile_path=None
    pi=PI();job=None;attr=None;initialized=False;result=unavailable("profile");phase="profile"
    try:
        if u.DeriveAppContainerSidFromAppContainerName(profile,c.byref(sid))!=0:
            raise Refused("profile SID derive failed")
        token_sid=sid_string(k,a,sid)
        old=folder(u,o,token_sid)
        if not mapping_absent(token_sid) or (old is not None and old.exists()):
            raise Refused("profile preexists")
        # Exactly one capability, no private-network/server/credential capabilities.
        cap,cap_array,cap_buf=capability_for_new_profile(sid)
        old_sig=signal.signal(signal.SIGINT,signal.SIG_IGN)
        try:
            hr=u.CreateAppContainerProfile(profile,"iPixly metadata trial","One owner-approved count",c.cast(cap_array,c.c_void_p),1,c.byref(actual))
            if hr!=0:raise Refused("profile creation refused")
            created=True
        finally:signal.signal(signal.SIGINT,old_sig)
        if sid_string(k,a,actual)!=token_sid:raise Refused("profile SID mismatch")
        profile_path=folder(u,o,token_sid)
        if profile_path is None:raise Refused("profile folder unavailable")
        phase="acl"
        grant(runtime,token_sid,"RX");grant(output,token_sid,"M")
        phase="startup_attributes"
        size=c.c_size_t();k.InitializeProcThreadAttributeList(None,1,0,c.byref(size))
        attr=c.create_string_buffer(size.value)
        if not k.InitializeProcThreadAttributeList(attr,1,0,c.byref(size)):
            raise Refused("startup attributes failed")
        initialized=True
        cap.AppContainerSid=actual.value
        if not k.UpdateProcThreadAttribute(attr,0,0x00020009,c.byref(cap),c.sizeof(cap),None,None):
            raise Refused("security capabilities failed")
        sx=SX();sx.StartupInfo.cb=c.sizeof(SX);sx.StartupInfo.lpTitle="iPixly metadata-only Apple trial"
        sx.lpAttributeList=c.cast(attr,c.c_void_p)
        cmd=c.create_unicode_buffer(subprocess.list2cmdline(plan.args))
        env={"SYSTEMROOT":os.environ["WINDIR"],"WINDIR":os.environ["WINDIR"],
             "PATH":str(pathlib.Path(os.environ["WINDIR"])/"System32"),
             "LOCALAPPDATA":str(profile_path),"APPDATA":str(profile_path),"USERPROFILE":str(profile_path),
             "HOMEDRIVE":profile_path.drive,"HOMEPATH":str(profile_path.relative_to(profile_path.anchor)),
             "SystemDrive":pathlib.Path(os.environ["WINDIR"]).drive,
             "TEMP":str(output),"TMP":str(output),"PYTHON_JIT":"0"}
        block=c.create_unicode_buffer("\0".join(f"{key}={value}" for key,value in sorted(env.items()))+"\0\0")
        phase="job"
        job=EmptyJob()
        phase="process_creation"
        if not k.CreateProcessW(str(plan.executable),cmd,None,None,False,plan.create_flags,
                block,str(runtime),c.byref(sx),c.byref(pi)):
            raise Refused("isolated process creation refused")
        phase="job_membership"
        if not k.AssignProcessToJobObject(job._h,pi.hProcess):raise Refused("job assignment refused")
        held=w.BOOL()
        if not k.IsProcessInJob(pi.hProcess,job._h,c.byref(held)) or not held.value:
            raise Refused("job membership refused")
        phase="token_validation"
        verify_child_token(pi.hProcess,actual,cap_array[0].Sid)
        phase="resume"
        start=time.monotonic()
        if k.ResumeThread(pi.hThread)!=1:raise Refused("child resume refused")
        phase="child_wait"
        while time.monotonic()-start<plan.deadline_seconds:
            status=k.WaitForSingleObject(pi.hProcess,100)
            if status==0:break
            if status!=258:raise Refused("child wait failed")
        else:raise Refused("metadata deadline")
        ec=w.DWORD()
        if not k.GetExitCodeProcess(pi.hProcess,c.byref(ec)):raise Refused("exit query failed")
        phase="runtime_integrity"
        if tree_fingerprint(runtime)!=before_hash:raise Refused("runtime changed")
        phase="controlled_output"
        if list(output.iterdir())!=[plan.result] or plan.result.stat().st_size>1024:
            raise Refused("unexpected controlled output")
        phase="child_result"
        candidate=json.loads(plan.result.read_text(encoding="utf8"))
        result=validate_result(candidate,ec.value)
    except BaseException:
        # No raw exception text/URL/account state leaves parent.
        result=unavailable(phase)
    finally:
        if pi.hProcess:
            if k.WaitForSingleObject(pi.hProcess,0)!=0:
                if job:job.close()
                if k.WaitForSingleObject(pi.hProcess,2000)!=0:k.TerminateProcess(pi.hProcess,1)
                if k.WaitForSingleObject(pi.hProcess,5000)!=0:result=unavailable("child_wait")
            k.CloseHandle(pi.hThread);k.CloseHandle(pi.hProcess)
        if job:job.close()
        if initialized:k.DeleteProcThreadAttributeList(attr)
        if actual.value:a.FreeSid(actual)
        if created:
            hr=u.DeleteAppContainerProfile(profile)
            after=folder(u,o,token_sid)
            if hr!=0 or not mapping_absent(token_sid) or (after is not None and after.exists()) or (profile_path is not None and profile_path.exists()):
                result={"status":"cleanup_unconfirmed"}
        if sid.value:a.FreeSid(sid)
    return result

def main():
    if len(sys.argv)!=1 or not (TRIAL_ACTIVATED and LIVE_METADATA_ENABLED):
        print("Metadata-only account trial is disabled.")
        return 1
    if not visible_parent_console():return 1
    print("Одна пробная проверка количества фото/видео iCloud. Без скачивания и изменения архива.")
    print("Изолированный процесс имеет интернет-доступ; проверенная политика кода ограничивает запросы Apple, но это не сетевой firewall по адресам.")
    print("Для согласия на одну попытку введите COUNT ONLY YES и Enter. Пароль здесь НЕ вводите. В появившемся отдельном окне вводите email, пароль и код (символы скрыты), затем Enter.")
    if input().strip()!="COUNT ONLY YES":return 1
    try:result=run_confirmed(OwnerAcceptance(True,True,True,True))
    except BaseException:result=unavailable("authorization")
    print(json.dumps(result,ensure_ascii=False))
    return 0 if result.get("status")=="ok" else 1

if __name__=="__main__":raise SystemExit(main())
