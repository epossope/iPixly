#!/usr/bin/env python3
"""Reproducible, local-only pinned iCloud provider runtime. No login/launch."""
from pathlib import Path,PurePosixPath
import argparse,hashlib,json,os,re,stat,struct,subprocess,sys,zipfile
ROOT=Path(__file__).resolve().parents[1]
LAB=ROOT/"tools/icloud-direct-lab"
sys.path.insert(0,str(LAB))
SOURCE_COMMIT="502fa6f0e62c48707e5b13e20ee5d8a8d00cc0ff"
SOURCE_MANIFEST_SHA="6bbd4821a7627207793b238fe93c8b10fa8ec3cfddebc0d0b7525e325e770eae"
WHEEL_INVENTORY_SHA="78d48854d09b8ed22c03aa60ed48e083e54f7407bf399f0d9fd3007ad8ae6e0a"
RUNTIME_SHA="52b9775fe08eb7344068fb2ea161482cd78fdccbbe921603271cd60aaaec5964"
BASELINE={"files":2156,"directories":206,"bytes":45699347,
    "tree":"227c215079e9d4fbbe98598121928bc88960bccca22cd3dfcb747f6aaf43eb11",
    "dirs":"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b"}
ACTIVE_LOCAL={"files":2156,"directories":206,"bytes":45699396,
    "tree":"652bd6a2fa5fdfdb6a4e8bc8bdda9e034e645edb767ff476cb8039eccc102a21",
    "dirs":"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b"}
ACTIVATE={
    "provider_ipc_child.py":b"LIVE_NATIVE_PROVIDER_IPC_ENABLED",
    "provider_worker.py":b"LIVE_PROVIDER_WORKER_ENABLED",
    "worker_native_input.py":b"LIVE_NATIVE_INPUT_ENABLED",
    "metadata_probe.py":b"LIVE_METADATA_ENABLED",
    "one_original.py":b"ONE_ORIGINAL_ENABLED",
}
MAX_BYTES=64*1024*1024
def require(ok,message):
    if not ok:raise RuntimeError(message)
def digest(data):return hashlib.sha256(data).hexdigest()
def ordinary(p,directory=False):
    p=Path(p)
    require(p.is_absolute(),"absolute input required")
    for x in (*reversed(p.parents),p):
        s=x.lstat()
        require(not stat.S_ISLNK(s.st_mode) and not getattr(s,"st_file_attributes",0)&0x400,"reparse input refused")
    s=p.lstat()
    require(stat.S_ISDIR(s.st_mode) if directory else stat.S_ISREG(s.st_mode) and s.st_nlink==1,"input shape")
    return p
def read(p,max_size=MAX_BYTES):
    p=ordinary(p);require(p.stat().st_size<=max_size,"input size")
    return p.read_bytes()
def json_exact(raw):
    def exact(pairs):
        out={}
        for k,v in pairs:
            require(k not in out,"duplicate JSON field");out[k]=v
        return out
    return json.loads(raw.decode("utf8"),object_pairs_hook=exact)
def checked_member(name):
    p=PurePosixPath(name)
    require(not p.is_absolute() and p.parts and not any(x in (".","..") or not x or x.endswith((" ",".")) or ":" in x or "\\" in x
        or x.split(".")[0].upper() in {"CON","PRN","AUX","NUL",*(f"COM{i}" for i in range(1,10)),*(f"LPT{i}" for i in range(1,10))}
        for x in p.parts),"archive member path")
    require(str(p)==name and re.fullmatch(r"[A-Za-z0-9_.+/\-]{1,500}",name),"archive member name")
    return p
def write_new(path,data):
    path.parent.mkdir(parents=True,exist_ok=True)
    with path.open("xb") as f:f.write(data)
def source_files():
    raw=read(LAB/"audit/native-provider-bridge-manifest.json",64*1024)
    require(digest(raw)==SOURCE_MANIFEST_SHA,"source manifest pin")
    obj=json_exact(raw)
    require(set(obj)=={"children","build_sources"} and len(obj["children"])==15 and len(obj["build_sources"])==4,"source manifest shape")
    for group in obj.values():
        for name,sha in group.items():
            require(PurePosixPath(name).name==name and digest(read(LAB/name))==sha,"reviewed source pin")
    return obj
