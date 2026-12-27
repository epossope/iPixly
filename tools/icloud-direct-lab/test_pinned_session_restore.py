"""Offline test of selected, hash-pinned upstream auth methods against fake transport.

Run explicitly with --wheel PATH. No package installation/import, network,
account login, credential storage, or source extraction to disk. Mock success
proves client control flow only, not Apple server or cookie requirements.
"""
import argparse
import ast
import contextlib
import hashlib
import logging
import json
import unittest
import uuid
import zipfile
from pathlib import Path

WHEEL_SHA = "2aedf3bd1957fbfc4363339263f2a2502796f89ebda02772300b52a0fe894bc4"
BASE_SHA = "7690a3b0c9b19551e8d5076b4992900c82cee3fa44f12bd5032608589475696a"
SESSION_SHA = "d7a4b0c5f7b309af53609171c86080b5ce264591dbd43d5a281b67d97f179e4c"
METHODS = {"authenticate", "_validate_token", "_authenticate_with_token",
           "requires_2sa", "requires_2fa", "is_trusted_session"}
SUBJECT = None

class ResponseError(Exception): pass
class FailedLogin(Exception): pass
class ConnectionErrorFixture(Exception): pass


def load_pinned_methods(wheel):
    if wheel.stat().st_size > 50 * 1024**2 or hashlib.sha256(wheel.read_bytes()).hexdigest() != WHEEL_SHA:
        raise ValueError("unexpected wheel identity")
    with zipfile.ZipFile(wheel) as archive:
        base = archive.read("pyicloud_ipd/base.py")
        session = archive.read("pyicloud_ipd/session.py")
    if hashlib.sha256(base).hexdigest() != BASE_SHA or hashlib.sha256(session).hexdigest() != SESSION_SHA:
        raise ValueError("unexpected source identity")
    tree = ast.parse(base)
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "PyiCloudService")
    selected = [node for node in cls.body if isinstance(node, ast.FunctionDef) and node.name in METHODS]
    if {node.name for node in selected} != METHODS:
        raise ValueError("upstream method set changed")
    # Execute only the selected upstream method bodies, under exact known source
    # hash, with synthetic dependencies. No real PyiCloudService constructor,
    # PyiCloudSession, imports, requests, file reads/writes or internet.
    for node in selected:
        node.returns = None
        for arg in [*node.args.posonlyargs, *node.args.args, *node.args.kwonlyargs]:
            arg.annotation = None
    fake_cls = ast.ClassDef(name="PinnedMethods", bases=[], keywords=[], body=selected, decorator_list=[])
    origin = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "origin_referer_headers")
    origin.returns = None
    for arg in origin.args.args:
        arg.annotation = None
    module = ast.fix_missing_locations(ast.Module(body=[origin, fake_cls], type_ignores=[]))
    namespace = {"__builtins__": {"__build_class__": __build_class__, "property": property,
                                  "str": str, "bool": bool, "list": list},
                 "__name__": "pinned_fixture", "LOGGER": logging.getLogger("pinned_fixture"),
                 "PyiCloudAPIResponseException": ResponseError,
                 "PyiCloudFailedLoginException": FailedLogin,
                 "PyiCloudConnectionException": ConnectionErrorFixture,
                 "typing": __import__("typing"), "json": json}
    exec(compile(module, "pinned-wheel-selected-methods", "exec"), namespace)
    return namespace["PinnedMethods"]


class FakeResponse:
    def __init__(self, body): self.body = body
    def json(self): return self.body


class FakeTransport:
    """Never perform actual requests; validate method/path/data then synthesize results."""
    def __init__(self, body, *, invalid=False):
        self.body = body
        self.invalid = invalid
        self.paths = []
        self.last_payload = None
    def post(self, url, *, data, headers=None):
        if url == "fixture://setup/validate":
            assert data == "null"
            assert headers == {"Origin": "fixture://home", "Referer": "fixture://home/"}
        elif url == "fixture://setup/accountLogin":
            self.last_payload = json.loads(data)
        else:
            raise AssertionError("unexpected fake request")
        self.paths.append(url.rsplit("/", 1)[-1])
        if self.invalid:
            raise ResponseError("synthetic expired")
        return FakeResponse(self.body)


def subject(*, has_token=True, invalid=False, trusted=True, account="fixture-account-id"):
    obj = SUBJECT()
    obj.apple_id = "fixture-login"  # no real account
    obj.session_data = {"session_token": "fixture-token"} if has_token else {}
    obj.data = {}
    obj.params = {}
    obj.response_observer = None
    obj.HOME_ENDPOINT = "fixture://home"
    obj.SETUP_ENDPOINT = "fixture://setup"
    obj.use_rules = lambda _: contextlib.nullcontext()
    obj.password_calls = 0
    def password_provider():
        obj.password_calls += 1
        return None  # require user to authenticate, never supply a password
    obj.password_provider = password_provider
    obj.session = FakeTransport({"dsInfo": {"dsid": account, "hsaVersion": 2,
        "hasICloudQualifyingDevice": True}, "webservices": {},
        "hsaTrustedBrowser": trusted, "hsaChallengeRequired": not trusted}, invalid=invalid)
    return obj


