"""Feature-off session material parser/extractor. No live cookie schema approved.

The only implemented policy is a non-Apple synthetic cookie, using the same
fixture-owned in-memory session object. No browser, file, network or raw live
session values. This module is not imported by packaged or installed workers.
"""
from dataclasses import dataclass,field
from http.cookiejar import Cookie, CookieJar
from types import SimpleNamespace
import struct
import uuid
from offline_lab import Refused
from session_restore_only_fixture import verify_fixture_restore,ValidateOnlyFixture,fixture_request

LIVE_POLICY = None
MAGIC = b"IPXSMT01"
FIXTURE_PROFILE = 254
MAX_MATERIAL=12*1024
MAX_LIFETIME=30*86400
# Name, issuer scope, exact path, host-only/domain flags, secure, HttpOnly,
# and persistent lifetime are explicit. These are NOT Apple cookie rules.
FIXTURE_COOKIE_NAME="IPX_TEST_AUTH"
FIXTURE_HOST="setup.fixture.invalid"
FIXTURE_PATH="/setup/ws/1/validate"


def extract_live_material(_authenticated_client, _native_grant):
    # No cookie/header values are read unless an exact minimal provider-owned
    # cookie schema has been reviewed and approved. Presence of observed
    # cookie labels or a successful full sign-in does NOT establish it.
    raise Refused("remembered session schema not yet verified")


@dataclass
class _FixtureClient:
    session_data:dict=field(repr=False)
    session:object=field(repr=False)
    data:dict=field(repr=False)
    memory_only:bool=True
    password_filter:object=field(default=None,repr=False)


def _ascii_field(value, limit, *, cookie=False):
    if type(value) is not str or not value.isascii() or not 1<=len(value)<=limit:
        raise Refused("invalid fixture material field")
    if any(not 33<=ord(c)<=126 for c in value):
        raise Refused("invalid fixture material field")
    if cookie and any(c in value for c in '",;\\'):
        raise Refused("invalid fixture cookie octet")
    return value.encode("ascii")


def _client_id(value):
    if type(value) is not str or not value.startswith("auth-"):
        raise Refused("invalid fixture client ID")
    try:parsed=uuid.UUID(value[5:])
    except (ValueError,AttributeError):raise Refused("invalid fixture client ID") from None
    if not parsed.int or str(parsed)!=value[5:]:
        raise Refused("invalid fixture client ID")
    return _ascii_field(value,41)


def extract_fixture_material(client, expected, current, *, enrollment_key, now, issued, expires, active):
    """Extract only fields belonging to the same proved fixture client.

    Reject all unknown/duplicate/missing cookies, extra auth headers, session-
    only/discarded/expired cookies, malformed issuer/host/path/security flags.
    No serialization of arbitrary dictionaries or whole cookie jars.
    """
    if type(client) is not _FixtureClient or client.memory_only is not True or client.password_filter is not None:
        raise Refused("invalid fixture client")
    if getattr(client.session,"trust_env",None) is not False or getattr(client.session,"verify",None) is not True:
        raise Refused("invalid fixture TLS")
    verify_fixture_restore(expected,current,client.data,enrollment_key=enrollment_key,now=now,issued=issued,expires=expires,active=active)
    fields=client.session_data
    if type(fields) is not dict or set(fields)!={"client_id","session_token"}:
        raise Refused("unreviewed fixture session fields")
    client_id=_client_id(fields["client_id"])
    token=_ascii_field(fields["session_token"],8192)
    jar=client.session.cookies
    if type(jar) is not CookieJar:
        raise Refused("unreviewed fixture cookie jar")
    cookies=list(jar)
    if len(cookies)!=1:
        raise Refused("unreviewed fixture cookie set")
    c=cookies[0]
    if (type(c) is not Cookie or c.name!=FIXTURE_COOKIE_NAME or c.domain!=FIXTURE_HOST or
        c.path!=FIXTURE_PATH or c.version!=0 or c.domain_specified is not False or c.domain_initial_dot is not False or
        c.path_specified is not True or c.secure is not True or c.discard is not False or
        c.port is not None or c.port_specified is not False or
        type(c.expires) is not int or not now<c.expires or expires>c.expires or
        c._rest!={"HttpOnly":None}):
        raise Refused("unreviewed fixture cookie shape")
    value=_ascii_field(c.value,2048,cookie=True)
    out=bytearray(struct.pack("<8sBQQHHB",MAGIC,FIXTURE_PROFILE,issued,expires,len(client_id),len(token),1))
    out.extend(client_id);out.extend(token)
    out.extend(struct.pack("<BQH",1,c.expires,len(value)));out.extend(value)
    if len(out)>MAX_MATERIAL:
        raise Refused("fixture material size")
    return out