def tree_inventory(root):
    files={};dirs=[]
    for directory,names,filenames in os.walk(root,topdown=True,followlinks=False):
        base=Path(directory)
        for n in names+filenames:
            p=base/n;s=p.lstat();rel=p.relative_to(root).as_posix()
            require(not getattr(s,"st_file_attributes",0)&0x400 and not stat.S_ISLNK(s.st_mode),"runtime reparse")
            checked_member(rel)
            if n in names:
                require(stat.S_ISDIR(s.st_mode),"runtime directory");dirs.append(rel)
            else:
                require(stat.S_ISREG(s.st_mode) and s.st_nlink==1,"runtime file")
                with p.open("rb") as f:h=hashlib.file_digest(f,"sha256").hexdigest()
                files[rel]={"bytes":s.st_size,"sha256":h}
    require(len(files)+len(dirs)<2600,"runtime tree budget")
    h=hashlib.sha256();dh=hashlib.sha256();total=0
    for name,m in sorted(files.items()):
        b=name.encode("ascii");h.update(struct.pack("<H",len(b)));h.update(b)
        h.update(struct.pack("<Q",m["bytes"]));h.update(bytes.fromhex(m["sha256"]))
        total+=m["bytes"]
    for name in sorted(dirs):
        b=name.encode("ascii");dh.update(struct.pack("<H",len(b)));dh.update(b)
    require(total<=MAX_BYTES,"runtime byte budget")
    return {"files":len(files),"directories":len(dirs),"bytes":total,"tree":h.hexdigest(),"dirs":dh.hexdigest()},files,sorted(dirs)
def unpack_runtime(artifacts,runtime,source):
    raw=read(artifacts/"python-3.14.11-embed-amd64.zip")
    require(digest(raw)==RUNTIME_SHA,"PSF runtime pin")
    import io
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        require(len(z.infolist())==37 and sum(i.file_size for i in z.infolist())<=MAX_BYTES,"PSF archive shape")
        for i in z.infolist():
            p=checked_member(i.filename);require(len(p.parts)==1 and not i.is_dir(),"PSF path")
            write_new(runtime/p,z.read(i))
    inv_raw=read(LAB/"audit/wheel-inventory-win314.json",256*1024)
    require(digest(inv_raw)==WHEEL_INVENTORY_SHA,"wheel inventory pin")
    inventory=json_exact(inv_raw);require(len(inventory)==35,"wheel count")
    from prepared_patch import prepared_sources # exact source_files() verified before this import
    source_wheel=artifacts/"icloudpd-1.36.2-py3-none-any.whl"
    _,patched=prepared_sources(ordinary(source_wheel))
    seen=set();licenses={}
    for item in inventory:
        name=item["file"];require(re.fullmatch(r"[A-Za-z0-9_.+-]+\.whl",name),"wheel filename")
        wheel=read(artifacts/"wheelhouse-win314"/name)
        require(len(wheel)==item["bytes"] and digest(wheel)==item["sha256"],"wheel pin")
        with zipfile.ZipFile(io.BytesIO(wheel)) as z:
            for i in z.infolist():
                if i.is_dir():continue
                rel=checked_member(i.filename)
                require(not stat.S_ISLNK(i.external_attr>>16) and not i.filename.endswith(".pth"),"wheel linked/install hook")
                key=i.filename.casefold();require(key not in seen,"wheel collision");seen.add(key)
                data=z.read(i)
                if name=="icloudpd-1.36.2-py3-none-any.whl" and i.filename in patched:data=patched[i.filename].encode("utf8")
                write_new(runtime/"packages"/rel,data)
        for path,sha in item["license_files"].items():
            require(digest(read(runtime/"packages"/checked_member(path)))==sha,"wheel license pin")
            licenses["packages/"+path]=sha
    require((runtime/"LICENSE.txt").is_file(),"PSF license absent")
    licenses["LICENSE.txt"]=digest(read(runtime/"LICENSE.txt"))
    for name,sha in source["children"].items():
        data=read(LAB/name);require(digest(data)==sha,"child source pin")
        write_new(runtime/name,data)
    return licenses
