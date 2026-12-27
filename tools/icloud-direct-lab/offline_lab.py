"""Offline planning/validation only. No account, network, child launches or session files."""
from dataclasses import dataclass, field
from datetime import date
from pathlib import Path
import hashlib
import re
import stat

UPSTREAM_VERSION = "1.36.2"
UPSTREAM_ASSET = "icloudpd-1.36.2-windows-amd64.exe"
UPSTREAM_SHA256 = "41a3767accdb72d336faa0ef61c1739fd309c6cd1b0ea0f44ba598df3398349f"
UPSTREAM_RELEASE = "https://github.com/icloud-photos-downloader/icloud_photos_downloader/releases/tag/v1.36.2"
# Official release list shows only rounded 21.2 MB; don't fabricate exact bytes.
UPSTREAM_EXACT_BYTES = None
PUBLISHER_PROVENANCE_VERIFIED = False
FROZEN_SBOM_AUDITED = False
NATIVE_CONTAINMENT_VERIFIED = False
ACCOUNT_FLOW_ENABLED = False
MAX_FILES = 8
MAX_BYTES = 64 * 1024 * 1024
MAX_SECONDS = 300
MEDIA_SUFFIXES = {".heic", ".heif", ".jpg", ".jpeg", ".png", ".dng", ".mov", ".mp4"}
UNSAFE_ATTRIBUTES = 0x400 | 0x1000 | 0x40000 | 0x400000 | 0x200 | 0x4 | 0x2

class Refused(Exception):
    """Message must not contain account, path, token, media identifier or contents."""

def require_live_gate():
    if not all((ACCOUNT_FLOW_ENABLED, UPSTREAM_EXACT_BYTES is not None,
                PUBLISHER_PROVENANCE_VERIFIED, FROZEN_SBOM_AUDITED,
                NATIVE_CONTAINMENT_VERIFIED)):
        raise Refused("live account flow unavailable: independent verification incomplete")
    # Deliberately no execution implementation.
    raise Refused("offline laboratory cannot launch external executable")


@dataclass(frozen=True)
class Plan:
    # Upstream CLI requires a username argument. Do not expose it through repr/logs.
    account: str = field(repr=False)
    helper: Path = field(repr=False)
    session: Path = field(repr=False)
    stage: Path = field(repr=False)
    first: date
    last: date
    adp_consent: bool = False

    def validate(self):
        if (not isinstance(self.account, str) or len(self.account) > 254 or
            not re.fullmatch(r"[A-Za-z0-9._+%'-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}", self.account)):
            raise Refused("invalid account identifier")
        if not isinstance(self.first, date) or not isinstance(self.last, date):
            raise Refused("invalid interval")
        if not date(2015, 1, 1) <= self.first < self.last <= date(2020, 1, 1):
            raise Refused("outside approved experimental historical window")
        if (self.last - self.first).days > 1:
            raise Refused("experimental window exceeds one day")
        if self.helper.name != UPSTREAM_ASSET or not self.helper.is_absolute():
            raise Refused("invalid helper identity")
        # Session and media staging must be separate sibling directories.
        if any(not p.is_absolute() or ".." in p.parts for p in (self.helper, self.stage, self.session)):
            raise Refused("invalid local paths")
        if self.stage.parent != self.session.parent or self.stage == self.session:
            raise Refused("session and stage are not disjoint siblings")

    def mock_arguments(self):
        """Fixed CLI contract. Only injected test mock consumes these; never spawn."""
        self.validate()
        args = [
            str(self.helper),
            "--password-provider", "console",
            "--mfa-provider", "console",
            "--username", self.account,
            "--cookie-directory", str(self.session),
            "--directory", str(self.stage),
            "--size", "original",
            "--live-photo-size", "original",
            "--force-size",
            "--skip-created-before", self.first.isoformat(),
            "--skip-created-after", self.last.isoformat(),
            "--log-level", "error",
            "--no-progress-bar",
        ]
        if self.adp_consent:
            args.append("--adp-web-access")
        return tuple(args)


def ordinary(st):
    return not (getattr(st, "st_file_attributes", 0) & UNSAFE_ATTRIBUTES)


def completed_stage_summary(stage: Path, *, max_files=MAX_FILES, max_bytes=MAX_BYTES):
    """Synthetic stage proof only. Not TOCTOU-safe for live data; native-held-handle
    production validation is mandatory. No archive publication or path/hash output."""
    files = bytes_total = 0
    stack = [stage]
    if not stat.S_ISDIR(stage.lstat().st_mode) or not ordinary(stage.lstat()):
        raise Refused("unsafe stage root")
    while stack:
        if len(stack) > 128:
            raise Refused("stage directory budget")
        d = stack.pop()
        for p in d.iterdir():
            s = p.lstat()
            if not ordinary(s) or stat.S_ISLNK(s.st_mode):
                raise Refused("unsafe staged object")
            if stat.S_ISDIR(s.st_mode):
                if len(p.relative_to(stage).parts) > 4:
                    raise Refused("stage depth budget")
                stack.append(p)
                continue
            if not stat.S_ISREG(s.st_mode) or s.st_nlink != 1:
                raise Refused("unsafe staged object")
            if p.suffix.lower() not in MEDIA_SUFFIXES or s.st_size <= 0:
                raise Refused("incomplete or nonmedia stage")
            files += 1
            bytes_total += s.st_size
            if files > max_files or bytes_total > max_bytes:
                raise Refused("stage data budget")
            h = hashlib.sha256()
            with p.open("rb") as f:
                for chunk in iter(lambda: f.read(64 * 1024), b""):
                    h.update(chunk)
            if p.lstat() != s:
                raise Refused("stage changed")
            # Actual archive independently rehashes under held identity; this mock does not publish.
            assert len(h.digest()) == 32
    if not files:
        raise Refused("no complete staged originals")
    return files, bytes_total


def run_synthetic(plan, runner, cancelled=lambda: False):
    """Pure injected state machine; never receives or captures password/2FA."""
    if cancelled():
        return "cancelled", 0, 0
    result = runner(plan.mock_arguments(), MAX_SECONDS)
    if cancelled() or result == "cancelled":
        return "cancelled", 0, 0
    if result != "ok":
        # Opaque sanitized outcomes only; never send child stdout/stderr to iPixly.
        return "failed", 0, 0
    count, total = completed_stage_summary(plan.stage)
    return "staged", count, total
