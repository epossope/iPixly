#!/usr/bin/env python3
"""Build isolated zero-network V4 fixture; never bundled or live provider."""
from pathlib import Path
import argparse,hashlib,importlib.util,io,json,os,subprocess,sys,zipfile
HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location("provider_builder_util",HERE/"build-cloud-provider-package.py")
base=importlib.util.module_from_spec(spec);spec.loader.exec_module(base)
ROOT=base.ROOT;LAB=base.LAB
SOURCE_MANIFEST="ad1828336b44ea4152220a5d6169e8cf23cbb241b9da9f73f17d0bef2c7cd846"
EXPECTED={"files":43,"directories":1,"bytes":24597054,"tree":"dd1ccf7d91acf53dbca0fa26da8f6b7fa57ed895343d33bf00b2fd67e418d3b7","dirs":"2508afa33c185e4a00537421c428fcdb57ddf5db2e862955768a0ae342a62781"}
SOURCES={"worker_ipc.py","worker_ipc_winpipe.py","multi_original_fixture_v4.py","multi_fixture_media.py","fixture_session_material.py"}
def build(artifact):
    raw=base.read(artifact);base.require(base.digest(raw)==base.RUNTIME_SHA,"PSF fixture pin")
    manifest=base.read(LAB/"audit/native-provider-v4-fixture-manifest.json",64*1024)
    base.require(base.digest(manifest)==SOURCE_MANIFEST,"fixture source manifest")
    m=base.json_exact(manifest)
    base.require(set(m)=={"python_archive_sha256","children","fixture_catalog_sha256"} and m["python_archive_sha256"]==base.RUNTIME_SHA and set(m["children"])==SOURCES,"fixture source scope")
    for n,sha in m["children"].items():base.require(base.digest(base.read(LAB/n))==sha,"fixture source pin")
    cat=base.read(LAB/"audit/synthetic-v4-media.json",64*1024);base.require(base.digest(cat)==m["fixture_catalog_sha256"],"fixture catalog")
    # Verify all fixture bytes reproduce exactly; no user files or provider.
    sys.path.insert(0,str(LAB))
    from multi_fixture_media import resources
    expected={"fixture":"synthetic-only","count":65,"resources":[{"rank":rank,"role":role,"uti":uti,"size":len(data),"sha256":base.digest(data)} for rank in range(65) for role,uti,data in resources(rank)]}
    base.require(base.json_exact(cat)==expected,"fixture media reproducibility")
    out=ROOT/"target/cloud-provider-v4-session-fixture";out.parent.mkdir(parents=True,exist_ok=True);base.ordinary(out.parent,directory=True)
    base.require(not os.path.lexists(out),"fresh fixture output required")
    out.mkdir();runtime=out/"runtime";runtime.mkdir()
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        base.require(len(z.infolist())==37 and sum(i.file_size for i in z.infolist())<=base.MAX_BYTES,"PSF shape")
        for i in z.infolist():
            p=base.checked_member(i.filename);base.require(len(p.parts)==1 and not i.is_dir(),"PSF fixture path")
            base.write_new(runtime/p,z.read(i))
    for n,sha in m["children"].items():
        data=base.read(LAB/n);base.require(base.digest(data)==sha,"fixture child pin");base.write_new(runtime/n,data)
    base.write_new(runtime/"fixture/expected-media.json",cat)
    proof,files,dirs=base.tree_inventory(runtime);base.require(proof==EXPECTED,"fixture tree pin")
    # Embedded stdlib only, no provider/requests package or actual entry launch.
    code=r'''import sys,pathlib,importlib.util,os
root=pathlib.Path(sys.argv[1]);sys.path.insert(0,str(root));denied=[]
def audit(event,args):
    if event.startswith("socket.") or event in {"subprocess.Popen","os.system","os.mkdir","os.remove","os.rename","os.rmdir"}:
        denied.append(event);raise PermissionError("zero network fixture import")
    if event=="open":
        n,mode,flags=args
        if isinstance(n,(str,bytes,os.PathLike)) and os.fsdecode(n).lower()==os.devnull.lower():return
        if flags&(os.O_WRONLY|os.O_RDWR|os.O_CREAT|os.O_TRUNC|os.O_APPEND):
            denied.append("write");raise PermissionError("fixture import write")
        if isinstance(n,(str,bytes,os.PathLike)) and not pathlib.Path(os.fsdecode(n)).resolve().is_relative_to(root) and not pathlib.Path(os.fsdecode(n)).resolve().is_relative_to(pathlib.Path(os.environ["WINDIR"]).resolve()):
            denied.append("ambient read");raise PermissionError("fixture import read")
sys.addaudithook(audit)
import multi_original_fixture_v4,worker_ipc,worker_ipc_winpipe,multi_fixture_media,fixture_session_material
assert all(pathlib.Path(m.__file__).resolve().is_relative_to(root) for m in (multi_original_fixture_v4,worker_ipc,worker_ipc_winpipe,multi_fixture_media,fixture_session_material))
assert importlib.util.find_spec("pyicloud_ipd") is None and importlib.util.find_spec("requests") is None
assert multi_original_fixture_v4.main([])==1
assert not denied
print("zero-network fixture only; no provider modules")'''
    env={"WINDIR":os.environ["WINDIR"],"SYSTEMROOT":os.environ["WINDIR"],"PATH":str(Path(os.environ["WINDIR"])/"System32"),
         "TEMP":str(out),"TMP":str(out),"LOCALAPPDATA":str(out),"APPDATA":str(out),"USERPROFILE":str(out),"PYTHON_JIT":"0"}
    subprocess.run([str(runtime/"python.exe"),"-I","-B","-c",code,str(runtime)],cwd=runtime,env=env,check=True,timeout=30)
    base.require(base.tree_inventory(runtime)==(proof,files,dirs),"fixture import mutated tree")
    result={"profile":"synthetic-v4-session-zero-capability-only","source_manifest_sha256":SOURCE_MANIFEST,"proof":proof,"licenses":{"LICENSE.txt":base.digest(base.read(runtime/"LICENSE.txt"))},"files":files,"directories":dirs,"provider_modules":False,"real_network":False,"public_distribution":False,"native_launch_tested":False}
    base.write_new(out/"package-manifest.json",json.dumps(result,indent=2,sort_keys=True).encode())
    print(json.dumps({"proof":proof,"manifest_sha256":base.digest((out/"package-manifest.json").read_bytes())}))
if __name__=="__main__":
    parser=argparse.ArgumentParser();parser.add_argument("--official-python-zip",type=Path,required=True)
    args=parser.parse_args();build(args.official_python_zip)
