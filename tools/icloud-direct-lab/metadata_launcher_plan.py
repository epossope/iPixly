"""Disabled native launcher contract for a single future owner metadata probe.
No process/profile creation here. Actual inert native launcher proof is separate.
"""
from dataclasses import dataclass,field
from pathlib import Path
from offline_lab import Refused
from native_metadata_gate import internet_client_sid
from metadata_probe import LIVE_METADATA_ENABLED

TRIAL_ACTIVATED=False
CREATE_FLAGS=0x00080000|0x00000400|0x00000010|0x00000004
HARD_DEADLINE_SECONDS=300

@dataclass(frozen=True)
class OwnerAcceptance:
    explicit_one_time: bool
    count_only: bool
    broad_native_egress_understood: bool
    no_archive_assignment: bool

@dataclass(frozen=True)
class NativeTrialPlan:
    executable: Path=field(repr=False)
    entry: Path=field(repr=False)
    result: Path=field(repr=False)
    args: tuple=field(repr=False)
    create_flags: int
    deadline_seconds: int
    native_capability: str

def build_plan(runtime,output):
    # Only own controlled staging tree, no arbitrary arguments or credentials.
    if not runtime.is_absolute() or not output.is_absolute() or runtime.parent!=output.parent:
        raise Refused("invalid private runtime scope")
    exe=runtime/"python.exe";entry=runtime/"metadata_entry.py";result=output/"aggregate.json"
    return NativeTrialPlan(exe,entry,result,(str(exe),"-I","-B",str(entry),str(result)),
        CREATE_FLAGS,HARD_DEADLINE_SECONDS,"internetClient")

def authorize_launch(plan,acceptance):
    if not all((acceptance.explicit_one_time,acceptance.count_only,
                acceptance.broad_native_egress_understood,acceptance.no_archive_assignment)):
        raise Refused("explicit owner scope incomplete")
    if not (TRIAL_ACTIVATED and LIVE_METADATA_ENABLED):
        raise Refused("metadata-only launch disabled")
    # Native process/profile/ACL/capability/Job implementation must be
    # integrated and independently reviewed before flipping both flags.
    return plan
