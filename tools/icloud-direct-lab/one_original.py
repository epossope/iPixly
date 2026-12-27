"""Disabled isolated one-original protocol proof. No account launcher."""
from dataclasses import dataclass,field
from pathlib import Path
from urllib.parse import urlsplit,unquote_to_bytes
import base64,hashlib,json,os,re,stat,time,threading
from offline_lab import Refused
from prepared_gate import MetadataGrant
from metadata_probe import primary_count_plan,MAX_COUNT

ONE_ORIGINAL_ENABLED=False
MAX_BYTES=16*1024*1024
MAX_CHUNK=64*1024
MAX_SECONDS=60
# Apple enterprise network documentation 101555: *.icloud-content.com:443.
# Only one label, and only authenticated original-resource B/D paths;
# no general-purpose network permission or arbitrary URL input.
CDN_HOST_LABEL=re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.icloud-content\.com")
CDN_PHASES=frozenset("rank0_cdn_"+x for x in ("scheme","host","path","template","query","container","zone","prepared_target","headers"))
CDN_MAX_URL=8192
CDN_MAX_QUERY_FIELDS=64
CDN_REDIRECT_KEYS=frozenset(("url","uri","redirect","redirecturl","redirect_uri","redirect_url","return","returnurl","return_url","next","target","callback","host","scheme","protocol","method","path","location"))
VISIBLE_LIST="CPLAssetAndMasterByAssetDateWithoutHiddenOrDeleted"
KEYS=("recordName","recordType","masterRef","isHidden","isDeleted","isExpunged",
      "assetDate","filenameEnc","itemType","resOriginalRes","resOriginalFileType",
      "resOriginalAltRes","resOriginalVidComplRes")
STILL={"public.jpeg":("image/jpeg",), "public.heic":("image/heic","image/heif"),
       "public.heif":("image/heif","image/heic"),"public.png":("image/png",)}

@dataclass(frozen=True)
class OwnerReference:
    filename:str=field(repr=False)
    size:int
    sha256:str=field(repr=False)
    capture_utc_minute_ms:int=field(repr=False)
    def validate(self):
        if not isinstance(self.filename,str) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,120}\.(?:jpe?g|heic|heif|png)",self.filename,re.I):
            raise Refused("owner original filename unsupported")
        if ".." in self.filename or type(self.size) is not int or not 0<self.size<=MAX_BYTES:
            raise Refused("owner original size unsupported")
        if type(self.sha256) is not str or not re.fullmatch(r"[0-9a-f]{64}",self.sha256):
            raise Refused("owner original hash invalid")
        if (type(self.capture_utc_minute_ms) is not int or self.capture_utc_minute_ms % 60000 != 0 or
            not 946684800000 <= self.capture_utc_minute_ms <= 4102444800000-60000):
            raise Refused("owner capture time invalid")

def val(fields,key):
    if type(fields) is not dict or type(fields.get(key)) is not dict or "value" not in fields[key]:
        raise Refused("required source field missing")
    return fields[key]["value"]

VISIBILITY_FLAGS=("isHidden","isDeleted","isExpunged")
VISIBILITY_PHASES=frozenset("rank0_"+side+"_"+key+"_"+state
    for side in ("asset","master") for key in VISIBILITY_FLAGS
    for state in ("absent","true","invalid"))

def false_flag(fields,key,*,side,optional,report):
    # Missing deletion flags only in the proven one-file visible index;
    # positive/invalid flags are never accepted.
    prefix="rank0_"+side+"_"+key+"_"
    if key not in fields:
        if optional:return
        report(prefix+"absent");raise Refused("source visibility field absent")
    entry=fields[key]
    if type(entry) is not dict or "value" not in entry or ("type" in entry and entry["type"] not in ("INT64","BOOLEAN")):
        report(prefix+"invalid");raise Refused("source visibility field invalid")
    v=entry["value"]
    if type(v) not in (bool,int):
        report(prefix+"invalid");raise Refused("source visibility field invalid")
    if v!=0:
        report(prefix+("true" if v==1 else "invalid"));raise Refused("source visibility not confirmed")


