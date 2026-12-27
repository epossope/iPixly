"""First metadata-only probe draft, deliberately cannot authorize real login.
No device/archive/membership claims. Native parent gate and owner consent pending.
"""
from dataclasses import dataclass,field
import hashlib,json,re
from urllib.parse import urlsplit,urlencode
from offline_lab import Refused
from prepared_gate import PreparedGate,MetadataGrant

LIVE_METADATA_ENABLED=False
MAX_COUNT=1_000_000
COLLECTION="CPLAssetByAssetDateWithoutHiddenOrDeleted"
ZONE={"zoneName":"PrimarySync"}

@dataclass(frozen=True)
class CountPlan:
    host: str=field(repr=False)
    index_url: str=field(repr=False)
    index_body: str=field(repr=False)
    count_url: str=field(repr=False)
    count_body: str=field(repr=False)

    def grants(self):
        return tuple(MetadataGrant(u,hashlib.sha256(b.encode("utf8")).hexdigest())
            for u,b in ((self.index_url,self.index_body),(self.count_url,self.count_body)))

def primary_count_plan(service_root,params,*,authenticated_dsid=None):
    """Authenticated service_root must come from Apple ckdatabasews response,
    not a user URL. Only exact ordinary .com primary private library.
    No guessed moved zone, Shared library or mutation."""
    if not isinstance(service_root,str) or len(service_root)>256 or not service_root.isascii():
        raise Refused("unsupported photo service")
    p=urlsplit(service_root)
    if (p.scheme!="https" or p.username or p.password or p.fragment or p.query or
        p.port not in (None,443) or p.path not in ("","/") or
        not re.fullmatch(r"(?:p[0-9]{1,4}-)?ckdatabasews\.icloud\.com",p.hostname or "")):
        raise Refused("unsupported photo service")
    # Actual pinned authenticate() inserts dsInfo.dsid into params. Permit only
    # that exact authenticated numeric account identifier, never arbitrary URL
    # query extensions or caller-selected account. Normalize only int/string.
    def dsid_text(value):
        if type(value) is int and 0<value<10**32: value=str(value)
        if type(value) is not str or not re.fullmatch(r"[0-9]{1,32}",value):
            raise Refused("invalid authenticated account scope")
        return value
    params=dict(params)
    if "dsid" in params:
        if dsid_text(params["dsid"])!=dsid_text(authenticated_dsid):
            raise Refused("authenticated account scope mismatch")
        params["dsid"]=dsid_text(authenticated_dsid)
    elif authenticated_dsid is not None:
        raise Refused("authenticated account parameter missing")
    # Known fields created by actual PyiCloudService + PhotosService only.
    if set(params)-{"clientBuildNumber","clientMasteringNumber","clientId","dsid"}:
        raise Refused("unexpected photo service scope")
    if not all(isinstance(v,str) and 1<=len(v)<=128 for v in params.values()):
        raise Refused("invalid photo service parameters")
    q=urlencode({**params,"remapEnums":True,"getCurrentSyncToken":True})
    endpoint=f"https://{p.hostname}/database/1/com.apple.photos.cloud/production/private"
    # Same narrow read-only source query shapes as upstream PhotoLibrary indexing
    # and PhotoAlbum._count_query_gen, but no repeat if indexing isn't finished.
    index_body=json.dumps({"query":{"recordType":"CheckIndexingState"},"zoneID":ZONE})
    count_body=json.dumps({"batch":[{"resultsLimit":1,"query":{"filterBy":{
        "fieldName":"indexCountID","fieldValue":{"type":"STRING_LIST","value":[COLLECTION]},
        "comparator":"IN"},"recordType":"HyperionIndexCountLookup"},"zoneWide":True,"zoneID":ZONE}]})
    return CountPlan(p.hostname,endpoint+"/records/query?"+q,index_body,
                     endpoint+"/internal/records/query/batch?"+q,count_body)

def fetch_count(session,gate,plan):
    gate.metadata_only(plan.grants(),trusted_host=plan.host)
    state=session.post(plan.index_url,data=plan.index_body,headers={"Content-type":"text/plain"}).json()
    try:
        if state["records"][0]["fields"]["state"]["value"]!="FINISHED":
            raise Refused("library not confirmed indexed")
        result=session.post(plan.count_url,data=plan.count_body,headers={"Content-type":"text/plain"}).json()
        count=result["batch"][0]["records"][0]["fields"]["itemCount"]["value"]
    except (KeyError,IndexError,TypeError):
        raise Refused("unexpected metadata response") from None
    if type(count) is not int or not 0<=count<=MAX_COUNT:
        raise Refused("invalid source count")
    return count

def run_real():
    # No code may invoke authentication from this lab until independent owner
    # acceptance of full isolated import and policy. Explicit in-source switch,
    # not environment variable or command-line bypass.
    if not LIVE_METADATA_ENABLED:
        raise Refused("metadata-only account trial not approved for activation")
    raise Refused("native owner launcher not integrated")