def gate_session(obj, expected_account):
    """Synthetic production handoff policy, not an authentication implementation."""
    return (obj.params.get("dsid") == expected_account and obj.is_trusted_session is True
            and not obj.requires_2sa and not obj.requires_2fa)


def validate_restore_fixture_header_bundle(fields):
    """Provisional exact named-field subset for completed same-client fixtures.

    It is NOT sufficient to restore: cookie name/domain/expiry contract remains
    unproven. No arbitrary upstream session dict, password, trust token, code,
    or browser jar is accepted. Bounds are local policy, not Apple spec.
    """
    if type(fields) is not dict or set(fields) != {"client_id", "session_token"}:
        raise ValueError("unexpected restore fields")
    client, token = fields["client_id"], fields["session_token"]
    if not isinstance(client, str) or not client.startswith("auth-"):
        raise ValueError("invalid client id")
    try: parsed = uuid.UUID(client[5:])
    except (ValueError, AttributeError): raise ValueError("invalid client id") from None
    if str(parsed) != client[5:] or parsed.int == 0:
        raise ValueError("invalid client id")
    if not isinstance(token, str) or not 1 <= len(token) <= 8192 or any(not 33 <= ord(c) <= 126 for c in token):
        raise ValueError("invalid session token")
    return True

@unittest.skipUnless(SUBJECT is not None, "run explicit pinned wheel audit with --wheel")
class RestoreTests(unittest.TestCase):
    def test_minimal_named_fixture_fields_are_not_a_generic_credential_bundle(self):
        fields = {"client_id": "auth-11111111-1111-1111-1111-111111111111", "session_token": "synthetic-header-token"}
        self.assertTrue(validate_restore_fixture_header_bundle(fields))
        for extra in ("password", "trust_token", "scnt", "session_id", "verificationCode", "cookies", "account_country"):
            with self.assertRaises(ValueError): validate_restore_fixture_header_bundle({**fields, extra: "fixture"})
        for bad in ("", "fixture\r\n", "x" * 8193):
            with self.assertRaises(ValueError): validate_restore_fixture_header_bundle({**fields, "session_token": bad})
        with self.assertRaises(ValueError): validate_restore_fixture_header_bundle({**fields, "client_id": "unknown"})
    def test_valid_saved_client_session_does_not_request_password(self):
        obj = subject(); obj.authenticate()
        self.assertEqual(obj.password_calls, 0)
        self.assertEqual(obj.session.paths, ["validate"])
        self.assertTrue(gate_session(obj, "fixture-account-id"))

    def test_expired_missing_and_force_refresh_require_interactive_login(self):
        for kwargs, forced, paths in (({"invalid": True}, False, ["validate"]),
                                    ({"has_token": False}, False, []), ({}, True, [])):
            obj = subject(**kwargs)
            with self.assertRaises(FailedLogin): obj.authenticate(force_refresh=forced)
            self.assertEqual(obj.password_calls, 1)
            self.assertEqual(obj.session.paths, paths)

    def test_token_login_method_is_not_a_passwordless_expiry_fallback(self):
        obj = subject(); obj.session_data.update(account_country="ZZ", trust_token="fixture-trust")
        obj._authenticate_with_token()
        self.assertEqual(obj.session.paths, ["accountLogin"])
        self.assertEqual(set(obj.session.last_payload), {"accountCountryCode", "dsWebAuthToken", "extended_login", "trustToken"})
        self.assertEqual(obj.password_calls, 0)
        expired = subject(invalid=True)
        with self.assertRaises(FailedLogin): expired.authenticate()
        self.assertEqual(expired.session.paths, ["validate"])
        self.assertEqual(expired.password_calls, 1)

    def test_trust_challenge_and_account_mismatch_block_background_use(self):
        obj = subject(trusted=False); obj.authenticate()
        self.assertTrue(obj.requires_2fa)
        self.assertFalse(gate_session(obj, "fixture-account-id"))
        obj = subject(account="different-fixture-account"); obj.authenticate()
        self.assertFalse(gate_session(obj, "fixture-account-id"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--wheel", required=True, type=Path)
    args = parser.parse_args()
    SUBJECT = load_pinned_methods(args.wheel)
    # Decorator evaluates during import, before the explicit wheel is loaded.
    RestoreTests.__unittest_skip__ = False
    unittest.main(argv=[__file__], verbosity=2)
