#!/usr/bin/env python3
"""Reproducible distinct V4 local-review package; existing V3 unaffected."""
from pathlib import Path
import argparse,importlib.util,json,os,subprocess,sys
HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location("v3_builder",HERE/"build-cloud-provider-package.py")
base=importlib.util.module_from_spec(spec);spec.loader.exec_module(base)
ROOT=base.ROOT;LAB=base.LAB
V4_MANIFEST="a8b1bdfc78cb65f11ad85f13b832edebf25c86e205933e43a06941605c8bb492"
DISABLED={"files":2161,"directories":206,"bytes":45795028,"tree":"6cbafca0713e41c96756c38fdccb4558d6add929adfaaaebe30e04f2a15f339d","dirs":"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b"}
ACTIVE={"files":2161,"directories":206,"bytes":45795079,"tree":"981bff4c423e0acbd0bbe2809f28d6c41c4fa6d539d658156ec38ac2c280a091","dirs":"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b"}
CHILDREN={"multi_original_iteration.py","multi_original_stream.py","multi_original_broker.py","multi_original_wire_v4.py","remembered_session_candidate.py"}
ACTIVATE={"metadata_probe.py":b"LIVE_METADATA_ENABLED","multi_original_wire_v4.py":b"LIVE_V4_NATIVE_ENABLED","remembered_session_candidate.py":b"LIVE_REMEMBERED_LOCAL_ENABLED"}
def verify():
    core=base.source_files()
    raw=base.read(LAB/"audit/native-provider-v4-manifest.json",64*1024)
    base.require(base.digest(raw)==V4_MANIFEST,"V4 manifest pin")
    v=base.json_exact(raw)
    base.require(set(v)=={"base_manifest_sha256","children"} and v["base_manifest_sha256"]==base.SOURCE_MANIFEST_SHA and set(v["children"])==CHILDREN,"V4 manifest scope")
    for name,sha in v["children"].items():base.require(base.digest(base.read(LAB/name))==sha,"V4 child source pin")
    return core,v["children"]
def activate(runtime):
    changes={}
    for name,flag in ACTIVATE.items():
        file=runtime/name;old=base.read(file);a=flag+b"=False";b=flag+b"=True"
        base.require(old.count(a)==1 and b not in old,"V4 activation anchor")
        new=old.replace(a,b,1);file.write_bytes(new);changes[name]={"disabled_sha256":base.digest(old),"local_sha256":base.digest(new)}
    return changes
def probe(runtime):
    # Actual embedded interpreter starts without packages injection, uses same
    # production V4 bootstrap. Imports only; no auth, main, account or network.
    code=r'''import sys,pathlib,os,logging,importlib.util
root=pathlib.Path(sys.argv[1]);sys.path.insert(0,str(root));denied=[]
def audit(event,args):
    if event in {"socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system","os.mkdir","os.remove","os.rename","os.rmdir"}:
        denied.append(event);raise PermissionError("offline V4 import proof")
    if event=="open":
        name,mode,flags=args
        if isinstance(name,(str,bytes,os.PathLike)) and os.fsdecode(name).lower()==os.devnull.lower():return
        if flags&(os.O_WRONLY|os.O_RDWR|os.O_CREAT|os.O_TRUNC|os.O_APPEND):
            denied.append("write");raise PermissionError("offline V4 import proof")
        if isinstance(name,(str,bytes,os.PathLike)):
            p=pathlib.Path(os.fsdecode(name)).resolve()
            if not p.is_relative_to(root) and not p.is_relative_to(pathlib.Path(os.environ["WINDIR"]).resolve()):
                denied.append("ambient read");raise PermissionError("offline V4 import proof")
sys.addaudithook(audit);logging.disable(100)
import multi_original_wire_v4 as v4
assert importlib.util.find_spec("pyicloud_ipd") is None
v4.bootstrap_provider()
import provider_ipc_child,provider_worker,worker_native_input,metadata_probe,metadata_login_child,one_original,multi_original_iteration,multi_original_broker,multi_original_stream,remembered_session_candidate
from pyicloud_ipd import base,session
modules=(v4,provider_ipc_child,provider_worker,worker_native_input,metadata_probe,metadata_login_child,one_original,multi_original_iteration,multi_original_broker,multi_original_stream,remembered_session_candidate,base,session)
assert all(pathlib.Path(m.__file__).resolve().is_relative_to(root) for m in modules)
assert v4.LIVE_V4_NATIVE_ENABLED and metadata_probe.LIVE_METADATA_ENABLED and metadata_login_child.LIVE_METADATA_ENABLED and remembered_session_candidate.LIVE_REMEMBERED_LOCAL_ENABLED
assert not any((provider_ipc_child.LIVE_NATIVE_PROVIDER_IPC_ENABLED,provider_worker.LIVE_PROVIDER_WORKER_ENABLED,worker_native_input.LIVE_NATIVE_INPUT_ENABLED,one_original.ONE_ORIGINAL_ENABLED))
assert not denied
print("offline exact V4 imports verified; V3 entry disabled in V4 package")'''
    env={"WINDIR":os.environ["WINDIR"],"SYSTEMROOT":os.environ["WINDIR"],"PATH":str(Path(os.environ["WINDIR"])/"System32"),
         "TEMP":str(runtime.parent),"TMP":str(runtime.parent),"LOCALAPPDATA":str(runtime.parent),"APPDATA":str(runtime.parent),"USERPROFILE":str(runtime.parent),"PYTHON_JIT":"0"}
    subprocess.run([str(runtime/"python.exe"),"-I","-B","-c",code,str(runtime)],cwd=runtime,env=env,check=True,timeout=30)
