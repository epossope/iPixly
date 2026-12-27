"""Exact disabled native provider child package source manifest. No launch."""
from pathlib import Path
import hashlib,json,re,os
from offline_lab import Refused
from native_stage import exact_object,Handle
ROOT=Path(__file__).resolve().parents[2]
LAB=ROOT/"tools/icloud-direct-lab"
BASE=ROOT/"target/wheel-audit"
MANIFEST_SHA="6bbd4821a7627207793b238fe93c8b10fa8ec3cfddebc0d0b7525e325e770eae"
CHILDREN=frozenset(('offline_lab.py', 'prepared_gate.py', 'metadata_probe.py', 'owner_console.py', 'metadata_login_child.py', 'inert_container_child.py', 'metadata_entry.py', 'one_original.py', 'one_original_entry.py', 'reference_input.py', 'provider_worker.py', 'worker_ipc.py', 'worker_ipc_winpipe.py', 'worker_native_input.py', 'provider_ipc_child.py'))
BUILD_SOURCES=frozenset(('memory_patch.py', 'prepared_patch.py', 'prepare_import.py', 'metadata_trial_native.py'))

def verify_bridge_sources():
    raw=(LAB/"audit/native-provider-bridge-manifest.json").read_bytes()
    if hashlib.sha256(raw).hexdigest()!=MANIFEST_SHA:raise Refused("bridge manifest pin")
    obj=json.loads(raw,object_pairs_hook=exact_object)
    if type(obj) is not dict or set(obj)!={"children","build_sources"}:raise Refused("bridge manifest shape")
    for category,names in (("children",CHILDREN),("build_sources",BUILD_SOURCES)):
        group=obj[category]
        if type(group) is not dict or set(group)!=names:raise Refused("bridge manifest files")
        for name,sha in group.items():
            if type(sha) is not str or not re.fullmatch("[a-f0-9]{64}",sha):raise Refused("bridge source digest")
            data=(LAB/name).read_bytes()
            if hashlib.sha256(data).hexdigest()!=sha:raise Refused("bridge source changed")
    return obj

def prepare_disabled_runtime(runtime):
    # Offline packaging only. No actual launcher or activation. Requires
    # exact previously audited PSF ZIP/wheelhouse, absent in this proof copy.
    from metadata_trial_native import verified_runtime
    from provider_ipc_child import LIVE_NATIVE_PROVIDER_IPC_ENABLED
    from provider_worker import LIVE_PROVIDER_WORKER_ENABLED
    from worker_native_input import LIVE_NATIVE_INPUT_ENABLED
    from metadata_probe import LIVE_METADATA_ENABLED
    from one_original import ONE_ORIGINAL_ENABLED
    if any((LIVE_NATIVE_PROVIDER_IPC_ENABLED,LIVE_PROVIDER_WORKER_ENABLED,LIVE_NATIVE_INPUT_ENABLED,LIVE_METADATA_ENABLED,ONE_ORIGINAL_ENABLED)):
        raise Refused("disabled package only")
    runtime=Path(runtime)
    if (not runtime.is_absolute() or runtime.name!="runtime" or runtime.parent.parent!=BASE
        or not re.fullmatch(r"provider-ipc-review-[a-f0-9]{32}",runtime.parent.name)):
        raise Refused("review runtime path")
    obj=verify_bridge_sources();handles=[]
    try:
        for path in (*reversed(runtime.parent.parents),runtime.parent):
            handles.append(Handle(path,directory=True))
        if os.path.lexists(runtime):raise Refused("review runtime already exists")
        verified_runtime(runtime)
        with Handle(runtime,directory=True):
            for name,sha in obj["children"].items():
                data=(LAB/name).read_bytes();out=runtime/name
                if hashlib.sha256(data).hexdigest()!=sha:raise Refused("bridge source changed")
                if out.exists():
                    if out.read_bytes()!=data:raise Refused("base child source mismatch")
                else:
                    with out.open("xb") as f:f.write(data)
        for h in handles:h.verify()
        return obj
    finally:
        for h in reversed(handles):h.close()

class WireRetainedProof:
    """Parent verifies actual IPC-selected stage; holds exact file for caller.

    No child aggregate.json required: the fixed wire result is authoritative
    only after exact child close+exit, and parent independently hashes held
    stage. Caller retains handle until its final scope/lease check; this
    helper does not publish, overwrite, move or remove original media.
    """
    def __init__(self,held,reference,verified,closed,exit_code):
        from one_original import OwnerReference
        from worker_ipc import Result,Status,State,Phase
        from native_stage import HeldDirectory
        self.media=None
        if type(reference) is not OwnerReference or type(held) is not HeldDirectory:raise Refused("wire retained scope")
        reference.validate()
        if (type(exit_code) is not int or exit_code!=0
            or verified!=Result(Status.OK,State.READY,Phase.VERIFIED,verified=reference.size)
            or closed!=Result(Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED)
            or type(verified) is not Result or type(closed) is not Result
            or held.names()!={"one-original.stage"}):
            raise Refused("wire stage proof shape")
        try:
            self.media=held.file("one-original.stage")
            data=self.media.read(reference.size)
            if len(data)!=reference.size or hashlib.sha256(data).hexdigest()!=reference.sha256:
                raise Refused("wire stage hash mismatch")
            self.media.verify(file=True);held.verify()
            self.result={"status":"ok","verified_original_bytes":reference.size,"sha256_match":True}
        except BaseException:self.close();raise
    def close(self):
        if self.media is not None:self.media.close();self.media=None
    def __enter__(self):return self
    def __exit__(self,*_):self.close()
