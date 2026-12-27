"""Disabled real one-original native runner. No live action until reviewed activation."""
import ctypes as c
from ctypes import wintypes as w
import pathlib,sys,uuid,os,json,hashlib,subprocess,time,stat,signal,re
sys.path.insert(0,str(pathlib.Path(__file__).resolve().parent))
from offline_lab import Refused
from inert_container_test import apis,SX,PI,folder,mapping_absent,sid_string,grant
from job_limit import EmptyJob
from native_metadata_gate import capability_for_new_profile
from metadata_trial_native import visible_parent_console,verify_child_token,verified_runtime,consume_one_time_trial
from metadata_launcher_plan import TRIAL_ACTIVATED
from metadata_probe import LIVE_METADATA_ENABLED
from one_original import ONE_ORIGINAL_ENABLED
from one_original_entry import ONE_PHASES,SCHEMA_FILE,SCHEMA_LIMIT,validate_session_shape
from reference_input import decode_reference,encode_reference
from native_stage import HeldDirectory,Handle,RetainedProof,exact_object

ROOT=pathlib.Path(__file__).resolve().parents[2]
BASE=ROOT/"target/wheel-audit"
ONE_ORIGINAL_RUNNER_ENABLED=False
MARKER="owner-one-original-20261227-b7e5.consumed"
RESULT="owner-one-original-20261227-b7e5.result.json"
SCHEMA_RESULT="owner-one-original-20261227-b7e5.session-shape.json"
PARENT_PHASES=ONE_PHASES|frozenset((
    "authorization","trial_consumed","reference","manifest_runtime","profile",
    "acl","startup_attributes","job","process_creation","job_membership",
    "token_validation","resume","child_wait","child_deadline","runtime_integrity",
    "controlled_output","parent_failure","cleanup","result_shape",
))

def sanitized_parent_result(obj):
    # No arbitrary fields/strings, filenames, credential data or raw errors.
    fallback={"status":"unavailable","phase":"result_shape"}
    if type(obj) is not dict:return fallback
    status=obj.get("status")
    if status in ("unavailable","cleanup_unconfirmed"):
        if set(obj)=={"status","phase"} and type(obj["phase"]) is str and obj["phase"] in PARENT_PHASES:
            return {"status":status,"phase":obj["phase"]}
        return fallback
    if (status=="ok" and set(obj)=={"status","verified_original_bytes","sha256_match","retained","trial_id"}
        and type(obj["verified_original_bytes"]) is int and 0<obj["verified_original_bytes"]<=16*1024*1024
        and obj["sha256_match"] is True and obj["retained"] is True
        and type(obj["trial_id"]) is str and re.fullmatch(r"one-original-trial-[a-f0-9]{32}",obj["trial_id"])):
        return {k:obj[k] for k in ("status","verified_original_bytes","sha256_match","retained","trial_id")}
    return fallback

def persist_parent_result(base,obj):
    # Exclusive new diagnostic, held ordinary ancestors, no overwrite or link follow.
    base=pathlib.Path(base);handles=[]
    try:
        for path in (*reversed(base.parents),base):handles.append(Handle(path,directory=True))
        path=base/RESULT;data=json.dumps(sanitized_parent_result(obj),separators=(",",":")).encode("utf8")
        with path.open("xb") as f:f.write(data);f.flush();os.fsync(f.fileno())
        for h in handles:h.verify()
        with Handle(path) as result:
            if result.read(1024)!=data:raise Refused("parent result mismatch")
        return sanitized_parent_result(obj)
    finally:
        for h in reversed(handles):h.close()

EXTRA_MANIFEST_SHA="54fc4b1dbe7d1459b206ea672291ffc1d0f7d6dafc05ebd6d05927e0ffcfe567"

def activated():
    # Old count launcher must remain OFF; separate one-original gates required.
    return ONE_ORIGINAL_RUNNER_ENABLED and ONE_ORIGINAL_ENABLED and LIVE_METADATA_ENABLED and not TRIAL_ACTIVATED

def persist_session_shape(base,obj):
    base=pathlib.Path(base);handles=[]
    try:
        for path in (*reversed(base.parents),base):handles.append(Handle(path,directory=True))
        path=base/SCHEMA_RESULT;data=json.dumps(validate_session_shape(obj),separators=(",",":")).encode("utf8")
        if len(data)>SCHEMA_LIMIT:raise Refused("schema size")
        with path.open("xb") as f:f.write(data);f.flush();os.fsync(f.fileno())
        for h in handles:h.verify()
        with Handle(path) as result:
            if result.read(SCHEMA_LIMIT)!=data:raise Refused("session schema mismatch")
    finally:
        for h in reversed(handles):h.close()