def build(artifacts,active,ack):
    artifacts=base.ordinary(artifacts,directory=True)
    base.require(not active or ack,"explicit V4 local-only acknowledgement required")
    core,children=verify()
    out=ROOT/("app/src-tauri/cloud-provider-v4-session-local" if active else "target/cloud-provider-v4-session-review-disabled")
    out.parent.mkdir(parents=True,exist_ok=True);base.ordinary(out.parent,directory=True)
    base.require(not os.path.lexists(out),"fresh V4 output required")
    out.mkdir();runtime=out/"runtime";runtime.mkdir()
    licenses=base.unpack_runtime(artifacts,runtime,core)
    baseline,_,_=base.tree_inventory(runtime);base.require(baseline==base.BASELINE,"exact disabled V3 base")
    for name,sha in children.items():
        raw=base.read(LAB/name);base.require(base.digest(raw)==sha,"V4 source pin")
        base.write_new(runtime/name,raw)
    disabled,_,_=base.tree_inventory(runtime);base.require(disabled==DISABLED,"V4 disabled tree pin")
    changes=activate(runtime) if active else {}
    dep=base.patch_local_windows_import(runtime) if active else {}
    proof,files,dirs=base.tree_inventory(runtime);base.require(proof==(ACTIVE if active else DISABLED),"V4 active tree pin")
    if active:
        probe(runtime);base.require(base.tree_inventory(runtime)==(proof,files,dirs),"V4 import mutated package")
    manifest={"profile":"local-v4-session-owner-bounded" if active else "review-v4-session-disabled","base_source_manifest_sha256":base.SOURCE_MANIFEST_SHA,
              "v4_source_manifest_sha256":V4_MANIFEST,"python_archive_sha256":base.RUNTIME_SHA,"wheel_inventory_sha256":base.WHEEL_INVENTORY_SHA,
              "disabled_baseline":disabled,"proof":proof,"activated_source_changes":changes,"local_dependency_changes":dep,
              "licenses":licenses,"files":files,"directories":dirs,"offline_import":active,"live_launch_tested":False,"public_distribution":False}
    base.write_new(out/"package-manifest.json",json.dumps(manifest,indent=2,sort_keys=True).encode("utf8"))
    print(json.dumps({"proof":proof,"licenses":len(licenses),"manifest_sha256":base.digest((out/"package-manifest.json").read_bytes())}))
def main():
    parser=argparse.ArgumentParser();parser.add_argument("--artifacts",type=Path,required=True)
    parser.add_argument("--local-v4",action="store_true");parser.add_argument("--acknowledge-local-only",action="store_true")
    args=parser.parse_args();build(args.artifacts,args.local_v4,args.acknowledge_local_only)
if __name__=="__main__":main()
