"""Synthetic parent-held wire-stage proof, no actual original or provider."""
import hashlib,unittest
from tempfile import TemporaryDirectory
from pathlib import Path
from one_original import OwnerReference,stage_verified_bytes
from native_stage import HeldDirectory
from native_provider_bridge_package import WireRetainedProof
from worker_ipc import Result,Status,State,Phase
from offline_lab import Refused
DATA=b"synthetic-wire-original"
REF=OwnerReference("IMG_SYNTHETIC.HEIC",len(DATA),hashlib.sha256(DATA).hexdigest(),1798329600000)
VERIFIED=Result(Status.OK,State.READY,Phase.VERIFIED,verified=REF.size)
CLOSED=Result(Status.OK,State.CLOSED,Phase.CLOSE_ACCEPTED)
class Tests(unittest.TestCase):
    def test_verified_wire_stage_held_until_release(self):
        with TemporaryDirectory() as d:
            root=Path(d);out=root/"output";out.mkdir()
            stage_verified_bytes(out,REF,DATA)
            with HeldDirectory(root,"output") as held:
                with WireRetainedProof(held,REF,VERIFIED,CLOSED,0) as proof:
                    self.assertTrue(proof.result["sha256_match"])
                    with self.assertRaises(OSError):(out/"one-original.stage").write_bytes(b"change")
                self.assertEqual((out/"one-original.stage").read_bytes(),DATA)
    def test_unverified_exit_close_and_hash_refused(self):
        with TemporaryDirectory() as d:
            root=Path(d);out=root/"output";out.mkdir()
            (out/"one-original.stage").write_bytes(b"x"*len(DATA))
            with HeldDirectory(root,"output") as held:
                with self.assertRaises(Refused):WireRetainedProof(held,REF,VERIFIED,CLOSED,0)
                self.assertEqual((out/"one-original.stage").read_bytes(),b"x"*len(DATA))
            (out/"one-original.stage").write_bytes(DATA)
            with HeldDirectory(root,"output") as held:
                for verified,closed,exitcode in (
                    (VERIFIED,CLOSED,1),
                    (VERIFIED,Result(Status.OK,State.CLOSING,Phase.CLOSE_ACCEPTED),0),
                    (Result(Status.OK,State.READY,Phase.VERIFIED,verified=REF.size+1),CLOSED,0),
                ):
                    with self.assertRaises(Refused):WireRetainedProof(held,REF,verified,closed,exitcode)
                (out/"unexpected").write_bytes(b"synthetic")
                with self.assertRaises(Refused):WireRetainedProof(held,REF,VERIFIED,CLOSED,0)
                self.assertEqual((out/"unexpected").read_bytes(),b"synthetic")
if __name__=="__main__":unittest.main()