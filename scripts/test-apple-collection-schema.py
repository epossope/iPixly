"""Synthetic-only tests for apple-collection-schema.py."""
import hashlib
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

spec = spec_from_file_location("apple_collection_schema", Path(__file__).with_name("apple-collection-schema.py"))
probe = module_from_spec(spec)
spec.loader.exec_module(probe)


def fixture(db, pair=("ZASSETFORFACE", "ZPERSONFORFACE")):
    asset_fk, person_fk = pair
    db.executescript(f"""
    CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY, ZHIDDEN INTEGER, ZTRASHEDSTATE INTEGER,
                       ZVISIBILITYSTATE INTEGER, ZMOMENT INTEGER);
    INSERT INTO ZASSET VALUES (11,0,0,0,51),(12,1,0,0,51),(13,0,0,0,52);
    CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY, ZDISPLAYNAME TEXT, ZFULLNAME TEXT,
        ZTYPE INTEGER, ZMANUALORDER INTEGER, ZSUGGESTEDFORCLIENTTYPE INTEGER,
        ZVERIFIEDTYPE INTEGER, ZCLOUDDELETESTATE INTEGER, ZMERGETARGETPERSON INTEGER,
        ZKEYFACE INTEGER);
    INSERT INTO ZPERSON VALUES (1,'PRIVATE-SYNTHETIC-NAME',NULL,0,1,0,0,0,NULL,101),
        (2,NULL,NULL,1,NULL,1,1,0,NULL,102),(3,NULL,NULL,77777,NULL,NULL,1,0,0,103),
        (4,NULL,NULL,0,0,NULL,1,1,NULL,104);
    CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,{asset_fk} INTEGER,{person_fk} INTEGER,
                              ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER);
    INSERT INTO ZDETECTEDFACE VALUES (101,11,1,0,0,1),(102,11,2,0,0,1),
        (103,12,3,0,0,1),(104,11,4,0,0,1);
    CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER,Z_NAME TEXT);
    INSERT INTO Z_PRIMARYKEY VALUES(27,'Album'),(3,'Asset'),(26,'GenericAlbum');
    CREATE TABLE ZGENERICALBUM(Z_PK INTEGER PRIMARY KEY, ZTITLE TEXT, ZUUID TEXT,
        ZKIND INTEGER,ZTRASHEDSTATE INTEGER,ZCLOUDDELETESTATE INTEGER,ZPARENTFOLDER INTEGER,
        Z_FOK_PARENTFOLDER INTEGER,ZCUSTOMSORTKEY INTEGER,ZCUSTOMSORTASCENDING INTEGER,
        ZISPINNED INTEGER,ZCACHEDCOUNT INTEGER);
    INSERT INTO ZGENERICALBUM VALUES
        (21,'PRIVATE-SYNTHETIC-ALBUM','11111111-1111-1111-1111-111111111111',2,0,0,29,5,0,0,1,2),
        (22,'PRIVATE-EMPTY','22222222-2222-2222-2222-222222222222',2,0,0,29,2,1,1,0,0),
        (23,'PRIVATE-DELETED','33333333-3333-3333-3333-333333333333',2,0,1,29,1,5,0,1,1),
        (29,'PRIVATE-FOLDER','44444444-4444-4444-4444-444444444444',4000,0,0,0,0,NULL,NULL,0,1);
    CREATE TABLE Z_27ASSETS(Z_27ALBUMS INTEGER, Z_3ASSETS INTEGER,Z_FOK_3ASSETS INTEGER);
    INSERT INTO Z_27ASSETS VALUES(21,11,5),(21,12,1),(23,13,0);
    CREATE TABLE ZMOMENT(Z_PK INTEGER PRIMARY KEY,ZTITLE TEXT,ZUUID TEXT,ZTRASHEDSTATE INTEGER);
    INSERT INTO ZMOMENT VALUES(51,'PRIVATE-MOMENT','synthetic',0),(52,'PRIVATE-TRASHED-MOMENT','synthetic2',1);
    CREATE TABLE ZMEMORY(Z_PK INTEGER PRIMARY KEY,ZUUID TEXT,ZKEYASSET INTEGER,ZASSETLISTPREDICATE BLOB);
    INSERT INTO ZMEMORY VALUES(61,'PRIVATE-MEMORY',11,X'ABCD1234');
    """)
    db.commit()


