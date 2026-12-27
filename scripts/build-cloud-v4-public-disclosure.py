"""Offline public source disclosure candidate for exact 9deeaf6 V4 package.

No network, account, provider import, feature activation, installer or upload.
Inputs are independently downloaded fixed public sources and verified wheelhouse.
"""
import argparse,hashlib,json,os,stat,subprocess,tarfile,zipfile
from pathlib import Path,PurePosixPath

ROOT=Path(__file__).resolve().parent.parent
LAB=ROOT/"tools/icloud-direct-lab"
MANIFEST_SHA="1f42c93383e99d947a147f6eec23760af546b2d8d49e0afe10a9497b025b9e43"
WHEEL_INV_SHA="78d48854d09b8ed22c03aa60ed48e083e54f7407bf399f0d9fd3007ad8ae6e0a"
PYTHON_EMBED_SHA="52b9775fe08eb7344068fb2ea161482cd78fdccbbe921603271cd60aaaec5964"
SOURCES={
 "certifi-2026.10.23.tar.gz":("a9895e6e2758b371e0545e321a3a8fd1fcfd9829ada8824a936dfb16aaaf36cd","https://pypi.org/project/certifi/2026.10.23/#files"),
 "fido2-2.2.1.tar.gz":("85787428a94c3f8eaf72f0ff30afba983b559a1b1b795c93318c81b4ad4062c4","https://pypi.org/project/fido2/2.2.1/#files"),
 "tqdm-4.70.1.tar.gz":("cefd0eca11b2a37a3aee776544d4f4ae913f02688135b5556b8788dfa474afc4","https://pypi.org/project/tqdm/4.70.1/#files"),
 "Python-3.14.11.tar.xz":("700b6544c39dab58dcde2d9358e77a3408995aa1bf9fa6eb51105432fe4e6335","https://www.python.org/downloads/release/python-31411/"),
}
def sha(b):return hashlib.sha256(b).hexdigest()
def check(ok,what):
    if not ok:raise ValueError(what)
def read(p,expected=None):
    s=p.lstat();check(stat.S_ISREG(s.st_mode) and s.st_nlink==1 and not s.st_file_attributes&0x400,"nonordinary source artifact")
    check(s.st_size<=64*1024*1024,"source file budget")
    b=p.read_bytes();check(len(b)==s.st_size,"source length changed")
    if expected:check(sha(b)==expected,"source integrity "+p.name)
    return b
def safe(rel):
    p=PurePosixPath(rel);check(rel==p.as_posix() and not p.is_absolute() and all(x not in ("",".","..") and ":" not in x for x in p.parts),"unexpected relative member")
    return p
