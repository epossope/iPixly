"""Explicitly disabled real one-original child. No credentials outside local console."""
import pathlib,sys,json
sys.path.insert(0,str(pathlib.Path(__file__).resolve().parent))
from metadata_entry import bootstrap,CHILD_PHASES
from one_original import VISIBILITY_PHASES,CDN_PHASES
ONE_PHASES=CHILD_PHASES|VISIBILITY_PHASES|CDN_PHASES|frozenset(("reference","list_plan","index_request","list_request","media_request","stage","child_cleanup",
    "rank0_shape","rank0_identity","rank0_visibility","rank0_minute","rank0_name","rank0_minute_field","rank0_name_field",
    "media_prepare","media_transport","media_status","media_encoding","media_length","media_range","media_type","media_bytes","media_sha",
    "media_range_missing","media_range_syntax","media_range_start","media_range_total","media_range_end",
    "rank0_live_or_alternate","rank0_original_fields","rank0_type","rank0_size","rank0_checksum","rank0_cdn"))

# Public fixture labels only; unknown dynamic cookie names never leave memory.
COOKIE_LABELS={
    "X-APPLE-WEBAUTH-TOKEN":"web_auth","X-APPLE-WEBAUTH-HSA-LOGIN":"hsa_login",
    "X-APPLE-WEBAUTH-USER":"web_user","X-APPLE-WEBAUTH-PCS-Sharing":"pcs_sharing",
    "X-APPLE-WEBAUTH-VALIDATE":"web_validate","X-APPLE-WEBAUTH-LOGIN":"web_login",
    "aasp":"aasp","acn01":"acn01",
}
COOKIE_SCOPES={"idmsa.apple.com":"idmsa","setup.icloud.com":"setup",
    "icloud.com":"icloud_domain","apple.com":"apple_domain","www.icloud.com":"www"}
COOKIE_PATHS={"/":"root","/appleauth/auth":"auth","/setup/ws/1":"setup"}
EXPIRY_GROUPS={"session","expired","under_1d","1_to_7d","7_to_90d","over_90d"}
SESSION_KEYS=("client_id","session_token","trust_token","session_id","scnt","account_country")
MAX_COOKIE_ROWS=64
SCHEMA_FILE="session-shape.json"
SCHEMA_LIMIT=16384

def expiry_group(expires,now):
    if expires is None:return "session"
    if type(expires) not in (int,float) or not 0<=expires<=4102444800:raise ValueError("expiry unsupported")
    d=expires-now
    if d<=0:return "expired"
    if d<86400:return "under_1d"
    if d<=7*86400:return "1_to_7d"
    if d<=90*86400:return "7_to_90d"
    return "over_90d"

def validate_session_shape(obj):
    # Exact schema at child and parent. No dynamic attribute values in output.
    if type(obj) is not dict:raise ValueError("schema shape")
    if obj=={"status":"unavailable"} or obj=={"status":"not_observed"}:return obj
    if (set(obj)!={"status","known","unknown_count","session_fields_present"}
        or obj["status"]!="observed" or type(obj["known"]) is not list
        or type(obj["unknown_count"]) is not int or obj["unknown_count"]<0
        or len(obj["known"])+obj["unknown_count"]>MAX_COOKIE_ROWS
        or type(obj["session_fields_present"]) is not dict
        or set(obj["session_fields_present"])!=set(SESSION_KEYS)
        or any(type(v) is not bool for v in obj["session_fields_present"].values())):
        raise ValueError("schema shape")
    for row in obj["known"]:
        if (type(row) is not dict or set(row)!={"label","scope","path","secure","domain_specified","domain_initial_dot","path_specified","discard","expiry"}
            or any(type(row[k]) is not str for k in ("label","scope","path","expiry"))
            or row["label"] not in COOKIE_LABELS.values() or row["scope"] not in (*COOKIE_SCOPES.values(),"other")
            or row["path"] not in (*COOKIE_PATHS.values(),"other") or row["expiry"] not in EXPIRY_GROUPS
            or any(type(row[k]) is not bool for k in ("secure","domain_specified","domain_initial_dot","path_specified","discard"))):
            raise ValueError("schema row")
    return obj