def consume_reference():
    with HeldDirectory(BASE,"reference-input") as held:
        if held.names()!={"owner-reference.json"}:raise Refused("exact reference input required")
        with held.file("owner-reference.json") as file:
            ref=decode_reference(file.read(1024))
            file.delete_exact()
        if held.names():raise Refused("reference cleanup unconfirmed")
        return ref

def inventory(root):
    files={};dirs=set()
    for directory,names,filenames in os.walk(root,topdown=True,followlinks=False):
        parent=pathlib.Path(directory)
        for name in names+filenames:
            p=parent/name;s=p.lstat()
            if stat.S_ISLNK(s.st_mode) or getattr(s,"st_file_attributes",0)&0x400:
                raise Refused("reparse runtime object")
            rel=p.relative_to(root)
            if name in names:
                if not stat.S_ISDIR(s.st_mode):raise Refused("runtime directory shape")
                dirs.add(rel)
            else:
                if not stat.S_ISREG(s.st_mode) or s.st_nlink!=1 or not 0<=s.st_size<=64*1024*1024:
                    raise Refused("runtime file shape")
                with p.open("rb") as f:files[rel]=(s.st_size,hashlib.file_digest(f,"sha256").hexdigest())
    if len(files)>4096 or len(dirs)>1024:raise Refused("runtime tree budget")
    return files,dirs

def prepare_original_runtime(runtime,reference):
    verified_runtime(runtime)
    manifest=ROOT/"tools/icloud-direct-lab/audit/one-original-child-manifest.json"
    raw=manifest.read_bytes()
    if hashlib.sha256(raw).hexdigest()!=EXTRA_MANIFEST_SHA:raise Refused("original child manifest mismatch")
    hashes=json.loads(raw,object_pairs_hook=exact_object)
    if set(hashes)!={"one_original.py","one_original_entry.py","reference_input.py"}:raise Refused("original child manifest shape")
    for name,sha in hashes.items():
        raw=pathlib.Path(__file__).with_name(name).read_bytes()
        if hashlib.sha256(raw).hexdigest()!=sha:raise Refused("original child source changed")
        with (runtime/name).open("xb") as f:f.write(raw)
    with (runtime/"owner-reference.json").open("xb") as f:f.write(encode_reference(reference))
    return inventory(runtime)

def clean_exact_runtime(held,expected):
    """Known own runtime only. All child processes exited before call."""
    held.verify()
    if inventory(held.path)!=expected:return False
    files,dirs=expected;directory_handles=[]
    try:
        for rel in sorted(dirs,key=lambda p:(len(p.parts),str(p))):
            directory_handles.append(Handle(held.path/rel,directory=True))
        # Exact handle read+delete; no arbitrary/path-recursive deletion.
        for rel,(n,sha) in files.items():
            with Handle(held.path/rel,delete=True) as h:
                if h.initial.volume!=held.verify():raise Refused("runtime volume mismatch")
                if n:
                    data=h.read(n)
                    if len(data)!=n or hashlib.sha256(data).hexdigest()!=sha:raise Refused("runtime file changed")
                elif h.initial.size_hi or h.initial.size_lo or hashlib.sha256(b"").hexdigest()!=sha:
                    raise Refused("runtime empty file changed")
                h.delete_exact()
    finally:
        for h in reversed(directory_handles):h.close()
    for rel in sorted(dirs,key=lambda p:(-len(p.parts),str(p))):
        p=held.path/rel;s=p.lstat()
        if stat.S_ISLNK(s.st_mode) or getattr(s,"st_file_attributes",0)&0x400:raise Refused("runtime directory changed")
        p.rmdir()  # Empty directory only; no recursion.
    return not any(held.path.iterdir())

