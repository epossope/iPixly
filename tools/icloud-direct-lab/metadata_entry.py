"""Count-only child entry: no account/log transcript or alternate runtime."""
import pathlib,sys,json

CHILD_PHASES=frozenset((
    "bootstrap","disabled","child_token","dependency_import","account_input",
    "authentication","password_input","verification","code_input",
    "count_plan","count_request","child_cleanup","account_shape",
)) | frozenset(prefix+"_console_"+step for prefix in ("account","password","code")
                for step in ("handles","visibility","echo","prompt","read","line","restore"))

def bootstrap():
    # Embedded CPython with -I uses its pinned _pth; unlike the inert test
    # launcher the real entry must add the exact verified child packages itself.
    # No environment/user site/working-directory search or fallback.
    runtime=pathlib.Path(__file__).resolve().parent
    packages=runtime/"packages"
    if not packages.is_dir():
        raise RuntimeError("verified packages missing")
    sys.path.insert(0,str(packages))
    sys.path.insert(0,str(runtime))

def entry(argv):
    # Only fixed result pathname from private native parent; no credentials.
    if len(argv)!=1:raise ValueError("unexpected child args")
    output=pathlib.Path(argv[0])
    if not output.is_absolute() or output.name!="aggregate.json":
        raise ValueError("unexpected result destination")
    phase="bootstrap"
    def report(value):
        nonlocal phase
        if value not in CHILD_PHASES:raise RuntimeError("invalid phase")
        phase=value
    try:
        bootstrap()
        from metadata_login_child import owner_count_only
        count=owner_count_only(report)
        result={"status":"ok","visible_cloud_count":count}
    except BaseException:
        # Fixed enum only. Never expose exception text/type, URL or identifiers.
        result={"status":"unavailable","phase":phase}
    with output.open("x",encoding="utf8") as f:json.dump(result,f)
    return 0 if result["status"]=="ok" else 1

if __name__=="__main__":
    raise SystemExit(entry(sys.argv[1:]))
