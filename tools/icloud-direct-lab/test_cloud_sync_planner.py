import sqlite3,tempfile
from pathlib import Path
from contextlib import closing
from dataclasses import replace
from unittest import TestCase,main
from cloud_sync_planner import *
KEY=b"x"*32
A=Binding("phone-a","physical-archive-a","acct-opaque","personal","zone-a",1)
B=replace(A,device="phone-b",archive="physical-archive-b")
OTHER=replace(A,device="phone-c",archive="physical-archive-c",account="acct-other")
SHARED=replace(A,library="shared",zone="zone-shared")
REV=Revision("phone-snap","cloud-revision",True)
U1="11111111-1111-1111-1111-111111111111"
U2="22222222-2222-2222-2222-222222222222"
DIGEST="a"*64

def row(b=A,uid=U1,guid="CLOUD-record-A",role="original_still",state="never_saved_cloud",proof=True):
    extra={"verified_version":"v1","verified_size":100,"verified_sha":DIGEST} if state=="present_verified" else {}
    return PhoneRole(b,uid,guid,role,proof,state,**extra)
def remote(b=A,record="CLOUD-record-A",role="original_still",version="v1",original=True,master="master-shared"):
    return CloudRole(*b.scope,record,master,role,version,100,original)

class PlannerTests(TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.addCleanup(self.tmp.cleanup)
        self.path=Path(self.tmp.name)/"synthetic.sqlite";self.p=Planner(self.path,KEY);self.p.register(A);self.current_rows={};self.addCleanup(lambda:self.p.close())
    def reopen(self):
        self.p.close();self.p=Planner(self.path,KEY)
    def page(self,rows,resources,rev=REV,**kw):
        roster=list(dict.fromkeys(x.asset_record for x in resources))
        opts={"logical_records":roster,"cursor":0,"next_cursor":len(roster),"final":True};opts.update(kw)
        self.current_rows[rev]=rows
        return self.p.prepare_page(A,rev,rows,resources,**opts)
    def settle(self,t,sha256=DIGEST):
        self.p.settle(A,REV,Receipt(t,sha256,t.size,True),current_rows=self.current_rows[REV])
    def test_exact_mapping_and_roles_no_master_or_case_guess(self):
        rows=[row(),row(uid=U2,guid="cloud-record-B",proof=False)]
        self.p.start(A,REV,rows)
        wrong=[remote(record="cloud-record-a"),remote(record="master-shared"),remote(record="cloud-record-B")]
        self.assertEqual(self.page(rows,wrong),())
        state=self.p.commit_page(A,REV,current_rows=rows)
        self.assertFalse(state["complete"]);self.assertEqual(state["remaining"],2)
    def test_pending_page_replay_resume_and_commit_only_settled(self):
        rows=[row()]
        self.p.start(A,REV,rows)
        tickets=self.page(rows,[remote()])
        self.assertEqual(len(tickets),1)
        with self.assertRaises(Refused):self.p.commit_page(A,REV,current_rows=rows)
        self.reopen();self.assertEqual(self.p.start(A,REV,rows),0)
        self.assertEqual(self.page(rows,[remote()]),tickets)
        self.settle(tickets[0]);self.settle(tickets[0])
        self.reopen();self.assertEqual(self.page(rows,[remote()]),())
        self.assertEqual(self.p.commit_page(A,REV,current_rows=rows),{"cursor":1,"finished":True,"complete":True,"remaining":0})
    def test_revision_change_and_unknown_reset_no_stale_receipt(self):
        rows=[row()];self.p.start(A,REV,rows);old=self.page(rows,[remote()])[0]
        changed=replace(REV,cloud_revision="new")
        self.assertEqual(self.p.start(A,changed,rows),0)
        new=self.page(rows,[remote()],changed)[0]
        self.assertNotEqual(old.page,new.page)
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(old,DIGEST,100,True),current_rows=rows)
        unknown=Revision("phone-snap",None,False)
        self.p.start(A,unknown,rows);a=self.page(rows,[remote()],unknown)[0]
        self.reopen();self.p.start(A,unknown,rows);b=self.page(rows,[remote()],unknown)[0]
        self.assertNotEqual(a.page,b.page)
        with self.assertRaises(Refused):self.p.settle(A,unknown,Receipt(a,DIGEST,100,True),current_rows=rows)
    def test_two_phones_other_account_shared_and_unmatched(self):
        rows=[row(),row(B,U2,"CLOUD-record-B"),row(OTHER,U2,"CLOUD-other"),row(SHARED,U2,"CLOUD-shared")]
        self.p.start(A,REV,rows)
        with self.assertRaises(Refused):self.page(rows,[remote(OTHER)])
        with self.assertRaises(Refused):self.page(rows,[remote(SHARED)])
        tickets=self.page(rows,[remote(),remote(record="CLOUD-record-B"),remote(record="unmatched")])
        self.assertEqual(len(tickets),1)
    def test_existing_usb_wifi_and_partial_live_only_missing_motion(self):
        rows=[row(state="present_verified"),row(role="original_live_motion")]
        self.p.start(A,REV,rows)
        tickets=self.page(rows,[remote(),remote(role="original_live_motion")])
        self.assertEqual(len(tickets),1)
        self.settle(tickets[0]);self.assertTrue(self.p.commit_page(A,REV,current_rows=rows)["complete"])
    def test_duplicate_mapping_and_duplicate_remote_refuse(self):
        rows=[row(),row(uid=U2)]
        self.p.start(A,REV,rows)
        with self.assertRaises(Refused):self.page(rows,[remote(),remote()])
        self.assertEqual(self.page(rows,[remote()]),())
        self.assertEqual(self.p.commit_page(A,REV,current_rows=rows)["remaining"],2)
    def test_cross_role_split_uuid_and_cloud_guid_never_issue_ticket(self):
        cases=(
            # One local Live asset has two conflicting logical cloud IDs.
            [row(),row(guid="CLOUD-record-B",role="original_live_motion")],
            # One logical cloud asset would be split across local UUIDs.
            [row(),row(uid=U2,role="original_live_motion")],
            # An unproven conflicting observation must not be ignored.
            [row(),row(uid=U2,role="original_live_motion",proof=False)],
            # Duplicate still evidence blocks the entire Live asset, not just still.
            [row(),row(),row(role="original_live_motion")],
        )
        for idx,rows in enumerate(cases):
            with self.subTest(idx=idx):
                rev=replace(REV,cloud_revision=f"fixture-ambiguity-{idx}")
                self.p.start(A,rev,rows)
                self.assertEqual(self.page(rows,[remote(),remote(role="original_live_motion"),remote(record="CLOUD-record-B",role="original_live_motion")],rev),())
                self.assertFalse(self.p.commit_page(A,rev,current_rows=rows)["complete"])
    def test_cross_role_ambiguity_does_not_block_other_assets(self):
        rows=[row(),row(guid="CLOUD-record-B",role="original_live_motion"),row(uid=U2,guid="independent")]
        self.p.start(A,REV,rows)
        tickets=self.page(rows,[remote(),remote(record="CLOUD-record-B",role="original_live_motion"),remote(record="independent")])
        self.assertEqual(len(tickets),1)
        self.assertEqual(tickets[0].target,self.p.target(rows[2]))
        self.settle(tickets[0]);self.assertEqual(self.p.commit_page(A,REV,current_rows=rows)["remaining"],2)
    def test_no_restore_after_previous_receipt_or_removed(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0]
        self.settle(t);self.p.commit_page(A,REV,current_rows=rows)
        new=replace(REV,cloud_revision="next")
        self.p.start(A,new,rows)
        self.assertEqual(self.page(rows,[remote(version="v2")],new),())
        self.assertEqual(self.p.commit_page(A,new,current_rows=rows)["remaining"],1)
        r3=replace(REV,cloud_revision="removed")
        self.p.start(A,r3,[row(state="removed_or_unknown")])
        self.assertEqual(self.page([row(state="removed_or_unknown")],[remote()],r3),())
    def test_same_master_different_logical_assets_and_invalid_receipt(self):
        rows=[row(),row(uid=U2,guid="CLOUD-record-B")]
        self.p.start(A,REV,rows)
        ts=self.page(rows,[remote(),remote(record="CLOUD-record-B")])
        self.assertEqual(len(ts),2);self.assertNotEqual(ts[0].resource,ts[1].resource)
        for bad in (Receipt(ts[0],DIGEST,101,True),Receipt(ts[0],DIGEST,100,False),Receipt(ts[0],"bad",100,True)):
            with self.assertRaises(Refused):self.p.settle(A,REV,bad,current_rows=rows)
        self.settle(ts[0]);with_pending=self.page(rows,[remote(),remote(record="CLOUD-record-B")])
        self.assertEqual(len(with_pending),1)
        with self.assertRaises(Refused):self.p.commit_page(A,REV,current_rows=rows)
    def test_history_survives_epoch_rebind_but_not_other_archive(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0]
        self.settle(t);self.p.commit_page(A,REV,current_rows=rows);self.p.cancel(A)
        b=replace(A,epoch=2);self.p.register(b);self.p.start(b,REV,[row(b)])
        self.assertEqual(self.p.prepare_page(b,REV,[row(b)],[remote(b)],logical_records=["CLOUD-record-A"],cursor=0,next_cursor=1,final=True),())
        self.assertFalse(self.p.commit_page(b,REV,current_rows=[row(b)])["complete"])
        c=replace(b,archive="new-physical-archive")
        with self.assertRaises(Refused):self.p.register(c)
        with self.assertRaises(Refused):self.p.start(c,REV,[row(c)])
    def test_cancel_epoch_rebind_no_stale_settle(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0];self.p.cancel(A)
        with self.assertRaises(Refused):self.p.start(A,REV,rows)
        with self.assertRaises(Refused):self.settle(t)
        b=replace(A,epoch=2)
        self.p.register(b)
        self.assertEqual(self.p.start(b,REV,[row(b)]),0)
        self.reopen()
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(t,DIGEST,100,True),current_rows=rows)
    def test_remote_variant_rejected_and_no_raw_ids_on_disk(self):
        rows=[row()];self.p.start(A,REV,rows)
        self.assertEqual(self.page(rows,[remote(original=False)]),())
        self.assertFalse(self.p.commit_page(A,REV,current_rows=rows)["complete"])
        self.p.close();data=self.path.read_bytes()
        for s in (A.device,A.archive,A.account,A.library,A.zone,U1,"CLOUD-record-A","cloud-revision"):
            self.assertNotIn(s.encode(),data)
        self.p=Planner(self.path,KEY)
    def test_cursor_counts_logical_roster_not_master_or_live_roles(self):
        rows=[row(role="original_live_motion"),row()]
        self.p.start(A,REV,rows)
        a,b=remote(),remote(role="original_live_motion")
        with self.assertRaises(Refused):self.page(rows,[a,b],next_cursor=2)
        with self.assertRaises(Refused):self.page(rows,[a,b],logical_records=["other"])
        # Unsupported/no-master logical record still advances rank, not falsely counted as saved.
        ts=self.page(rows,[a,b],logical_records=[a.asset_record,"unmatched-master"],next_cursor=2)
        self.assertEqual(len(ts),2)
        for t in ts:self.settle(t)
        self.assertEqual(self.p.commit_page(A,REV,current_rows=rows)["cursor"],2)

    def test_durable_partial_exact_stage_restart_and_revision(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0]
        self.p.save_partial(A,REV,t,stage_identity="stage-physical",bytes_done=40,prefix_sha=DIGEST,stage_fsynced=True,current_rows=rows)
        self.reopen();self.p.start(A,REV,rows);self.assertEqual(self.page(rows,[remote()]),(t,))
        saved=self.p.load_partial(A,REV,t,stage_identity="stage-physical",current_rows=rows)
        self.assertEqual(saved.bytes_done,40)
        self.assertIsNone(self.p.load_partial(A,REV,t,stage_identity="other-stage",current_rows=rows))
        self.assertEqual(resume_offset(saved,saved,local_prefix_sha=DIGEST,remote_prefix_sha=DIGEST,remote_prefix_verified=True),40)
        with self.assertRaises(Refused):
            self.p.save_partial(A,REV,t,stage_identity="stage-physical",bytes_done=20,prefix_sha=DIGEST,stage_fsynced=True,current_rows=rows)
        with self.assertRaises(Refused):
            self.p.save_partial(A,REV,t,stage_identity="stage-physical",bytes_done=40,prefix_sha="b"*64,stage_fsynced=True,current_rows=rows)
        new=replace(REV,cloud_revision="changed")
        self.p.start(A,new,rows);new_t=self.page(rows,[remote()],new)[0]
        self.assertIsNone(self.p.load_partial(A,new,new_t,stage_identity="stage-physical",current_rows=rows))
        with self.assertRaises(Refused):self.p.load_partial(A,REV,t,stage_identity="stage-physical",current_rows=rows)

    def test_registered_two_accounts_same_guid_distinct_archive_and_receipts_never_cross(self):
        b=replace(B,account="acct-b")
        self.p.register(b)
        self.p.start(A,REV,[row(A)])
        self.p.start(b,REV,[row(b)])
        a=self.page([row(A)],[remote(A)])[0]
        bt=self.p.prepare_page(b,REV,[row(b)],[remote(b)],logical_records=["CLOUD-record-A"],cursor=0,next_cursor=1,final=True)[0]
        self.assertNotEqual(a.scope,bt.scope)
        with self.assertRaises(Refused):self.p.settle(b,REV,Receipt(a,DIGEST,100,True),current_rows=[row(b)])
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(bt,DIGEST,100,True),current_rows=[row(A)])
        self.reopen()
        self.p.settle(A,REV,Receipt(a,DIGEST,100,True),current_rows=[row(A)])
        self.p.settle(b,REV,Receipt(bt,"b"*64,100,True),current_rows=[row(b)])
        self.assertTrue(self.p.commit_page(A,REV,current_rows=[row(A)])["complete"])
        self.assertTrue(self.p.commit_page(b,REV,current_rows=[row(b)])["complete"])
    def test_persistent_reservation_rejects_all_identity_reassignment_and_implicit_epoch(self):
        other_archive=replace(A,archive="other-archive")
        other_account=replace(A,account="other-account",epoch=2)
        other_scope=replace(A,library="shared",zone="other-zone",epoch=2)
        competing=replace(B,archive=A.archive,account="other-account")
        newer=replace(A,epoch=2)
        for b in (other_archive,other_account,other_scope,competing,newer):
            with self.assertRaises(Refused):self.p.start(b,REV,[row(b)])
            with self.assertRaises(Refused):self.p.register(b)
        self.p.cancel(A);self.reopen()
        for b in (other_archive,other_account,other_scope,competing,A):
            with self.assertRaises(Refused):self.p.register(b)
        self.p.register(newer);self.reopen()
        with self.assertRaises(Refused):self.p.cancel(A)
        with self.assertRaises(Refused):self.p.start(A,REV,[row(A)])
        self.p.register(newer)
        self.assertEqual(self.p.start(newer,REV,[row(newer)]),0)
    def test_changed_mapping_same_revision_invalidates_old_receipt_even_after_restart(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0]
        changed=[row(guid="CLOUD-record-B")]
        with self.assertRaises(Refused):self.p.start(A,REV,changed)
        self.reopen()
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(t,DIGEST,100,True),current_rows=rows)
        with self.assertRaises(Refused):self.page(changed,[remote(record="CLOUD-record-B")])
        fresh=replace(REV,phone_snapshot="new-phone-snap")
        self.p.start(A,fresh,changed)
        self.assertEqual(len(self.page(changed,[remote(record="CLOUD-record-B")],fresh)),1)
        with self.assertRaises(Refused):self.p.start(A,REV,rows)
    def test_direct_prepare_changed_mapping_without_start_never_issues_ticket(self):
        rows=[row()];self.p.start(A,REV,rows)
        changed=[row(guid="CLOUD-record-B")]
        with self.assertRaises(Refused):self.page(changed,[remote(record="CLOUD-record-B")])
        with self.assertRaises(Refused):self.page(rows,[remote()])
    def test_removed_snapshot_refuses_pending_replay_partial_and_receipt(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0]
        removed=[row(state="removed_or_unknown")]
        with self.assertRaises(Refused):self.page(removed,[remote()])
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(t,DIGEST,100,True),current_rows=rows)
        with self.assertRaises(Refused):self.p.load_partial(A,REV,t,stage_identity="stage",current_rows=rows)
        with self.assertRaises(Refused):self.p.commit_page(A,REV,current_rows=rows)
    def test_direct_receipt_with_removed_evidence_invalidates_without_page_replay(self):
        rows=[row()];self.p.start(A,REV,rows);t=self.page(rows,[remote()])[0]
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(t,DIGEST,100,True),current_rows=[row(state="removed_or_unknown")])
        with self.assertRaises(Refused):self.p.settle(A,REV,Receipt(t,DIGEST,100,True),current_rows=rows)
    def test_snapshot_commitment_order_independent_but_multiplicity_and_state_exact(self):
        rows=[row(),row(uid=U2,guid="CLOUD-record-B")]
        self.p.start(A,REV,rows)
        self.assertEqual(self.p.start(A,REV,list(reversed(rows))),0)
        with self.assertRaises(Refused):self.p.start(A,REV,rows+[rows[0]])
    def test_manifest_key_mismatch_and_nonempty_legacy_refuse(self):
        self.reopen()
        with self.assertRaises(Refused):Planner(self.path,b"z"*32)
        legacy=Path(self.tmp.name)/"legacy.sqlite"
        with closing(sqlite3.connect(legacy)) as db, db:
            db.execute("CREATE TABLE scan(scope TEXT)")
            db.execute("INSERT INTO scan VALUES('opaque-old-scope')")
        before=legacy.read_bytes()
        with self.assertRaises(Refused):Planner(legacy,KEY)
        self.assertEqual(legacy.read_bytes(),before)
        broken=Path(self.tmp.name)/"broken.sqlite"
        p=Planner(broken,KEY);p.register(A);p.close()
        with closing(sqlite3.connect(broken)) as db, db:db.execute("DROP TABLE grants")
        with self.assertRaises(Refused):Planner(broken,KEY)
    def test_exact_overlap_aggregate_no_master_case_or_other_phone(self):
        got=overlap_aggregate(A,[(A,U1,"opaque-X"),(A,U2,"opaque-Y"),(B,U1,"other"),(A,"33333333-3333-3333-3333-333333333333","ambiguous"),(A,"44444444-4444-4444-4444-444444444444","ambiguous")],
                [(A.scope,"opaque-X"),(A.scope,"OPAQUE-Y"),(A.scope,"ambiguous"),(OTHER.scope,"opaque-Y")])
        self.assertEqual(got,{"local_unique_keys":3,"cloud_unique_keys":3,"exact_unique_overlap":1,
                              "ambiguous_local_keys":1,"local_without_unique_overlap":2})
    def test_overlap_same_phone_uuid_two_cloud_ids_is_ambiguous(self):
        got=overlap_aggregate(A,[(A,U1,"one"),(A,U1,"two")],[(A.scope,"one"),(A.scope,"two")])
        self.assertEqual(got["exact_unique_overlap"],0)
        self.assertEqual(got["ambiguous_local_keys"],2)
    def test_resume_requires_exact_full_prefix_proof(self):
        p=Partial("scope","res","version","revision","physical-stage",100,40,DIGEST)
        self.assertEqual(resume_offset(p,p,local_prefix_sha=DIGEST,remote_prefix_sha=DIGEST,remote_prefix_verified=True),40)
        for changed in (replace(p,scope="other"),replace(p,stage_identity="other"),replace(p,version="other"),
                        replace(p,bytes_done=39),replace(p,expected_size=101)):
            self.assertIsNone(resume_offset(p,changed,local_prefix_sha=DIGEST,remote_prefix_sha=DIGEST,remote_prefix_verified=True))
        self.assertIsNone(resume_offset(p,p,local_prefix_sha=DIGEST,remote_prefix_sha="b"*64,remote_prefix_verified=True))
        self.assertIsNone(resume_offset(p,p,local_prefix_sha=DIGEST,remote_prefix_sha=DIGEST,remote_prefix_verified=False))
        self.assertFalse(LIVE_CLOUD_SYNC)
if __name__=="__main__":main()