def run_confirmed(observe_requested=False):
    if not activated() or not visible_parent_console() or c.WinDLL("shell32").IsUserAnAdmin():
        raise Refused("one original trial disabled or not visible ordinary console")
    try:consume_one_time_trial(BASE/MARKER)
    except BaseException:return {"status":"unavailable","phase":"trial_consumed"}
    try:reference=consume_reference()
    except BaseException:return {"status":"unavailable","phase":"reference"}
    run=BASE/("one-original-trial-"+uuid.uuid4().hex)
    runtime=run/"runtime";output=run/"output"
    try:
        run.mkdir(exist_ok=False);expected=prepare_original_runtime(runtime,reference);output.mkdir(exist_ok=False)
    except BaseException:return {"status":"unavailable","phase":"manifest_runtime"}
    k,u,a,o=apis();profile="iPixly.OneOriginal."+uuid.uuid4().hex
    sid=c.c_void_p();actual=c.c_void_p();created=False;profile_path=None
    pi=PI();job=None;attr=None;initialized=False;phase="profile";proof=None
    result={"status":"unavailable","phase":phase}
    with HeldDirectory(run,"runtime") as runtime_held,HeldDirectory(run,"output") as output_held:
        try:
            if u.DeriveAppContainerSidFromAppContainerName(profile,c.byref(sid))!=0:raise Refused("profile derive")
            token_sid=sid_string(k,a,sid);old=folder(u,o,token_sid)
            if not mapping_absent(token_sid) or (old is not None and old.exists()):raise Refused("profile preexists")
            cap,cap_array,cap_buf=capability_for_new_profile(sid)
            old_sig=signal.signal(signal.SIGINT,signal.SIG_IGN)
            try:
                hr=u.CreateAppContainerProfile(profile,"iPixly original trial","One approved original",c.cast(cap_array,c.c_void_p),1,c.byref(actual))
                if hr!=0:raise Refused("profile creation refused")
                created=True
            finally:signal.signal(signal.SIGINT,old_sig)
            if sid_string(k,a,actual)!=token_sid:raise Refused("profile SID mismatch")
            profile_path=folder(u,o,token_sid)
            if profile_path is None:raise Refused("profile path unavailable")
            phase="acl";grant(runtime,token_sid,"RX");grant(output,token_sid,"M")
            runtime_held.verify();output_held.verify()
            phase="startup_attributes"
            n=c.c_size_t();k.InitializeProcThreadAttributeList(None,1,0,c.byref(n))
            attr=c.create_string_buffer(n.value)
            if not k.InitializeProcThreadAttributeList(attr,1,0,c.byref(n)):raise Refused("startup attributes refused")
            initialized=True;cap.AppContainerSid=actual.value
            if not k.UpdateProcThreadAttribute(attr,0,0x00020009,c.byref(cap),c.sizeof(cap),None,None):raise Refused("capability attribute refused")
            sx=SX();sx.StartupInfo.cb=c.sizeof(SX);sx.lpAttributeList=c.cast(attr,c.c_void_p)
            sx.StartupInfo.lpTitle="iPixly one original Apple trial"
            exe=runtime/"python.exe";entry=runtime/"one_original_entry.py"
            args=(str(exe),"-I","-B",str(entry),str(output))
            if observe_requested is True:args+=("--session-shape",)
            cmd=c.create_unicode_buffer(subprocess.list2cmdline(args))
            env={"SYSTEMROOT":os.environ["WINDIR"],"WINDIR":os.environ["WINDIR"],
                 "PATH":str(pathlib.Path(os.environ["WINDIR"])/"System32"),
                 "LOCALAPPDATA":str(profile_path),"APPDATA":str(profile_path),"USERPROFILE":str(profile_path),
                 "HOMEDRIVE":profile_path.drive,"HOMEPATH":str(profile_path.relative_to(profile_path.anchor)),
                 "SystemDrive":pathlib.Path(os.environ["WINDIR"]).drive,"TEMP":str(output),"TMP":str(output),"PYTHON_JIT":"0"}
            block=c.create_unicode_buffer("\0".join(f"{key}={value}" for key,value in sorted(env.items()))+"\0\0")
            phase="job";job=EmptyJob();phase="process_creation"
            flags=0x00080000|0x00000400|0x00000004|0x00000010
            if not k.CreateProcessW(str(exe),cmd,None,None,False,flags,block,str(runtime),c.byref(sx),c.byref(pi)):
                raise Refused("process creation refused")
            phase="job_membership"
            if not k.AssignProcessToJobObject(job._h,pi.hProcess):raise Refused("job assignment refused")
            held=w.BOOL()
            if not k.IsProcessInJob(pi.hProcess,job._h,c.byref(held)) or not held.value:raise Refused("job membership refused")
            phase="token_validation";verify_child_token(pi.hProcess,actual,cap_array[0].Sid)
            phase="resume"
            if k.ResumeThread(pi.hThread)!=1:raise Refused("resume refused")
            phase="child_wait";start=time.monotonic()
            while time.monotonic()-start<300:
                state=k.WaitForSingleObject(pi.hProcess,100)
                if state==0:break
                if state!=258:raise Refused("child wait failed")
            else:
                phase="child_deadline";raise Refused("child deadline")
            ec=w.DWORD()
            if not k.GetExitCodeProcess(pi.hProcess,c.byref(ec)):raise Refused("child exit unavailable")
            phase="runtime_integrity"
            if inventory(runtime)!=expected:raise Refused("runtime changed")
            phase="controlled_output"
            if SCHEMA_FILE in output_held.names():
                if observe_requested is not True:raise Refused("unexpected session observation")
                with output_held.file(SCHEMA_FILE) as shape:
                    observed=validate_session_shape(json.loads(shape.read(SCHEMA_LIMIT).decode("utf8"),object_pairs_hook=exact_object))
                    persist_session_shape(BASE,observed)
                    shape.delete_exact()
            if ec.value==1 and output_held.names()=={"aggregate.json"}:
                with output_held.file("aggregate.json") as failure:
                    obj=json.loads(failure.read(1024).decode("utf8"),object_pairs_hook=exact_object)
                    if (type(obj) is not dict or set(obj)!={"status","phase"} or obj["status"]!="unavailable" or
                        type(obj["phase"]) is not str or obj["phase"] not in ONE_PHASES):
                        raise Refused("invalid child failure")
                    phase=obj["phase"];failure.delete_exact()
                raise Refused("child refused")
            proof=RetainedProof(output_held,reference,ec.value)
            result=proof.result
        except BaseException:result={"status":"unavailable","phase":phase}
        finally:
            child_done=True
            if pi.hProcess:
                if k.WaitForSingleObject(pi.hProcess,0)!=0:
                    if job:job.close()
                    if k.WaitForSingleObject(pi.hProcess,2000)!=0:k.TerminateProcess(pi.hProcess,1)
                    child_done=k.WaitForSingleObject(pi.hProcess,5000)==0
                k.CloseHandle(pi.hThread);k.CloseHandle(pi.hProcess)
            if job:job.close()
            if initialized:k.DeleteProcThreadAttributeList(attr)
            if actual.value:a.FreeSid(actual)
            clean=child_done
            if created:
                hr=u.DeleteAppContainerProfile(profile);after=folder(u,o,token_sid)
                clean=clean and hr==0 and mapping_absent(token_sid) and (after is None or not after.exists()) and (profile_path is None or not profile_path.exists())
            if sid.value:a.FreeSid(sid)
            try:
                if not child_done or not clean_exact_runtime(runtime_held,expected):clean=False
            except BaseException:clean=False
            if not clean:result={"status":"cleanup_unconfirmed","phase":result.get("phase","cleanup")}
            if proof:
                if result.get("status")=="ok":result={**result,"retained":True,"trial_id":run.name}
                proof.close()
    try:
        if runtime.is_dir() and not any(runtime.iterdir()):runtime.rmdir()
    except OSError:result={"status":"cleanup_unconfirmed","phase":result.get("phase","cleanup")}
    return result

