import hashlib
import unittest
from http.cookiejar import Cookie
from offline_lab import Refused
from session_restore_only_fixture import FixtureScope,synthetic_account_fingerprint
from session_material_fixture import *
from session_material_fixture import _fixture_client,_FixtureValidationTransport


class Tests(unittest.TestCase):
    def extract(self,client):
        key=b"k"*32
        scope=FixtureScope(synthetic_account_fingerprint(key,"10001"),b"d"*32,b"a"*32,b"l"*32,b"z"*32,1)
        return extract_fixture_material(client,scope,scope,enrollment_key=key,now=100,issued=90,expires=200,active=True)

    def test_fixed_cross_language_vector(self):
        material=self.extract(_fixture_client())
        try:
            self.assertEqual(hashlib.sha256(material).hexdigest(),"c6892dec58c7d3a80d1640504868a55d9ac0572605900a78386a82bc7322342d")
        finally:
            for i in range(len(material)):material[i]=0

    def test_exact_restored_fixture_validate_only_and_mismatch(self):
        key=b"k"*32
        scope=FixtureScope(synthetic_account_fingerprint(key,"10001"),b"d"*32,b"a"*32,b"l"*32,b"z"*32,1)
        material=self.extract(_fixture_client())
        client,issued,expires=restore_fixture_material(material,now=110)
        response=_fixture_client().data
        transport=_FixtureValidationTransport(response)
        self.assertTrue(validate_restored_fixture(client,scope,scope,now=110,issued=issued,expires=expires,enrollment_key=key,active=True,transport=transport))
        self.assertEqual(transport.calls,1)
        with self.assertRaises(Refused):validate_restored_fixture(client,scope,scope,now=110,issued=issued,expires=expires,enrollment_key=key,active=True,transport=transport)
        response["dsInfo"]["dsid"]="10002"
        with self.assertRaises(Refused):validate_restored_fixture(client,scope,scope,now=110,issued=issued,expires=expires,enrollment_key=key,active=True,transport=_FixtureValidationTransport(response))
        bad=bytearray(material);bad[8]=1
        with self.assertRaises(Refused):restore_fixture_material(bad,now=110)
        with self.assertRaises(Refused):restore_fixture_material(material,now=200)
        material.append(0)
        with self.assertRaises(Refused):restore_fixture_material(material,now=110)

    def test_live_extraction_refuses_before_touching_values(self):
        class NoAccess:
            def __getattribute__(self,name):raise AssertionError("must not inspect live session")
        with self.assertRaises(Refused):extract_live_material(NoAccess(),NoAccess())

    def test_strict_cookie_flags_expiry_and_unknown_set(self):
        for name,value in (("name","unknown"),("domain","other.fixture.invalid"),("domain_specified",True),
                           ("domain_initial_dot",True),("path","/"),("path_specified",False),("secure",False),
                           ("discard",True),("expires",None),("expires",199),("value","bad;value"),
                           ("_rest",{}),("port","443")):
            client=_fixture_client()
            cookie=next(iter(client.session.cookies));setattr(cookie,name,value)
            with self.assertRaises(Refused):self.extract(client)

    def test_same_client_exact_fields_and_scope(self):
        for extra in ("password","trust_token","session_id","scnt","account_country","cookiejar"):
            client=_fixture_client();client.session_data[extra]="fixture"
            with self.assertRaises(Refused):self.extract(client)
        client=_fixture_client();client.data["dsInfo"]["dsid"]="10002"
        with self.assertRaises(Refused):self.extract(client)
        client=_fixture_client();client.data["hsaChallengeRequired"]=True
        with self.assertRaises(Refused):self.extract(client)
        client=_fixture_client();client.session.cookies.clear()
        with self.assertRaises(Refused):self.extract(client)
        client=_fixture_client();client.session.trust_env=True
        with self.assertRaises(Refused):self.extract(client)


if __name__=="__main__":unittest.main(verbosity=2)