def opaque(value):
    if type(value) is not str or not 1<=len(value)<=512 or any(ord(c)<32 or ord(c)==127 for c in value):
        raise Refused("source identity invalid")
    return value

@dataclass(frozen=True)
class ListPlan:
    host:str=field(repr=False)
    url:str=field(repr=False)
    index_body:str=field(repr=False)
    list_body:str=field(repr=False)
    def grants(self):
        return tuple(MetadataGrant(self.url,hashlib.sha256(b.encode("utf8")).hexdigest())
            for b in (self.index_body,self.list_body))

def rank0_body():
    return json.dumps({"query":{"filterBy":[
        {"fieldName":"startRank","fieldValue":{"type":"INT64","value":0},"comparator":"EQUALS"},
        {"fieldName":"direction","fieldValue":{"type":"STRING","value":"ASCENDING"},"comparator":"EQUALS"}],
        "recordType":VISIBLE_LIST},"resultsLimit":2,"desiredKeys":list(KEYS),
        "zoneID":{"zoneName":"PrimarySync"}})
def build_list_plan(service_root,params,authenticated_dsid):
    p=primary_count_plan(service_root,params,authenticated_dsid=authenticated_dsid)
    return ListPlan(p.host,p.index_url,p.index_body,rank0_body())

def fetch_one_record(session,gate,plan,reference,*,owner_confirmed=False,report=lambda _:None,count_plan=None):
    if not ONE_ORIGINAL_ENABLED or owner_confirmed is not True:
        raise Refused("single original trial disabled")
    reference.validate()
    if type(plan) is not ListPlan or plan.list_body!=rank0_body():
        raise Refused("rank0 visible scope mismatch")
    report("index_request")
    grants=plan.grants()
    if count_plan is not None:
        if (count_plan.host,count_plan.index_url,count_plan.index_body)!=(plan.host,plan.url,plan.index_body):
            raise Refused("count scope mismatch")
        grants=(*grants,count_plan.grants()[1])
    gate.metadata_only(grants,trusted_host=plan.host)
    state=session.post(plan.url,data=plan.index_body,headers={"Content-type":"text/plain"}).json()
    try:
        if state["records"][0]["fields"]["state"]["value"]!="FINISHED":
            raise Refused("library not confirmed indexed")
    except (KeyError,IndexError,TypeError):raise Refused("index unavailable") from None
    if count_plan is not None:
        report("count_request")
        count_result=session.post(count_plan.count_url,data=count_plan.count_body,headers={"Content-type":"text/plain"}).json()
        try:count=count_result["batch"][0]["records"][0]["fields"]["itemCount"]["value"]
        except (KeyError,IndexError,TypeError):raise Refused("count shape") from None
        if type(count) is not int or not 0<count<=MAX_COUNT:raise Refused("count scope")
    report("list_request")
    result=session.post(plan.url,data=plan.list_body,headers={"Content-type":"text/plain"}).json()
    return select_original(result,reference,report=report,_visible_rank0=count_plan is not None)

def filename(fields):
    entry=fields.get("filenameEnc")
    if type(entry) is not dict:raise Refused("source filename missing")
    raw=entry.get("value");kind=entry.get("type")
    if type(raw) is not str or len(raw)>512:raise Refused("source filename invalid")
    if kind=="STRING":return raw
    if kind=="ENCRYPTED_BYTES":
        try:return base64.b64decode(raw,validate=True).decode("utf8")
        except (ValueError,UnicodeError):raise Refused("source filename invalid") from None
    raise Refused("source filename unsupported")

def percent_bytes(value):
    if re.search(r"%(?![0-9A-Fa-f]{2})",value):raise Refused("invalid percent encoding")
    return unquote_to_bytes(value)