def canonical(obj):return (json.dumps(obj,indent=2,sort_keys=True,ensure_ascii=True)+"\n").encode()
def plan(package,source,artifacts):
    # Existing exact local gate remains authoritative, and this does not ever
    # mark it public or activate it.
    subprocess.run(["node",str(ROOT/"scripts/verify-cloud-v4-local-pin.mjs"),"--package-root",str(package)],check=True,timeout=30)
    raw=read(package/"package-manifest.json",MANIFEST_SHA);m=json.loads(raw);rt=package/"runtime"
    inv_raw=read(LAB/"audit/wheel-inventory-win314.json",WHEEL_INV_SHA);inv=json.loads(inv_raw)
    check(len(inv)==35,"wheel count")
    for w in inv:
        b=read(artifacts/"wheelhouse-win314"/safe(w["file"]),w["sha256"]);check(len(b)==w["bytes"],"wheel length")
    read(artifacts/"python-3.14.11-embed-amd64.zip",PYTHON_EMBED_SHA)
    # Original unmodified source wheel also needed by reviewed patch builder.
    iw=next(w for w in inv if w["name"]=="icloudpd")
    read(artifacts/iw["file"],iw["sha256"])
    out={}
    def put(name,b):
        safe(name);check(name not in out,"duplicate disclosure member");out[name]=b
    for name,(hash_,url) in SOURCES.items():put("upstream/"+name,read(source/name,hash_))
    check(len(m["licenses"])==43,"notice count")
    for rel,hash_ in m["licenses"].items():put("notices/"+rel,read(rt/safe(rel),hash_))
    put("runtime-package-manifest.json",raw);put("wheel-inventory-win314.json",inv_raw)
    # Exact distributed source form for covered pure-Python packages and
    # their data, including MPL certifi CA bundle and FIDO public suffix list.
    # Restrict to manifested source/data, never copy runtime binaries or caches.
    for rel,meta in sorted(m["files"].items()):
        if rel.startswith(("packages/certifi/","packages/fido2/","packages/tqdm/")) and PurePosixPath(rel).suffix in (".py",".pem",".dat",".typed",".txt"):
            put("distributed-source/"+rel,read(rt/safe(rel),meta["sha256"]))
    check("distributed-source/packages/certifi/cacert.pem" in out and "distributed-source/packages/fido2/public_suffix_list.dat" in out,"MPL data missing")
    # Actual MIT modified upstream source and active reviewed worker sources.
    changed=("packages/pyicloud_ipd/base.py","packages/pyicloud_ipd/session.py","packages/icloudpd/authentication.py",*m["local_dependency_changes"])
    for rel in changed:put("distributed-source/"+rel,read(rt/safe(rel),m["files"][rel]["sha256"]))
    for rel,meta in sorted(m["files"].items()):
        if "/" not in rel and rel.endswith(".py"):put("distributed-source/"+rel,read(rt/rel,meta["sha256"]))
    for rel in ("scripts/build-cloud-provider-package.py","scripts/build-cloud-provider-v4-package.py","scripts/verify-cloud-v4-local-pin.mjs","scripts/build-cloud-v4-public-disclosure.py",
                "tools/icloud-direct-lab/audit/native-provider-bridge-manifest.json","tools/icloud-direct-lab/audit/native-provider-v4-manifest.json","LICENSE"):
        put("rebuild/"+rel,read(ROOT/rel))
    original=json.loads(read(LAB/"audit/native-provider-bridge-manifest.json",m["base_source_manifest_sha256"]))
    v4=json.loads(read(LAB/"audit/native-provider-v4-manifest.json",m["v4_source_manifest_sha256"]))
    for name,hash_ in {**original["children"],**original["build_sources"],**v4["children"]}.items():put("rebuild/tools/icloud-direct-lab/"+name,read(LAB/name,hash_))
    notice="""iPixly 0.3.5 experimental iCloud provider source disclosure candidate
The exact source form of MPL-covered components is provided free of charge in this bundle:
certifi 2026.10.23, fido2 2.2.1 (public suffix data and applicable code), tqdm 4.70.1.
Corresponding upstream source archives and exact distributed source/data are included.
MPL-2.0 terms: https://www.mozilla.org/en-US/MPL/2.0/ .
PSF Python 3.14.11 source and notices, BSD/MIT/Apache and other dependency notices are included.
Exact modified MIT source and deterministic rebuild inputs are included; upstream binary
wheel URLs and hashes are in wheel-inventory-win314.json. Obtain the matching source
disclosure archive free of charge from the same iPixly release download location
as the experimental installer; this candidate does not claim it has been published.
No private account, cookies, media, session or archive data belongs in this bundle.
The runtime manifest remains local-only; disclosure alone never authorizes public activation.
"""
    put("SOURCE-OFFER.txt",notice.encode())
    manifest={"kind":"public-source-disclosure-candidate","version":"0.3.5","runtime_manifest_sha256":MANIFEST_SHA,"public_activation":False,
        "source_archives":{n:{"sha256":h,"release":url} for n,(h,url) in SOURCES.items()},
        "wheel_count":len(inv),"notice_count":len(m["licenses"]),"files":{n:{"sha256":sha(b),"bytes":len(b)} for n,b in sorted(out.items())}}
    put("disclosure-manifest.json",canonical(manifest));return out
def verify_zip(path,expected):
    with zipfile.ZipFile(path) as z:
        check(len(z.infolist())==len(expected),"disclosure member count")
        check(set(z.namelist())==set(expected),"unexpected disclosure content")
        for n,b in expected.items():
            member=z.getinfo(n);check(member.file_size==len(b) and z.read(n)==b,"disclosure proof "+n)
def main():
    p=argparse.ArgumentParser();p.add_argument("--package",type=Path,required=True);p.add_argument("--sources",type=Path,required=True);p.add_argument("--artifacts",type=Path,required=True);p.add_argument("--out",type=Path,required=True);p.add_argument("--verify-only",action="store_true");a=p.parse_args()
    expected=plan(a.package,a.sources,a.artifacts)
    if not a.verify_only:
        with zipfile.ZipFile(a.out,"x",compression=zipfile.ZIP_STORED) as z:
            for n,b in sorted(expected.items()):
                i=zipfile.ZipInfo(n,(2026,1,1,0,0,0));i.external_attr=0o100644<<16;z.writestr(i,b)
    verify_zip(a.out,expected)
    print(json.dumps({"status":"verified-source-disclosure-candidate-not-public-activation","files":len(expected),"bytes":a.out.stat().st_size,"sha256":sha(a.out.read_bytes()),"manifest_sha256":sha(expected["disclosure-manifest.json"])}))
if __name__=="__main__":main()
