"""Offline-only rendition metadata proof. No native tickets, grants or writes."""
from copy import copy
from dataclasses import dataclass,field
from enum import Enum
from multi_original_iteration import Iteration,PageRequest,Scope,_mac,_id,capture_utc_ms,STAGING_LIMIT
from one_original import STILL,val,exact_cdn
from offline_lab import Refused

LIVE_RENDITION=False
class Tier(Enum):
    MEDIUM="medium"
    THUMB="thumb"

# Exact pinned icloudpd 1.36.2 PhotoAsset.PHOTO_VERSION_LOOKUP.
FIXTURE_KEYS=tuple(p+s for p in ("resJPEGMed","resJPEGThumb") for s in ("Res","FileType"))

@dataclass(frozen=True)
class Candidate:
    scope:Scope=field(repr=False)
    asset:str=field(repr=False)
    master:str=field(repr=False)
    generation:str=field(repr=False)
    tier:Tier
    size:int
    uti:str
    capture_utc_ms:int|None=field(repr=False)

    @property
    def original_pending(self):return True
    @property
    def logical_key(self):return self.scope,self.asset
    @property
    def rendition_key(self):return self.scope,self.asset,self.master,self.generation,self.tier,self.size,self.uti

def fixture_candidates(it,req,response):
    """Only synthetic pending pages. Original absent, never malformed/refused."""
    if LIVE_RENDITION or type(it) is not Iteration or type(req) is not PageRequest or it._pending is not req or it._failed or req.refresh or req.resume:
        raise Refused("fixture rendition context")
    review=copy(it);assets,_=review._parse(req,response)
    if not assets or req.rank+len(assets)>it._count or set(assets)&it._seen:
        raise Refused("fixture rendition page scope")
    gaps={g.asset:g for g in review.gaps if g.reason==4}
    masters={r["recordName"]:r for r in response["records"] if r["recordType"]=="CPLMaster"}
    out=[]
    for a in (r for r in response["records"] if r["recordType"]=="CPLAsset"):
        aid=_mac(it._key,"asset-v1",it.scope.account,it.scope.zone,a["recordName"])
        if aid not in gaps:continue
        af=a["fields"];m=masters.get(val(af,"masterRef")["recordName"])
        if m is None:continue
        mf=m["fields"]
        if val(mf,"itemType") not in STILL:continue
        if any(k in f for f in (af,mf) for k in ("resOriginalRes","resOriginalFileType","resOriginalAltRes","resOriginalAltFileType","resOriginalVidComplRes","resOriginalVidComplFileType","resVidMedRes","resVidSmallRes")):continue
        mid=_mac(it._key,"master-v1",it.scope.account,it.scope.zone,m["recordName"])
        for tier,prefix in ((Tier.MEDIUM,"resJPEGMed"),(Tier.THUMB,"resJPEGThumb")):
            fields=[f for f in (af,mf) if prefix+"Res" in f or prefix+"FileType" in f]
            if not fields:continue
            try:
                vals=[(val(f,prefix+"Res"),val(f,prefix+"FileType")) for f in fields]
                r,uti=vals[0]
                if any(v!=vals[0] for v in vals[1:]) or type(r) is not dict or uti not in STILL:raise Refused("rendition ambiguity")
                size=r.get("size");sig=r.get("fileChecksum")
                if type(size) is not int or not 0<size<=STAGING_LIMIT or type(sig) is not str or not 1<=len(sig)<=256 or not sig.isascii() or any(not 33<=ord(c)<=126 for c in sig):raise Refused("rendition version")
                exact_cdn(r.get("downloadURL"))
                generation=_mac(it._key,"rendition-generation-v1",aid,mid,_id(a.get("recordChangeTag")),_id(m.get("recordChangeTag")),tier.value,uti,size,sig)
                out.append(Candidate(it.scope,aid,mid,generation,tier,size,uti,capture_utc_ms(af)))
            except (Refused,TypeError):pass
            break
    return tuple(out)
