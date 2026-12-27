"""Feature-off bounded streaming proof for one exact planner resource.

Only synthetic response fixtures may call stage_fixture. No CDN request or
native launch. Designed for the existing held parent directory/file protocol.
"""
from pathlib import Path
import hashlib,os,re,stat,time
from multi_original_iteration import Resource,Role,MAX_SIZE,LIVE_MULTI_ORIGINAL
from one_original import STILL,media_signature
from offline_lab import Refused

MAX_CHUNK=64*1024
MAX_SECONDS=3600
LIVE_MULTI_STREAM=False

MP4_BRANDS={b"isom",b"iso2",b"iso3",b"iso4",b"iso5",b"iso6",b"iso7",b"iso8",b"mp41",b"mp42",b"avc1",b"hev1",b"hvc1"}
def _mp4_ftyp(prefix):
    if len(prefix)<16 or prefix[4:8]!=b"ftyp":return False
    n=int.from_bytes(prefix[:4],"big")
    if not 16<=n<=min(len(prefix),4096) or n%4:return False
    # Do not reinterpret a QuickTime-only or HEIF object as MP4.
    return prefix[8:12] in MP4_BRANDS and any(prefix[i:i+4] in MP4_BRANDS for i in [8,*range(16,n,4)])

def _mp4_structure(f,size,cancelled):
    # Bounded top-level BMFF walk, no media decode, no payload allocation.
    at=0;count=0;moov=False;mdat=False
    while at<size:
        count+=1
        if count>4096 or cancelled() or size-at<8:return False
        f.seek(at);h=f.read(8)
        if len(h)!=8:return False
        n=int.from_bytes(h[:4],"big");kind=h[4:];head=8
        if n==1:
            ext=f.read(8)
            if len(ext)!=8:return False
            n=int.from_bytes(ext,"big");head=16
        elif n==0:n=size-at
        if n<head or n>size-at:return False
        if at==0 and (kind!=b"ftyp" or head!=8):return False
        if kind==b"ftyp" and at!=0:return False
        if kind==b"moov":
            if moov or n==head:return False
            moov=True
        if kind==b"mdat":
            if n==head:return False
            mdat=True
        at+=n
    return at==size and moov and mdat

def _signature(prefix,suffix,resource):
    if resource.uti=="public.jpeg":
        return prefix[:3]==b"\xff\xd8\xff" and suffix[-2:]==b"\xff\xd9"
    if resource.uti=="public.png":
        return media_signature(prefix,"public.png") and suffix[-8:]==b"IEND\xaeB`\x82"
    if resource.uti in ("public.heic","public.heif"):
        return media_signature(prefix,resource.uti)
    if resource.uti=="public.mpeg-4":return resource.role is Role.VIDEO and _mp4_ftyp(prefix)
    if resource.uti=="com.apple.quicktime-movie":
        # Container signature only, not a decoder/readability guarantee.
        if len(prefix)<16 or prefix[4:8]!=b"ftyp":return False
        n=int.from_bytes(prefix[:4],"big")
        if not 16<=n<=min(len(prefix),4096) or n%4:return False
        brands={prefix[8:12],*(prefix[i:i+4] for i in range(16,n,4))}
        return bool(brands&{b"qt  ",b"isom",b"mp41",b"mp42",b"avc1",b"iso2",b"hevc"})
    return False

def _headers(response,resource):
    if response.status_code not in (200,206) or response.is_redirect:raise Refused("media status")
    if response.headers.get("Content-Encoding","identity").lower()!="identity":raise Refused("media encoding")
    size=resource.size;length=response.headers.get("Content-Length")
    if type(length) is not str or not re.fullmatch(r"[0-9]{1,11}",length) or int(length)!=size:raise Refused("media length")
    span=response.headers.get("Content-Range")
    if span is None:
        if response.status_code==206:raise Refused("media range missing")
    else:
        if type(span) is not str or len(span)>80:raise Refused("media range")
        m=re.fullmatch(r"(?i:bytes)[ \t]+([0-9]{1,11})-([0-9]{1,11})/([0-9]{1,11})",span.strip(" \t"))
        if not m or tuple(map(int,m.groups()))!=(0,size-1,size):raise Refused("not entire media range")
    mime=response.headers.get("Content-Type","").split(";")[0].lower()
    allowed=STILL.get(resource.uti,("video/quicktime","video/mp4") if resource.uti=="com.apple.quicktime-movie" else ("video/mp4",) if resource.uti=="public.mpeg-4" else ())
    if not allowed or mime not in ("application/octet-stream",*allowed):raise Refused("media type")