def exact_cdn(url,*,report=lambda _:None):
    # Capability URL only from the authenticated original record selected by
    # exact owner metadata. No substitution, redirect, alternate host, or URL
    # constructed from user input. Preserve the opaque signed URL as supplied.
    report("rank0_cdn_scheme")
    if (type(url) is not str or not 1<=len(url)<=CDN_MAX_URL or not url.isascii()
        or not url.startswith("https://") or any(ord(c)<33 or ord(c)==127 for c in url)
        or "\\" in url or "#" in url):
        raise Refused("resource scheme or syntax refused")
    report("rank0_cdn_host")
    try:
        p=urlsplit(url)
        host=p.hostname
        if (p.scheme!="https" or host is None or CDN_HOST_LABEL.fullmatch(host) is None
            or p.netloc.lower() not in (host,host+":443") or p.username is not None or p.password is not None
            or p.port not in (None,443) or p.fragment):
            raise Refused("resource host refused")
    except ValueError:raise Refused("resource host syntax refused") from None
    report("rank0_cdn_path")
    parts=p.path.split("/")
    if not 3<=len(parts)<=10 or parts[0]!="" or parts[1] not in ("B","D") or any(not x or len(x)>2048 for x in parts[2:]):
        raise Refused("resource path refused")
    for i,part in enumerate(parts[2:],2):
        raw=percent_bytes(part)
        if raw==b"$"+b"{f}":
            report("rank0_cdn_template")
            if i!=len(parts)-1 or i==2:raise Refused("resource template refused")
            continue
        if any(x in raw for x in (b"{",b"}",b"$")):
            report("rank0_cdn_template");raise Refused("unknown resource template")
        report("rank0_cdn_path")
        if raw in (b".",b"..") or not re.fullmatch(rb"[A-Za-z0-9._~+=-]+",raw):
            raise Refused("resource opaque path refused")
    # The D capability was publicly observed with opaque path; B historical
    # signed query uses ckc/ckz. The authenticated original response binds
    # this URL even where the opaque capability does not expose these keys.
    report("rank0_cdn_query")
    if "?" in url and not p.query:raise Refused("empty resource query")
    seen=set();q={}
    if p.query:
        fields=p.query.split("&")
        if len(fields)>CDN_MAX_QUERY_FIELDS:raise Refused("resource query budget")
        for field in fields:
            name,sep,value=field.partition("=");lower=name.lower()
            if (not sep or not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}",name) or lower in seen
                or lower in CDN_REDIRECT_KEYS or len(value)>4096 or (lower in ("ckc","ckz") and name!=lower)):
                raise Refused("resource query field refused")
            seen.add(lower);raw=percent_bytes(value)
            # Signed opaque data may include base64 + / =. Do not permit
            # controls, separators after decoding, second encoding, or URI injection.
            if (any(c<33 or c>126 for c in raw) or any(x in raw for x in (b"\\",b"&",b";",b"%",b"#",b"?",b":"))):
                raise Refused("resource query value refused")
            q[name]=raw
    report("rank0_cdn_container")
    if "ckc" in q and q["ckc"]!=b"com.apple.photos.cloud":
        raise Refused("resource container refused")
    report("rank0_cdn_zone")
    if "ckz" in q and q["ckz"]!=b"PrimarySync":
        raise Refused("resource zone refused")
    return url

def same_prepared_target(original,prepared):
    a,b=urlsplit(original),urlsplit(prepared)
    return (a.scheme==b.scheme=="https" and a.hostname==b.hostname
        and (a.port or 443)==(b.port or 443)
        and percent_bytes(a.path)==percent_bytes(b.path)
        and percent_bytes(a.query)==percent_bytes(b.query))

@dataclass(frozen=True)
class Original:
    asset_id:str=field(repr=False)
    master_id:str=field(repr=False)
    resource_url:str=field(repr=False)
    media_type:str
    size:int
    opaque_checksum:str=field(repr=False)