def main(argv):
    if argv!=["--owner-one-original"] or not activated():
        print("Inactive. One-original trial disabled pending review.")
        return 1
    if not visible_parent_console():return 1
    print("Одна заранее указанная фотография из iCloud. Сравнение точного SHA-256, без добавления в архив.")
    print("Изолированный интернет-доступ, проверенные адреса Apple; не системный firewall. Сессия только в памяти.")
    print("Введите ONE ORIGINAL YES и Enter для одной попытки. Пароль вводите только в следующем отдельном окне.")
    print("Optional: inspect only current app-owned session shape (fixed cookie labels, scope/flags, aggregate counts; no values).")
    print("For both checks type ONE ORIGINAL AND SESSION SHAPE YES. Otherwise type ONE ORIGINAL YES.")
    choice=input().strip()
    if choice not in ("ONE ORIGINAL YES","ONE ORIGINAL AND SESSION SHAPE YES"):return 1
    observe_requested=choice=="ONE ORIGINAL AND SESSION SHAPE YES"
    # Previous attempt or existing result is never overwritten or repeated.
    if os.path.lexists(BASE/RESULT) or os.path.lexists(BASE/MARKER) or os.path.lexists(BASE/SCHEMA_RESULT):return 1
    try:result=run_confirmed(observe_requested)
    except BaseException:result={"status":"unavailable","phase":"parent_failure"}
    if observe_requested and not os.path.lexists(BASE/SCHEMA_RESULT):
        try:persist_session_shape(BASE,{"status":"not_observed"})
        except BaseException:pass
    try:result=persist_parent_result(BASE,result)
    except BaseException:
        print('{"status":"unavailable","phase":"result_persistence"}')
        return 1
    print(json.dumps(result))
    return 0 if result.get("status")=="ok" else 1
if __name__=="__main__":raise SystemExit(main(sys.argv[1:]))
