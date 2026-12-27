"""Prepare/check a distinct experimental public package, never publish or build.

The local package manifest is retained byte-for-byte, and the native runtime
pin is not altered. Public packaging gate requires exact verified disclosure.
"""
import argparse,importlib.util,json,os,stat,subprocess
from pathlib import Path

HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location("disclosure",HERE/"build-cloud-v4-public-disclosure.py")
d=importlib.util.module_from_spec(spec);spec.loader.exec_module(d)
PUBLIC_MANIFEST="public-package-manifest.json"
NOTICE="PUBLIC-SOURCE-OFFER.txt"
DISCLOSURE_NAME="iPixly-0.3.5-iCloud-SourceDisclosure.zip"
PUBLIC_PROFILE="public-v4-experimental-preview"
def write_new(p,b):
    with p.open("xb") as f:f.write(b)
def ordinary_dir(p):
    s=p.lstat();d.check(stat.S_ISDIR(s.st_mode) and not s.st_file_attributes&0x400 and not p.is_symlink(),"unsafe package directory")
def public_manifest(disclosure,expected):
    d.check(disclosure.name==DISCLOSURE_NAME,"source disclosure name")
    return d.canonical({"profile":PUBLIC_PROFILE,"public_distribution":True,"published":False,
        "runtime_manifest_sha256":d.MANIFEST_SHA,"native_tree_sha256":"981bff4c423e0acbd0bbe2809f28d6c41c4fa6d539d658156ec38ac2c280a091",
        "source_disclosure":{"name":DISCLOSURE_NAME,"bytes":disclosure.stat().st_size,"sha256":d.sha(disclosure.read_bytes()),
            "manifest_sha256":d.sha(expected["disclosure-manifest.json"]),"free_of_charge":True},
        "provider":"unofficial experimental iCloud integration; explicit owner sign-in; no password persistence",
        "release_gate":"source disclosure must accompany installer at same release download location; independent final installer/resource and clean owner acceptance required",
        "rendition_fallback_enabled":False})
def notice(public,expected):
    m=json.loads(public)
    return expected["SOURCE-OFFER.txt"]+("\nExperimental iCloud preview (not Apple-authorized client).\n"
        "Source archive: "+DISCLOSURE_NAME+"\nSHA-256: "+m["source_disclosure"]["sha256"]+
        "\nThe corresponding source is available free of charge with the matching experimental installer; retain this notice.\n").encode()
def assert_public(package,manifest,offer):
    ordinary_dir(package);ordinary_dir(package/"runtime")
    d.check({p.name for p in package.iterdir()}=={"runtime","package-manifest.json",PUBLIC_MANIFEST,NOTICE},"unexpected public package root entry")
    d.check(d.read(package/PUBLIC_MANIFEST)==manifest,"public manifest mismatch")
    d.check(d.read(package/NOTICE)==offer,"source offer notice mismatch")
    subprocess.run(["node",str(d.ROOT/"scripts/verify-cloud-v4-local-pin.mjs"),"--package-root",str(package)],check=True,timeout=30)
def main():
    p=argparse.ArgumentParser()
    p.add_argument("--package",type=Path,required=True);p.add_argument("--sources",type=Path,required=True)
    p.add_argument("--artifacts",type=Path,required=True);p.add_argument("--disclosure",type=Path,required=True)
    p.add_argument("--public-root",type=Path,required=True);p.add_argument("--verify-only",action="store_true")
    a=p.parse_args()
    expected=d.plan(a.package,a.sources,a.artifacts)
    d.verify_zip(a.disclosure,expected)
    m=public_manifest(a.disclosure,expected);n=notice(m,expected)
    if not a.verify_only:
        ordinary_dir(a.public_root.parent);a.public_root.mkdir(exist_ok=False)
        (a.public_root/"runtime").mkdir()
        raw=d.read(a.package/"package-manifest.json",d.MANIFEST_SHA);local=json.loads(raw)
        write_new(a.public_root/"package-manifest.json",raw)
        for rel in sorted(local["directories"],key=lambda x:(x.count("/"),x)):
            p=d.safe(rel);ordinary_dir(a.package/"runtime"/p);(a.public_root/"runtime"/p).mkdir()
        for rel,proof in sorted(local["files"].items()):
            p=d.safe(rel);b=d.read(a.package/"runtime"/p,proof["sha256"]);d.check(len(b)==proof["bytes"],"runtime byte mismatch")
            write_new(a.public_root/"runtime"/p,b)
        write_new(a.public_root/PUBLIC_MANIFEST,m);write_new(a.public_root/NOTICE,n)
    assert_public(a.public_root,m,n)
    print(json.dumps({"status":"verified-public-experimental-package-candidate-not-published","public_manifest_sha256":d.sha(m),"notice_sha256":d.sha(n),"source_disclosure_sha256":d.sha(a.disclosure.read_bytes())}))
if __name__=="__main__":main()