def select_original(result,reference,*,report=lambda _:None,_visible_rank0=False,_automatic_rank0=False):
    if _automatic_rank0:
        if reference is not None or _visible_rank0 is not True:raise Refused("automatic rank scope")
    else:reference.validate()
    report("rank0_shape")
    if type(result) is not dict or type(result.get("records")) is not list or len(result["records"])!=2:
        raise Refused("one exact asset/master not returned")
    report("rank0_identity")
    pair={}
    for r in result["records"]:
        if type(r) is not dict or r.get("recordType") not in ("CPLAsset","CPLMaster") or r["recordType"] in pair:
            raise Refused("ambiguous source record")
        pair[r["recordType"]]=r
    a,m=pair["CPLAsset"],pair["CPLMaster"]
    aid,mid=opaque(a.get("recordName")),opaque(m.get("recordName"))
    af,mf=a.get("fields"),m.get("fields")
    if type(af) is not dict or type(mf) is not dict:raise Refused("source fields missing")
    ref=val(af,"masterRef")
    if type(ref) is not dict or ref.get("recordName")!=mid or aid==mid:
        raise Refused("source master mismatch")
    report("rank0_visibility")
    for flag in VISIBILITY_FLAGS:
        false_flag(af,flag,side="asset",optional=_visible_rank0 is True and flag!="isHidden",report=report)
        false_flag(mf,flag,side="master",optional=True,report=report)
    report("rank0_minute_field")
    capture=val(af,"assetDate")
    report("rank0_minute")
    if type(capture) is not int or not (946684800000<=capture<4102444800000 if _automatic_rank0 else reference.capture_utc_minute_ms <= capture < reference.capture_utc_minute_ms + 60000):
        raise Refused("owner capture mismatch")
    report("rank0_name_field")
    raw_name=filename(mf)
    report("rank0_name")
    if _automatic_rank0:
        if not re.fullmatch(r"[A-Za-z0-9_.-]{1,120}\.(?:jpe?g|heic|heif|png)",raw_name,re.I) or ".." in raw_name:raise Refused("automatic name unsupported")
    elif raw_name!=reference.filename:raise Refused("owner original name mismatch")
    # No alternate/RAW or motion resource. Reject even ambiguous resource fields.
    report("rank0_live_or_alternate")
    if any(key in af or key in mf for key in ("resOriginalAltRes","resOriginalVidComplRes")):
        raise Refused("not a single ordinary still")
    report("rank0_original_fields")
    source=[]
    for fields in (af,mf):
        if "resOriginalRes" in fields or "resOriginalFileType" in fields:
            resource=val(fields,"resOriginalRes");uti=val(fields,"resOriginalFileType")
            if type(resource) is not dict:raise Refused("original resource unavailable")
            source.append((resource,uti))
    if not source or any(s!=source[0] for s in source[1:]):raise Refused("original resource ambiguous")
    resource,uti=source[0]
    report("rank0_type")
    if type(uti) is not str or uti not in STILL or val(mf,"itemType")!=uti:
        raise Refused("not ordinary original still")
    report("rank0_size")
    size=resource.get("size")
    if type(size) is not int or not (0<size<=MAX_BYTES if _automatic_rank0 else size==reference.size):raise Refused("owner original size mismatch")
    report("rank0_checksum")
    checksum=resource.get("fileChecksum")
    if type(checksum) is not str or not 1<=len(checksum)<=256 or any(ord(c)<33 or ord(c)>126 for c in checksum):
        raise Refused("opaque source checksum missing")
    report("rank0_cdn")
    return Original(aid,mid,exact_cdn(resource.get("downloadURL"),report=report),uti,size,checksum)