def activate_local_copy(runtime):
    changes={}
    for name,flag in ACTIVATE.items():
        p=runtime/name;old=read(p);a=flag+b"=False";b=flag+b"=True"
        require(old.count(a)==1 and b not in old,"local activation anchor")
        new=old.replace(a,b,1);p.write_bytes(new)
        changes[name]={"disabled_sha256":digest(old),"local_sha256":digest(new)}
    return changes
def patch_local_windows_import(runtime):
    # Pinned jaraco.context robust_remover() performs platform.system() at
    # import, which can spawn three Windows version probes. On this Windows-
    # only local runtime sys.platform is equivalent and avoids subprocesses.
    rel="packages/jaraco/context/__init__.py";p=runtime/rel;old=read(p)
    before="f94887f6406140c935243051a35662f83c5568e59f40b55bc2504a0e3de32e64"
    after="e81e0898b9daf82a8fae21d68dd650e5ffd00f4917979887fd388872e571d8eb"
    a=b"if platform.system() == 'Windows'";b=b"if sys.platform == 'win32'"
    require(digest(old)==before and old.count(a)==1,"jaraco Windows import pin")
    new=old.replace(a,b,1);require(digest(new)==after,"jaraco generated source pin")
    p.write_bytes(new)
    changes={rel:{"upstream_sha256":before,"local_sha256":after}}
    # keyring is imported by pinned utils, not invoked by native auth.
    # Its module-level platform.system() has the same Windows subprocess
    # fallback. Keep non-Windows behavior and exact data/config selection.
    rel="packages/keyring/util/platform_.py";p=runtime/rel;old=read(p)
    before="961b062966686c4becced34e928b54a0daa21d4849ec6e043427dd0f0a76c150"
    after="8456c45c54641e3df74f7ddd956c622883d6743d48f84e4e09457f08c9b8fdc6"
    require(digest(old)==before and old.count(b"import platform\n")==1,"keyring platform pin")
    new=old.replace(b"import platform\n",b"import platform\nimport sys\n",1)
    marker=b"# by default, use Unix convention\n"
    require(new.count(marker)==1 and new.count(b"+ platform.system()")==2,"keyring selector anchors")
    new=new.replace(marker,marker+b"_SYSTEM = 'Windows' if sys.platform == 'win32' else platform.system()\n",1)
    new=new.replace(b"+ platform.system()",b"+ _SYSTEM")
    require(digest(new)==after,"keyring generated source pin")
    p.write_bytes(new);changes[rel]={"upstream_sha256":before,"local_sha256":after}
    return changes

def import_probe(runtime,active):
    # No provider construction, no main() invocation. Audit-sandbox exact
    # package imports only, no network/process/file writes, no ambient home.
    body=r'''import sys,pathlib,os,logging
root=pathlib.Path(sys.argv[1]);active=sys.argv[2]=="1"
sys.path.insert(0,str(root))
denied=[]
def audit(event,args):
    if event in {"socket.connect","socket.getaddrinfo","socket.gethostbyname","subprocess.Popen","os.system","os.mkdir","os.remove","os.rename","os.rmdir"}:
        denied.append(event);raise PermissionError("offline import proof")
    if event=="open":
        name,mode,flags=args
        if isinstance(name,(str,bytes,os.PathLike)) and os.fsdecode(name).lower()==os.devnull.lower():return
        if flags&(os.O_WRONLY|os.O_RDWR|os.O_CREAT|os.O_TRUNC|os.O_APPEND):
            denied.append("write");raise PermissionError("offline import proof")
        if isinstance(name,(str,bytes,os.PathLike)):
            p=pathlib.Path(os.fsdecode(name)).resolve()
            if not p.is_relative_to(root) and not p.is_relative_to(pathlib.Path(os.environ["WINDIR"]).resolve()):
                denied.append("ambient read");raise PermissionError("offline import proof")
sys.addaudithook(audit);logging.disable(100)
import importlib.util,provider_ipc_child
assert importlib.util.find_spec("pyicloud_ipd") is None
provider_ipc_child.bootstrap_provider()
import provider_worker,worker_native_input,metadata_probe,one_original
from pyicloud_ipd import base,session
mods=(provider_ipc_child,provider_worker,worker_native_input,metadata_probe,one_original,base,session)
assert all(pathlib.Path(m.__file__).resolve().is_relative_to(root) for m in mods)
assert all(v is active for v in (provider_ipc_child.LIVE_NATIVE_PROVIDER_IPC_ENABLED,provider_worker.LIVE_PROVIDER_WORKER_ENABLED,worker_native_input.LIVE_NATIVE_INPUT_ENABLED,metadata_probe.LIVE_METADATA_ENABLED,one_original.ONE_ORIGINAL_ENABLED))
assert not denied
print("offline exact package imports verified")'''
    # All temporary paths remain inside ignored package build parent; no
    # stock jar/password/provider input or actual child start.
    env={"WINDIR":os.environ["WINDIR"],"SYSTEMROOT":os.environ["WINDIR"],
         "PATH":str(Path(os.environ["WINDIR"])/"System32"),"TEMP":str(runtime.parent),
         "TMP":str(runtime.parent),"LOCALAPPDATA":str(runtime.parent),"APPDATA":str(runtime.parent),
         "USERPROFILE":str(runtime.parent),"PYTHON_JIT":"0"}
    subprocess.run([str(runtime/"python.exe"),"-I","-B","-c",body,str(runtime),"1" if active else "0"],cwd=runtime,env=env,check=True,timeout=30)