def stage_fixture(response,resource,stage,*,cancelled=lambda:False,clock=time.monotonic,byte_budget=MAX_SIZE,_parent_held=False):
    # No network request entry: response fixture is trusted test input only.
    if LIVE_MULTI_STREAM or LIVE_MULTI_ORIGINAL:raise Refused("live streaming disabled")
    if type(resource) is not Resource or type(byte_budget) is not int or not 0<resource.size<=min(byte_budget,MAX_SIZE):raise Refused("stage byte budget")
    stage=Path(stage)
    if not stage.is_absolute() or not stage.is_dir() or stage.is_symlink() or any(stage.iterdir()):raise Refused("private stage")
    if type(_parent_held) is not bool:raise Refused("stage authority")
    for p in ((stage,) if _parent_held else (stage,*stage.parents)):
        s=p.lstat()
        if stat.S_ISLNK(s.st_mode) or getattr(s,"st_file_attributes",0)&0x400:raise Refused("linked stage")
    target=stage/"one-original.stage";before=stage.lstat();created=None;deadline=clock()+MAX_SECONDS
    try:
        _headers(response,resource)
        if cancelled():raise Refused("cancelled")
        with target.open("x+b") as f:
            created=os.fstat(f.fileno())
            if not stat.S_ISREG(created.st_mode) or created.st_nlink!=1:raise Refused("stage file identity")
            sha=hashlib.sha256();count=0;prefix=bytearray();suffix=bytearray()
            for chunk in response.iter_content(chunk_size=MAX_CHUNK):
                if cancelled() or clock()>=deadline:raise Refused("stage cancelled/deadline")
                if type(chunk) is not bytes or not 0<len(chunk)<=MAX_CHUNK or len(chunk)>resource.size-count:raise Refused("stage byte bounds")
                if f.write(chunk)!=len(chunk):raise Refused("short stage write")
                sha.update(chunk);count+=len(chunk)
                if len(prefix)<4096:prefix.extend(chunk[:4096-len(prefix)])
                suffix.extend(chunk[-16:]);del suffix[:-16]
            if count!=resource.size or not _signature(bytes(prefix),bytes(suffix),resource):raise Refused("media incomplete/signature")
            if cancelled() or clock()>=deadline:raise Refused("stage cancelled/deadline")
            if resource.uti=="public.mpeg-4" and not _mp4_structure(f,count,lambda:cancelled() or clock()>=deadline):raise Refused("mp4 container structure")
            f.flush();os.fsync(f.fileno());after=os.fstat(f.fileno())
            if not os.path.samestat(created,after) or after.st_nlink!=1 or after.st_size!=count or not os.path.samestat(before,stage.lstat()):raise Refused("stage identity changed")
            # Parent independently rehashes exact retained handle before any
            # publication. Child proof is transport SHA only.
        if not os.path.samestat(created,target.lstat()) or target.lstat().st_nlink!=1:raise Refused("stage name changed")
        return count,sha.digest()
    except BaseException:
        # Retry only fresh whole file with exact refreshed generation. Never
        # append/resume partial from opaque provider signature.
        if created is not None:
            try:
                current=target.lstat()
                if os.path.samestat(created,current) and current.st_nlink==1 and os.path.samestat(before,stage.lstat()) and not stat.S_ISLNK(current.st_mode):target.unlink()
            except OSError:pass
        raise
    finally:response.close()

def start_live(*_args,**_kwargs):raise Refused("live streaming not integrated")