def verified_bytes(response,original,reference,*,clock=time.monotonic,start=None,report=lambda _:None,_automatic=False):
    if _automatic:
        if reference is not None or type(original) is not Original or not 0<original.size<=MAX_BYTES:raise Refused("automatic resource proof")
    else:reference.validate()
    size=original.size
    if (not _automatic and size!=reference.size) or original.media_type not in STILL:
        raise Refused("wrong resource proof")
    start=clock() if start is None else start
    try:
        report("media_status")
        if response.status_code not in (200,206) or response.is_redirect:
            raise Refused("resource status refused")
        report("media_encoding")
        if response.headers.get("Content-Encoding","identity").lower()!="identity":
            raise Refused("resource coding refused")
        report("media_length")
        length=response.headers.get("Content-Length")
        if type(length) is not str or not length.isascii() or not length.isdecimal() or len(length)>9 or int(length)!=size:
            raise Refused("resource length mismatch")
        report("media_range")
        content_range=response.headers.get("Content-Range")
        # Pinned upstream v1.36.2 test_partial_download.py: Apple sends
        # Content-Range even for HTTP 200. Treat 200 with exact full range
        # like a whole object, never accept a partial/unknown representation.
        if content_range is None:
            if response.status_code==206:
                report("media_range_missing");raise Refused("partial response range missing")
        else:
            report("media_range_syntax")
            if type(content_range) is not str or len(content_range)>64 or not content_range.isascii():
                raise Refused("resource range syntax")
            m=re.fullmatch(r"(?i:bytes)[ \t]+([0-9]{1,9})-([0-9]{1,9})/([0-9]{1,9})",content_range.strip(" \t"))
            if not m:raise Refused("resource range syntax")
            first,last,total=map(int,m.groups())
            report("media_range_start")
            if first!=0:raise Refused("resource range starts after zero")
            report("media_range_total")
            if total!=size:raise Refused("resource range total mismatch")
            report("media_range_end")
            if last!=total-1:raise Refused("resource range not complete")
        report("media_type")
        mime=response.headers.get("Content-Type","").split(";")[0].lower()
        if mime not in ("application/octet-stream",*STILL[original.media_type]):
            raise Refused("resource MIME mismatch")
        report("media_bytes")
        buf=bytearray();h=hashlib.sha256()
        for chunk in response.iter_content(chunk_size=MAX_CHUNK):
            if clock()-start>=MAX_SECONDS or type(chunk) is not bytes or not chunk or len(chunk)>MAX_CHUNK or len(chunk)>size-len(buf):
                raise Refused("resource byte/time budget")
            buf.extend(chunk);h.update(chunk)
        report("media_sha")
        if clock()-start>=MAX_SECONDS or len(buf)!=size or (not _automatic and h.hexdigest()!=reference.sha256):
            raise Refused("owner original hash/length mismatch")
        if _automatic and not media_signature(buf,original.media_type):raise Refused("automatic media signature")
        return bytes(buf)
    finally:response.close()

def media_signature(data,uti):
    if uti=="public.jpeg":return len(data)>=4 and data[:3]==b"\xff\xd8\xff" and data[-2:]==b"\xff\xd9"
    if uti=="public.png":return len(data)>=20 and data[:8]==b"\x89PNG\r\n\x1a\n" and data[12:16]==b"IHDR"
    if uti in ("public.heic","public.heif"):
        if len(data)<16 or data[4:8]!=b"ftyp":return False
        n=int.from_bytes(data[:4],"big")
        if not 16<=n<=min(len(data),4096) or n%4:return False
        brands={bytes(data[8:12]),*(bytes(data[i:i+4]) for i in range(16,n,4))}
        return bool(brands&{b"heic",b"heix",b"hevc",b"hevx",b"heim",b"heis",b"hevm",b"hevs",b"mif1",b"msf1"})
    return False


class OneShotOriginalGrant:
    """Bounded in-memory authorization. Never serializable or reusable."""
    __slots__=("_original","_reference","_used","_lock")
    def __init__(self,original,reference,*,owner_confirmed=False):
        if owner_confirmed is not True or type(original) is not Original or type(reference) is not OwnerReference:
            raise Refused("one original consent required")
        reference.validate();exact_cdn(original.resource_url)
        if original.size!=reference.size or original.media_type not in STILL:
            raise Refused("wrong resource proof")
        self._original=original;self._reference=reference;self._used=False;self._lock=threading.Lock()
    def consume(self):
        with self._lock:
            if self._used:raise Refused("original grant already consumed")
            self._used=True
            return self._original,self._reference

def download_exact(grant,*,clock=time.monotonic,report=lambda _:None):
    # This separate source flag is OFF. No live entry can call the signed URL.
    if not ONE_ORIGINAL_ENABLED or type(grant) is not OneShotOriginalGrant:
        raise Refused("single original trial disabled")
    report("media_prepare")
    original,reference=grant.consume()
    reference.validate()
    if original.size!=reference.size:raise Refused("wrong resource proof")
    return _download_resource(original,reference,clock=clock,report=report)


def download_automatic(original,*,clock=time.monotonic,report=lambda _:None):
    # Only called by V3 fixed one-shot worker after exact authenticated rank0.
    # Opaque provider signature is not an independently verified byte digest.
    if not ONE_ORIGINAL_ENABLED or type(original) is not Original:raise Refused("automatic stage disabled")
    return _download_resource(original,None,clock=clock,report=report,_automatic=True)


