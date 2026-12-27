"""Actual Windows held-file/dir tests, synthetic bytes only."""
from pathlib import Path
from tempfile import TemporaryDirectory
import hashlib,json,os,unittest
from offline_lab import Refused
from one_original import OwnerReference,stage_verified_bytes
from native_stage import HeldDirectory,verify_and_discard_synthetic_output,lexical_local

DATA=b"synthetic-boundary-no-photo"
REF=OwnerReference("IMG_FIXTURE.HEIC",len(DATA),hashlib.sha256(DATA).hexdigest(),1798329600000)
class Tests(unittest.TestCase):
    def make(self):
        d=TemporaryDirectory();self.addCleanup(d.cleanup)
        run=Path(d.name);out=run/"output";out.mkdir()
        return run,out
    def write(self,out):
        result=stage_verified_bytes(out,REF,DATA)
        (out/"aggregate.json").write_text(json.dumps(result),encoding="utf8")
    def test_held_dir_prevents_rename_and_valid_output_cleans_exact(self):
        run,out=self.make()
        with HeldDirectory(run,"output") as held:
            with self.assertRaises(OSError):out.rename(run/"rename-attempt")
            self.write(out)
            with held.file("one-original.stage") as f:
                self.assertEqual(f.read(REF.size),DATA)
                with self.assertRaises(OSError):(out/"one-original.stage").write_bytes(b"changed")
                with self.assertRaises(OSError):(out/"one-original.stage").unlink()
            result=verify_and_discard_synthetic_output(held,REF,0)
            self.assertEqual(result,{"status":"ok","verified_original_bytes":REF.size,"sha256_match":True,"cleanup":True})
            self.assertEqual(held.names(),set())
    def test_unexpected_output_preserved_and_never_deleted(self):
        run,out=self.make();self.write(out)
        (out/"unexpected.txt").write_text("synthetic")
        with HeldDirectory(run,"output") as held:
            with self.assertRaises(Refused):verify_and_discard_synthetic_output(held,REF,0)
        self.assertTrue((out/"one-original.stage").exists());self.assertTrue((out/"unexpected.txt").exists())
    def test_bad_aggregate_and_bad_hash_refused(self):
        for edit in ("aggregate","duplicate","media"):
            run,out=self.make();self.write(out)
            if edit=="aggregate":
                (out/"aggregate.json").write_text('{"status":"ok","verified_original_bytes":true,"sha256_match":true}')
            elif edit=="duplicate":
                (out/"aggregate.json").write_text('{"status":"bad","status":"ok","verified_original_bytes":'+str(REF.size)+',"sha256_match":true}')
            else:(out/"one-original.stage").write_bytes(b"x"*REF.size)
            with HeldDirectory(run,"output") as held:
                with self.assertRaises(Refused):verify_and_discard_synthetic_output(held,REF,0)
            self.assertTrue((out/"one-original.stage").exists())
    def test_hardlink_refused_and_both_paths_preserved(self):
        run,out=self.make();self.write(out);link=run/"other-synthetic"
        os.link(out/"one-original.stage",link)
        with HeldDirectory(run,"output") as held:
            with self.assertRaises(Refused):verify_and_discard_synthetic_output(held,REF,0)
        self.assertEqual(link.read_bytes(),DATA)
        self.assertEqual((out/"one-original.stage").read_bytes(),DATA)
    def test_scope_and_exit_code(self):
        run,out=self.make();self.write(out)
        with self.assertRaises(Refused):HeldDirectory(run,"other")
        with HeldDirectory(run,"output") as held:
            with self.assertRaises(Refused):held.file("../outside")
            with self.assertRaises(Refused):verify_and_discard_synthetic_output(held,REF,1)
        for path in ("relative",r"C:\a\..\b",r"\\server\share\output",r"C:\file:ads"):
            with self.assertRaises(Refused):lexical_local(path)

if __name__=="__main__":unittest.main()
