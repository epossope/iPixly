"""Retained exact output and fixed reference input, synthetic native handles."""
from tempfile import TemporaryDirectory
from pathlib import Path
import hashlib,json,unittest
from one_original import OwnerReference,stage_verified_bytes
from native_stage import HeldDirectory,RetainedProof
from reference_input import decode_reference,encode_reference
from offline_lab import Refused
from one_original_trial_native import sanitized_parent_result,persist_parent_result,RESULT,persist_session_shape,SCHEMA_RESULT
from one_original_entry import snapshot_session_shape,validate_session_shape,SCHEMA_FILE
DATA=b"synthetic-proof-only"
REF=OwnerReference("IMG_0042.HEIC",len(DATA),hashlib.sha256(DATA).hexdigest(),1798329600000)
class Tests(unittest.TestCase):
    def test_session_shape_no_value_access_and_fixed_output(self):
        class Cookie:
            def __init__(self,name,domain,path,expires):
                self.name=name;self.domain=domain;self.path=path;self.expires=expires
                self.secure=True;self.domain_specified=True;self.domain_initial_dot=domain.startswith(".")
                self.path_specified=True;self.discard=False
            @property
            def value(self):raise AssertionError("cookie value read")
        service=type("Service",(),{})()
        service.session=type("Session",(),{})()
        service.session.cookies=[Cookie("X-APPLE-WEBAUTH-TOKEN",".icloud.com","/",1000+100),
            Cookie("unknown-dynamic-private","private.example","/secret",9999),
            Cookie("aasp","idmsa.apple.com","/appleauth/auth",None)]
        service.session_data={"session_token":"secret-never-read","unknown-key":"private"}
        observed=snapshot_session_shape(service,clock=lambda:1000)
        self.assertEqual(observed["status"],"observed")
        self.assertEqual(observed["unknown_count"],1);self.assertEqual(len(observed["known"]),2)
        self.assertEqual(observed["known"][0]["scope"],"icloud_domain")
        self.assertEqual(observed["known"][0]["expiry"],"under_1d")
        self.assertEqual(observed["known"][1]["expiry"],"session")
        raw=json.dumps(observed)
        for forbidden in ("secret","private","unknown-dynamic","unknown-key","X-APPLE-WEBAUTH-TOKEN"):
            self.assertNotIn(forbidden,raw)
        self.assertTrue(observed["session_fields_present"]["session_token"])
        with self.assertRaises(ValueError):validate_session_shape({**observed,"value":"bad"})
        bad=json.loads(raw);bad["known"][0]["scope"]="private.example"
        with self.assertRaises(ValueError):validate_session_shape(bad)
        with TemporaryDirectory() as d:
            base=Path(d);persist_session_shape(base,observed)
            self.assertEqual(json.loads((base/SCHEMA_RESULT).read_bytes()),observed)
            with self.assertRaises(FileExistsError):persist_session_shape(base,observed)
            (base/"output").mkdir();(base/"output"/SCHEMA_FILE).write_text(raw)
            with HeldDirectory(base,"output") as held:
                with held.file(SCHEMA_FILE) as file:
                    self.assertEqual(validate_session_shape(json.loads(file.read(16384))),observed)
                    file.delete_exact()
                self.assertEqual(held.names(),set())
        service.session.cookies=[service.session.cookies[1]]*65
        self.assertEqual(snapshot_session_shape(service),{"status":"unavailable"})
    def test_parent_result_exclusive_and_sanitized(self):
        valid={"status":"unavailable","phase":"rank0_name"}
        self.assertEqual(sanitized_parent_result(valid),valid)
        for bad in ({"status":"unavailable","phase":"synthetic private text"},
                    {"status":"unavailable","phase":"rank0_name","secret":"not allowed"},
                    {"status":"ok","trial_id":"../unknown"}):
            self.assertEqual(sanitized_parent_result(bad),{"status":"unavailable","phase":"result_shape"})
        self.assertEqual(sanitized_parent_result({"status":"cleanup_unconfirmed","phase":"rank0_cdn"}),
                         {"status":"cleanup_unconfirmed","phase":"rank0_cdn"})
        with TemporaryDirectory() as d:
            base=Path(d)
            self.assertEqual(persist_parent_result(base,valid),valid)
            expected=(base/RESULT).read_bytes()
            self.assertEqual(json.loads(expected),valid)
            with self.assertRaises(FileExistsError):
                persist_parent_result(base,{"status":"unavailable","phase":"bootstrap"})
            self.assertEqual((base/RESULT).read_bytes(),expected)
    def test_reference_exact_schema_and_handle_consumption(self):
        self.assertEqual(decode_reference(encode_reference(REF)),REF)
        for bad in (b'{}',b'{"filename":"x","filename":"y"}',b'{"path":"C:/photo"}',b"x"*1025):
            with self.assertRaises(Refused):decode_reference(bad)
        with self.assertRaises(Refused):
            decode_reference(encode_reference(REF).replace(b"capture_utc_minute_ms",b"capture_utc_ms"))
        with TemporaryDirectory() as d:
            base=Path(d);p=base/"reference-input";p.mkdir();(p/"owner-reference.json").write_bytes(encode_reference(REF))
            with HeldDirectory(base,"reference-input") as held:
                self.assertEqual(held.names(),{"owner-reference.json"})
                with held.file("owner-reference.json") as f:
                    self.assertEqual(decode_reference(f.read(1024)),REF);f.delete_exact()
                self.assertEqual(held.names(),set())
    def test_verified_original_retained_and_locked_until_release(self):
        with TemporaryDirectory() as d:
            run=Path(d);out=run/"output";out.mkdir()
            with HeldDirectory(run,"output") as held:
                aggregate=stage_verified_bytes(out,REF,DATA)
                (out/"aggregate.json").write_text(json.dumps(aggregate),encoding="utf8")
                with RetainedProof(held,REF,0) as proof:
                    self.assertEqual(proof.result,aggregate)
                    with self.assertRaises(OSError):(out/"one-original.stage").write_bytes(b"changed")
                self.assertEqual((out/"one-original.stage").read_bytes(),DATA)
    def test_bad_or_extra_output_refused(self):
        with TemporaryDirectory() as d:
            run=Path(d);out=run/"output";out.mkdir()
            aggregate=stage_verified_bytes(out,REF,DATA)
            (out/"aggregate.json").write_text(json.dumps(aggregate),encoding="utf8")
            (out/"other").write_bytes(b"synthetic")
            with HeldDirectory(run,"output") as held:
                with self.assertRaises(Refused):RetainedProof(held,REF,0)
            self.assertEqual((out/"one-original.stage").read_bytes(),DATA)
if __name__=="__main__":unittest.main()