def _fixture_client():
    # deterministic synthetic fields shared with Rust test vector, not account data
    jar=CookieJar()
    jar.set_cookie(Cookie(0,FIXTURE_COOKIE_NAME,"fixture-cookie",None,False,FIXTURE_HOST,
                           False,False,FIXTURE_PATH,True,True,250,False,None,None,{"HttpOnly":None},False))
    return _FixtureClient({"client_id":"auth-11111111-1111-1111-1111-111111111111","session_token":"fixture-token"},
                          SimpleNamespace(cookies=jar,trust_env=False,verify=True),
                          {"dsInfo":{"dsid":"10001","hsaVersion":2},"hsaTrustedBrowser":True,"hsaChallengeRequired":False})

def restore_fixture_material(material, *, now):
    """Decode only fixture profile 254 into a new in-memory fixture client.

    No actual provider/session constructor, file or network. A native decrypted
    fixture must match the same exact profile and bounds; unknown profiles are
    refused before constructing a jar.
    """
    if type(material) is not bytearray or not 30<=len(material)<=MAX_MATERIAL:
        raise Refused("invalid fixture material")
    view=memoryview(material);offset=0
    def take(n):
        nonlocal offset
        if type(n) is not int or n<0 or offset+n>len(view):
            raise Refused("truncated fixture material")
        value=view[offset:offset+n];offset+=n;return value
    magic,profile,issued,expires,client_len,token_len,count=struct.unpack("<8sBQQHHB",take(30))
    if magic!=MAGIC or profile!=FIXTURE_PROFILE or count!=1 or type(now) is not int or not 0<issued<=now<expires<=issued+MAX_LIFETIME:
        raise Refused("invalid or expired fixture material")
    try:
        client_id=take(client_len).tobytes().decode("ascii")
        token=take(token_len).tobytes().decode("ascii")
        cookie_id,cookie_expiry,value_len=struct.unpack("<BQH",take(11))
        value=take(value_len).tobytes().decode("ascii")
    except UnicodeError:
        raise Refused("invalid fixture material") from None
    if cookie_id!=1 or cookie_expiry<expires or cookie_expiry<=now or offset!=len(view):
        raise Refused("invalid fixture cookie record")
    _client_id(client_id);_ascii_field(token,8192);_ascii_field(value,2048,cookie=True)
    jar=CookieJar()
    jar.set_cookie(Cookie(0,FIXTURE_COOKIE_NAME,value,None,False,FIXTURE_HOST,False,False,FIXTURE_PATH,
                           True,True,cookie_expiry,False,None,None,{"HttpOnly":None},False))
    return _FixtureClient({"client_id":client_id,"session_token":token},
                          SimpleNamespace(cookies=jar,trust_env=False,verify=True),{}),issued,expires

def validate_restored_fixture(client, expected,current, *, now,issued,expires,enrollment_key,active,transport):
    """Synthetic transport only: caller is an explicit fixture with no network.

    Reconstruct the same one-shot gate, then demand a trusted current account
    response. Never ask for password or allow alternate auth route. This helper
    is not imported by live provider.
    """
    if type(client) is not _FixtureClient or type(transport) is not _FixtureValidationTransport:
        raise Refused("unreviewed fixture transport")
    gate=ValidateOnlyFixture(clock=lambda:0)
    request=fixture_request()
    kwargs=gate.authorize_prepared(request,{"verify":True})
    response=transport.mock_validate(client,request,kwargs)
    # Fake transport returns a bounded canonical fixture response and consumes
    # the exact same gate. No HTTP object or requests.Session is used.
    raw=gate.bound(response)
    import json
    data=json.loads(raw._content)
    verify_fixture_restore(expected,current,data,enrollment_key=enrollment_key,
                           now=now,issued=issued,expires=expires,active=active)
    return True

class _FixtureValidationTransport:
    def __init__(self, response):
        self._response=response
        self.calls=0
    def mock_validate(self,client,request,kwargs):
        if self.calls or client.session_data.get("session_token")!="fixture-token" or len(list(client.session.cookies))!=1 or kwargs["verify"] is not True or kwargs["allow_redirects"] is not False:
            raise Refused("invalid fixture validation")
        if next(iter(client.session.cookies)).value!="fixture-cookie":
            raise Refused("invalid fixture validation")
        self.calls+=1
        return _FixtureResponse(self._response)
class _FixtureResponse:
    def __init__(self,response):
        import json
        self.payload=json.dumps(response).encode("ascii")
        self.status_code=200
        self.headers={"Content-Length":str(len(self.payload))}
    def iter_content(self,chunk_size):
        yield self.payload
    def close(self):pass