class ProbeTests(unittest.TestCase):
    def test_exact_old_and_new_fk_and_no_values(self):
        for pair, generation in ((("ZASSETFORFACE", "ZPERSONFORFACE"), "modern"),
                                 (("ZASSET", "ZPERSON"), "legacy")):
            with sqlite3.connect(":memory:") as db:
                fixture(db, pair)
                report = probe.inspect(db)
                people = report["people"]
                self.assertEqual(people["face_relation"], generation)
                self.assertEqual(people["active_person_rows"], 3)
                self.assertEqual(people["active_named_rows"], 1)
                self.assertEqual(people["active_blank_same_person_visible_key_rows"], 1)
                self.assertEqual(people["ZTYPE"]["other"], 1)
                self.assertEqual(people["ui_visibility"], "unproven")
                albums = report["albums"]
                self.assertEqual(albums["membership_relation"], "unique")
                self.assertEqual(albums["active_user_albums"], 2)
                self.assertEqual(albums["active_user_albums_without_link_rows"], 1)
                self.assertEqual(albums["active_user_album_link_rows"], 2)
                self.assertEqual(albums["member_rank_types"]["integer"], 2)
                self.assertEqual(albums["ZCUSTOMSORTKEY"]["0"], 1)
                self.assertEqual(albums["ZCUSTOMSORTKEY"]["1"], 1)
                self.assertEqual(albums["ZCUSTOMSORTKEY"]["5"], 0)
                self.assertEqual(albums["ui_order"], "unproven")
                self.assertEqual(report["collections"]["moment"]["visible_asset_link_rows"], 1)
                self.assertEqual(report["collections"]["memory"]["membership"], "unproven")
                encoded = json.dumps(report)
                for private in ("PRIVATE-", "11111111", "ABCD1234", "77777"):
                    self.assertNotIn(private, encoded)
                self.assertRaises(sqlite3.Error, db.execute, "DELETE FROM ZASSET")

    def test_ambiguous_and_views_fail_closed(self):
        with sqlite3.connect(":memory:") as db:
            fixture(db)
            db.executescript("ALTER TABLE ZDETECTEDFACE ADD COLUMN ZASSET INTEGER;"
                             "CREATE TABLE Z_26ASSETS(Z_26ALBUMS INTEGER,Z_3ASSETS INTEGER);"
                             "ALTER TABLE ZMOMENT RENAME TO OLD_MOMENT;"
                             "CREATE VIEW ZMOMENT AS SELECT * FROM OLD_MOMENT;")
            result = probe.inspect(db)
            self.assertEqual(result["people"]["face_relation"], "ambiguous_or_unsupported")
            self.assertNotIn("active_blank_same_person_visible_key_rows", result["people"])
            self.assertEqual(result["albums"]["membership_relation"], "ambiguous")
            self.assertNotIn("member_rank_present", result["albums"])
            self.assertEqual(result["collections"]["moment"]["status"], "missing")

    def test_snapshot_immutable_and_sidecars_refused(self):
        with tempfile.TemporaryDirectory() as temp:
            p = Path(temp, "synthetic.sqlite").resolve()
            db = sqlite3.connect(p)
            fixture(db)
            db.close()
            original = hashlib.sha256(p.read_bytes()).digest()
            report = probe.inspect_snapshot(p)
            self.assertEqual(report["people"]["face_relation"], "modern")
            self.assertEqual(hashlib.sha256(p.read_bytes()).digest(), original)
            sidecar = Path(str(p) + "-wal")
            sidecar.write_bytes(b"synthetic")
            self.assertRaises(probe.Unsupported, probe.inspect_snapshot, p)
            self.assertEqual(hashlib.sha256(p.read_bytes()).digest(), original)

    def test_empty_and_budget(self):
        with sqlite3.connect(":memory:") as db:
            self.assertEqual(probe.inspect(db)["people"]["status"], "missing")
        with sqlite3.connect(":memory:") as db:
            fixture(db)
            # Exceed a deliberately tiny deadline; never report UI eligibility.
            result = probe.inspect(db, seconds=0)
            self.assertEqual(result["native_ui_parity"], "unproven")
            self.assertNotIn("PRIVATE-", json.dumps(result))


if __name__ == "__main__":
    unittest.main(verbosity=2)
