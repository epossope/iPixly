"""Unpack exact audited wheels into a disposable import tree. No install hooks."""
import json, pathlib, zipfile, hashlib, stat, re, sys
from memory_patch import patched_sources

def prepare(root, *, prepared=False, output=None):
    p = root / "target" / "wheel-audit"
    out = p / ("prepared-test-import" if prepared else "patched-test-import") if output is None else output
    if not out.resolve().is_relative_to(p.resolve()): raise ValueError("import tree outside lab")
    out.mkdir(exist_ok=False)
    inventory=json.loads((root/"tools/icloud-direct-lab/audit/wheel-inventory-win314.json").read_text(encoding="utf8"))
    source=p/"icloudpd-1.36.2-py3-none-any.whl"
    if prepared:
        from prepared_patch import prepared_sources
        _,patched=prepared_sources(source)
    else:
        _,patched=patched_sources(source)
    seen=set()
    for item in inventory:
        name=item["file"]
        assert re.fullmatch(r"[A-Za-z0-9_.+-]+\.whl",name)
        path=p/"wheelhouse-win314"/name
        data=path.read_bytes()
        assert len(data)==item["bytes"] and hashlib.sha256(data).hexdigest()==item["sha256"]
        with zipfile.ZipFile(path) as z:
            for i in z.infolist():
                if i.is_dir(): continue
                rel=pathlib.PurePosixPath(i.filename)
                assert not rel.is_absolute() and not any(
                    part in {".",".."} or not part or part.endswith((" ",".")) or ":" in part or "\\" in part
                    or part.split(".")[0].upper() in {"CON","PRN","AUX","NUL",*(f"COM{n}" for n in range(1,10)),*(f"LPT{n}" for n in range(1,10))}
                    for part in rel.parts)
                assert not stat.S_ISLNK(i.external_attr>>16) and not i.filename.endswith(".pth")
                key=i.filename.casefold()
                assert key not in seen, "wheel path collision"
                seen.add(key)
                dst=out.joinpath(*rel.parts)
                dst.parent.mkdir(parents=True,exist_ok=True)
                payload=z.read(i)
                if name=="icloudpd-1.36.2-py3-none-any.whl" and i.filename in patched:
                    payload=patched[i.filename].encode("utf8")
                with dst.open("xb") as f:f.write(payload)
    print("isolated files",len(seen))
    return out

if __name__=="__main__":
    prepare(pathlib.Path(__file__).resolve().parents[2])
