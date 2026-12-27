"""Disabled synthetic restore-only network authority; no live provider adapter.

No cookie/token extraction, persistence, actual accounts or production activation.
The future native adapter may use this gate only after separate cookie schema,
DPAPI, account enrollment and revocation proof. Run fixture tests explicitly.
"""
from dataclasses import dataclass, field
import hashlib
import hmac
import time
from types import SimpleNamespace

from offline_lab import Refused
from prepared_gate import PreparedGate, body_bytes, endpoint, SETUP, S

# Not imported by the application or packaged worker.
LIVE_RESTORE_ENABLED = False

class ValidateOnlyFixture:
    """One exact upstream /validate request, no SRP/accountLogin/trust/media.

    This wrapper delegates actual existing TLS, redirect, body and deadline
    enforcement and intentionally exposes no authentication/metadata mode switch.
    """
    def __init__(self, *, clock=time.monotonic):
        self._gate = PreparedGate(adp=False, clock=clock)
        self._used = False
        self._authorized = False
        self._bounded = False

    def authorize_prepared(self, request, kwargs):
        if self._used:
            raise Refused("restore attempt already consumed")
        # Consume even rejected attempts; no probing/retry or retry-as-login.
        self._used = True
        parsed = endpoint(request.url)
        if (request.method, parsed.hostname, parsed.path, parsed.query) != (
            "POST", SETUP, S + "/validate", ""
        ) or body_bytes(request) != b"null":
            raise Refused("restore-only route")
        headers = {key.lower(): value for key, value in request.headers.items()}
        if (headers.get("origin"), headers.get("referer")) != (
            "https://www.icloud.com", "https://www.icloud.com/"
        ):
            raise Refused("restore-only origin")
        result = self._gate.authorize_prepared(request, kwargs)
        self._authorized = True
        return result

    def bound(self, response):
        if not self._authorized or self._bounded:
            raise Refused("no outstanding restore authorization")
        self._bounded = True
        return self._gate.bound(response)


@dataclass(frozen=True)
class FixtureScope:
    account: bytes = field(repr=False)
    device: bytes = field(repr=False)
    archive: bytes = field(repr=False)
    library: bytes = field(repr=False)
    zone: bytes = field(repr=False)
    epoch: int

    def check(self):
        for value in (self.account, self.device, self.archive, self.library, self.zone):
            if type(value) is not bytes or len(value) != 32 or value == bytes(32):
                raise Refused("invalid fixture scope")
        if type(self.epoch) is not int or not 0 < self.epoch < 2**64:
            raise Refused("invalid fixture epoch")


def synthetic_account_fingerprint(key, dsid):
    """Fixture design uses a native-protected keyed fingerprint, not raw DSID.

    This does NOT read an authenticated provider; key is synthetic here.
    """
    if type(key) is not bytes or len(key) != 32 or key == bytes(32):
        raise Refused("invalid fixture key")
    if type(dsid) is not str or not 1 <= len(dsid) <= 64 or not dsid.isascii() or not dsid.isdecimal():
        raise Refused("invalid fixture account")
    return hmac.new(key, b"iPixly apple-account v1\0" + dsid.encode("ascii"), hashlib.sha256).digest()


def verify_fixture_restore(expected, current, response, *, enrollment_key, now, issued, expires, active):
    """Reject local rollback, wrong scope and challenge after mocked validation.

    Current scope/active state must come from independently verified durable
    enrollment. The fixture intentionally cannot prove library/zone from the
    count-only response; that must be rechecked before a metadata permission.
    """
    expected.check()
    current.check()
    if active is not True or expected != current:
        raise Refused("revoked or mismatched enrollment")
    if any(type(v) is not int for v in (now, issued, expires)) or not 0 < issued <= now < expires <= issued + 30 * 86400:
        raise Refused("expired fixture")
    if type(response) is not dict:
        raise Refused("invalid fixture response")
    dsinfo = response.get("dsInfo")
    if type(dsinfo) is not dict or not hmac.compare_digest(
        synthetic_account_fingerprint(enrollment_key, dsinfo.get("dsid")), expected.account
    ):
        raise Refused("unexpected fixture account")
    # Do not coerce missing, string or integer trust flags. No silent MFA.
    if response.get("hsaTrustedBrowser") is not True or response.get("hsaChallengeRequired") is not False:
        raise Refused("interactive reauthentication required")
    if type(dsinfo.get("hsaVersion")) is not int or not 1 <= dsinfo["hsaVersion"] <= 2:
        raise Refused("unreviewed authentication state")
    return True


def fixture_request():
    return SimpleNamespace(method="POST", url="https://setup.icloud.com/setup/ws/1/validate", body="null",
        headers={"Origin":"https://www.icloud.com", "Referer":"https://www.icloud.com/"})