def snapshot_session_shape(service,*,clock=None):
    # No cookie.value access, no serialization of cookie or session data,
    # no browser stores, no network or changes to authenticated session.
    import time
    try:
        rows=[];unknown=0;now=(clock or time.time)()
        for c in service.session.cookies:
            if len(rows)+unknown>=MAX_COOKIE_ROWS:raise ValueError("cookie limit")
            label=COOKIE_LABELS.get(c.name)
            if label is None:unknown+=1;continue
            scope=COOKIE_SCOPES.get(c.domain.lower().lstrip("."),"other")
            path=COOKIE_PATHS.get(c.path,"other")
            rows.append({"label":label,"scope":scope,"path":path,"secure":c.secure,
                "domain_specified":c.domain_specified,"domain_initial_dot":c.domain_initial_dot,
                "path_specified":c.path_specified,"discard":c.discard,"expiry":expiry_group(c.expires,now)})
        sd=service.session_data
        if type(sd) is not dict:raise ValueError("session schema")
        return validate_session_shape({"status":"observed","known":rows,"unknown_count":unknown,
            "session_fields_present":{key:key in sd for key in SESSION_KEYS}})
    except Exception:return {"status":"unavailable"}

def owner_one_original(reference,output,report,observe=None):
    from one_original import ONE_ORIGINAL_ENABLED,build_list_plan,fetch_one_record,OneShotOriginalGrant,download_exact,stage_verified_bytes
    from metadata_login_child import owner_authenticated
    from metadata_probe import primary_count_plan
    from offline_lab import Refused
    if not ONE_ORIGINAL_ENABLED:raise Refused("one-original child disabled")
    def original(service,gate,report):
        try:
            report("list_plan")
            root=service._get_webservice_url("ckdatabasews")
            dsid=service.data["dsInfo"]["dsid"]
            plan=build_list_plan(root,service.params,dsid)
            count_plan=primary_count_plan(root,service.params,authenticated_dsid=dsid)
            report("list_request")
            selected=fetch_one_record(service.session,gate,plan,reference,owner_confirmed=True,report=report,count_plan=count_plan)
            report("media_request")
            grant=OneShotOriginalGrant(selected,reference,owner_confirmed=True)
            data=download_exact(grant,report=report)
            report("stage")
            return stage_verified_bytes(output,reference,data,_parent_held=True)
        finally:
            if observe is not None:observe(snapshot_session_shape(service))
    return owner_authenticated(original,report)
def entry(argv):
    if len(argv) not in (1,2) or (len(argv)==2 and argv[1]!="--session-shape"):return 1
    observe_requested=len(argv)==2
    observed=None
    def observe(value):
        nonlocal observed
        observed=value
    output=pathlib.Path(argv[0])
    if not output.is_absolute() or output.name!="output":return 1
    phase="bootstrap"
    def report(value):
        nonlocal phase
        if value not in ONE_PHASES:raise RuntimeError("invalid phase")
        phase=value
    try:
        bootstrap()
        from one_original import ONE_ORIGINAL_ENABLED,OwnerReference,build_list_plan,fetch_one_record,OneShotOriginalGrant,download_exact,stage_verified_bytes
        from metadata_login_child import owner_authenticated
        from offline_lab import Refused
        from inert_container_child import token_is_container
        if not ONE_ORIGINAL_ENABLED or not token_is_container():raise Refused("one-original child disabled")
        report("reference")
        from reference_input import decode_reference
        ref_path=pathlib.Path(__file__).resolve().parent/"owner-reference.json"
        if ref_path.stat().st_size>1024:raise Refused("reference shape")
        reference=decode_reference(ref_path.read_bytes())
        result=owner_one_original(reference,output,report,observe if observe_requested else None)
    except BaseException:
        result={"status":"unavailable","phase":phase}
    try:
        if observe_requested:
            value=validate_session_shape(observed if observed is not None else {"status":"not_observed"})
            raw=json.dumps(value,separators=(",",":")).encode("utf8")
            if len(raw)>SCHEMA_LIMIT:raise ValueError("schema budget")
            with (output/SCHEMA_FILE).open("xb") as f:f.write(raw)
        with (output/"aggregate.json").open("x",encoding="utf8") as f:json.dump(result,f)
    except BaseException:return 1
    return 0 if result.get("status")=="ok" else 1
if __name__=="__main__":raise SystemExit(entry(sys.argv[1:]))
