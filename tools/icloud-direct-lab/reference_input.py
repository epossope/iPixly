"""Bounded exact owner reference metadata; no photo path, account or credentials."""
import json
from one_original import OwnerReference
from offline_lab import Refused

def exact_object(pairs):
    result={}
    for k,v in pairs:
        if k in result:raise Refused("duplicate reference field")
        result[k]=v
    return result

def decode_reference(raw):
    if type(raw) is not bytes or not 0<len(raw)<=1024:raise Refused("reference size")
    try:obj=json.loads(raw.decode("utf8"),object_pairs_hook=exact_object)
    except (ValueError,UnicodeError):raise Refused("reference format") from None
    if type(obj) is not dict or set(obj)!={"filename","size","sha256","capture_utc_minute_ms"}:
        raise Refused("reference shape")
    ref=OwnerReference(obj["filename"],obj["size"],obj["sha256"],obj["capture_utc_minute_ms"])
    ref.validate()
    return ref

def encode_reference(ref):
    if type(ref) is not OwnerReference:raise Refused("reference type")
    ref.validate()
    return json.dumps({"filename":ref.filename,"size":ref.size,"sha256":ref.sha256,
                       "capture_utc_minute_ms":ref.capture_utc_minute_ms},ensure_ascii=True,separators=(",",":")).encode("utf8")