def build(artifacts,profile,ack):
    artifacts=ordinary(artifacts,directory=True)
    active=profile=="local-owner-selected-original"
    require(not active or ack,"local-only package requires explicit acknowledgement")
    source=source_files()
    if active:out=ROOT/"app/src-tauri/cloud-provider-local"
    else:out=ROOT/"target/cloud-provider-review-disabled"
    out.parent.mkdir(parents=True,exist_ok=True);ordinary(out.parent,directory=True)
    require(not os.path.lexists(out),"fresh output required; existing package preserved")
    out.mkdir(exist_ok=False);runtime=out/"runtime";runtime.mkdir()
    licenses=unpack_runtime(artifacts,runtime,source)
    baseline,_,_=tree_inventory(runtime);require(baseline==BASELINE,"reviewed disabled tree mismatch")
    changes=activate_local_copy(runtime) if active else {}
    dependency_changes=patch_local_windows_import(runtime) if active else {}
    proof,files,dirs=tree_inventory(runtime)
    require(proof==(ACTIVE_LOCAL if active else BASELINE),"profile tree pin")
    # Default disabled baseline is verified byte-for-byte, never executed.
    # The explicitly local active package has reviewed Windows import fixes
    # and must prove exact imports with no writes/network/process attempts.
    if active:
        import_probe(runtime,active)
        require(tree_inventory(runtime)==(proof,files,dirs),"import changed package")
    manifest={"profile":profile,"source_commit":SOURCE_COMMIT,"source_manifest_sha256":SOURCE_MANIFEST_SHA,
        "python_archive_sha256":RUNTIME_SHA,"wheel_inventory_sha256":WHEEL_INVENTORY_SHA,
        "disabled_baseline":baseline,"proof":proof,"activated_source_changes":changes,"local_dependency_changes":dependency_changes,
        "licenses":licenses,"files":files,"directories":dirs,"offline_import":active,
        "live_launch_tested":False,"public_distribution":False}
    write_new(out/"package-manifest.json",json.dumps(manifest,indent=2,sort_keys=True).encode("utf8"))
    print(json.dumps({"profile":profile,"proof":proof,"licenses":len(licenses),"manifest_sha256":digest((out/"package-manifest.json").read_bytes())}))
def main():
    parser=argparse.ArgumentParser()
    parser.add_argument("--artifacts",type=Path,required=True)
    parser.add_argument("--profile",choices=("review-disabled","local-owner-selected-original"),default="review-disabled")
    parser.add_argument("--acknowledge-local-only",action="store_true")
    a=parser.parse_args();build(a.artifacts,a.profile,a.acknowledge_local_only)
if __name__=="__main__":main()