def _download_resource(original,reference,*,clock,report,_automatic=False):
    url=exact_cdn(original.resource_url)
    from requests import Session,Request
    # Sterile session: do not forward authentication cookie/header/proxy state.
    start=clock()
    with Session() as session:
        session.trust_env=False
        session.headers.clear()
        session.cookies.clear()
        request=Request("GET",url,headers={"Range":"bytes=0-","Accept-Encoding":"identity"}).prepare()
        exact_cdn(request.url,report=report)
        report("rank0_cdn_prepared_target")
        if not same_prepared_target(url,request.url):raise Refused("resource prepared target changed")
        report("rank0_cdn_headers")
        if (request.method!="GET" or request.body is not None or set(k.lower() for k in request.headers)!={"range","accept-encoding"}
            or request.headers.get("Range")!="bytes=0-" or request.headers.get("Accept-Encoding")!="identity"):
            raise Refused("unexpected prepared resource request")
        report("media_transport")
        response=session.send(request,verify=True,proxies={},cert=None,allow_redirects=False,stream=True,timeout=10)
        return verified_bytes(response,original,reference,clock=clock,start=start,report=report,_automatic=_automatic)

def stage_verified_bytes(stage,reference,data,*,_parent_held=False):
    # Only already hash-proven owner bytes reach disk. Native parent must create
    # a fresh ACL-scoped directory and verify it again after child exit.
    reference.validate()
    return _stage_exact(stage,reference.size,reference.sha256,data,_parent_held=_parent_held)


def stage_automatic(stage,original,data,*,_parent_held=False):
    if not ONE_ORIGINAL_ENABLED or type(original) is not Original or not media_signature(data,original.media_type):
        raise Refused("automatic staging proof")
    digest=hashlib.sha256(data).hexdigest()
    proof=_stage_exact(stage,original.size,digest,data,_parent_held=_parent_held)
    return proof,bytes.fromhex(digest)


def _stage_exact(stage,size,expected_digest,data,*,_parent_held=False):
    if type(data) is not bytes or len(data)!=size or hashlib.sha256(data).hexdigest()!=expected_digest:
        raise Refused("unverified staging bytes")
    stage=Path(stage)
    if not stage.is_absolute() or not stage.is_dir() or stage.is_symlink() or any(stage.iterdir()):
        raise Refused("private stage not empty")
    for p in ((stage,) if _parent_held is True else (stage,*stage.parents)):
        st=p.lstat()
        if stat.S_ISLNK(st.st_mode) or getattr(st,"st_file_attributes",0)&0x400:
            raise Refused("linked stage refused")
    target=stage/"one-original.stage"
    # No user-provided name, no overwrite, no other bytes.
    before=stage.lstat();created=None
    try:
        with target.open("x+b") as f:
            created=os.fstat(f.fileno())
            if not stat.S_ISREG(created.st_mode) or created.st_nlink!=1:
                raise Refused("stage file identity refused")
            if f.write(data)!=size:raise Refused("stage short write")
            f.flush();os.fsync(f.fileno());after=os.fstat(f.fileno())
            if (not os.path.samestat(created,after) or after.st_nlink!=1 or
                after.st_size!=size or not os.path.samestat(before,stage.lstat())):
                raise Refused("stage identity changed")
            f.seek(0);digest=hashlib.sha256();count=0
            while chunk:=f.read(MAX_CHUNK):
                count+=len(chunk)
                if count>size:raise Refused("stage length changed")
                digest.update(chunk)
            if count!=size or digest.hexdigest()!=expected_digest:
                raise Refused("staged proof changed")
        final=target.lstat()
        if not os.path.samestat(created,final) or final.st_nlink!=1:
            raise Refused("stage name changed")
    except BaseException:
        # Do not remove a replaced or linked path. Native parent must handle
        # cleanup of its own held stage in the eventual integrated runner.
        if created is not None:
            try:
                current=target.lstat()
                if (os.path.samestat(created,current) and current.st_nlink==1 and
                    os.path.samestat(before,stage.lstat()) and not stat.S_ISLNK(current.st_mode)):
                    target.unlink()
            except OSError:pass
        raise
    return {"status":"ok","verified_original_bytes":size,"sha256_match":True}
