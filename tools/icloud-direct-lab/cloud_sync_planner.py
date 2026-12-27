"""Offline-only cloud reconciliation POC. No phone/cloud/media access."""
from dataclasses import dataclass,field
from contextlib import contextmanager
import hashlib,hmac,json,re,sqlite3,uuid

LIVE_CLOUD_SYNC=False
ROLES=frozenset(("original_still","original_video","original_live_motion"))
MAX_PAGE=512
MAX_ROWS=100_000
MAX_RESOURCE=32*1024**3

class Refused(Exception):pass

def opaque(v):
    if not isinstance(v,str) or not 1<=len(v)<=512 or any(ord(c)<32 or ord(c)==127 for c in v):
        raise Refused("invalid opaque identity")
    return v

def sha(v):
    return isinstance(v,str) and re.fullmatch(r"[0-9a-f]{64}",v) is not None

def local_uuid(v):
    if not isinstance(v,str):raise Refused("invalid local UUID")
    try:parsed=uuid.UUID(v)
    except ValueError:raise Refused("invalid local UUID") from None
    if parsed.int==0 or len(v)!=36 or str(parsed)!=v.lower():raise Refused("invalid local UUID")
    return v.lower() # local UUID only; cloud identifiers remain exact case-sensitive

@dataclass(frozen=True)
class Binding:
    device: str=field(repr=False)
    archive: str=field(repr=False) # physical archive identity, not path
    account: str=field(repr=False) # verified opaque account identity, not email
    library: str=field(repr=False) # explicit Personal/Shared library identity
    zone: str=field(repr=False)
    epoch: int
    def validate(self):
        for v in (self.device,self.archive,self.account,self.library,self.zone):opaque(v)
        if type(self.epoch) is not int or not 0<=self.epoch<=2**63-1:raise Refused("invalid binding epoch")
    @property
    def scope(self):return self.account,self.library,self.zone

@dataclass(frozen=True)
class PhoneRole:
    binding: Binding=field(repr=False)
    phone_uuid: str=field(repr=False)
    cloud_guid: str|None=field(repr=False)
    role: str
    mapping_proven: bool
    state: str # never_saved_cloud | present_verified | removed_or_unknown
    verified_version: str|None=field(default=None,repr=False)
    verified_size: int|None=None
    verified_sha: str|None=field(default=None,repr=False)

    def validate(self):
        self.binding.validate();local_uuid(self.phone_uuid)
        if self.cloud_guid is not None:opaque(self.cloud_guid)
        if type(self.mapping_proven) is not bool or self.role not in ROLES or self.state not in {"never_saved_cloud","present_verified","removed_or_unknown"}:
            raise Refused("invalid phone role")
        if self.state=="present_verified" and not (
                self.verified_version and type(self.verified_size) is int and 0<self.verified_size<=MAX_RESOURCE and sha(self.verified_sha)):
            raise Refused("local verification evidence incomplete")
        if self.state=="present_verified":opaque(self.verified_version)
        elif any(x is not None for x in (self.verified_version,self.verified_size,self.verified_sha)):
            raise Refused("unexpected local verification evidence")

@dataclass(frozen=True)
class CloudRole:
    account: str=field(repr=False)
    library: str=field(repr=False)
    zone: str=field(repr=False)
    asset_record: str=field(repr=False)
    master_record: str=field(repr=False)
    role: str
    version: str=field(repr=False) # exact opaque resource generation; not integrity hash
    size: int
    original: bool
    def validate(self):
        for v in (self.account,self.library,self.zone,self.asset_record,self.master_record,self.version):opaque(v)
        if type(self.original) is not bool or self.role not in ROLES or type(self.size) is not int or not 0<self.size<=MAX_RESOURCE:
            raise Refused("invalid resource role or size")
    @property
    def scope(self):return self.account,self.library,self.zone

@dataclass(frozen=True)
class Revision:
    phone_snapshot: str=field(repr=False)
    cloud_revision: str|None=field(repr=False)
    stable_cloud_proven: bool=False
    def validate(self):
        if type(self.stable_cloud_proven) is not bool:raise Refused("invalid revision proof")
        opaque(self.phone_snapshot)
        if self.cloud_revision is not None:opaque(self.cloud_revision)
        if self.stable_cloud_proven and not self.cloud_revision:raise Refused("missing stable revision")

@dataclass(frozen=True)
class Ticket:
    scope: str=field(repr=False)
    revision: str=field(repr=False)
    page: str=field(repr=False)
    target: str=field(repr=False)
    resource: str=field(repr=False)
    version: str=field(repr=False)
    size: int

@dataclass(frozen=True)
class Receipt:
    ticket: Ticket=field(repr=False)
    sha256: str=field(repr=False)
    size: int
    verified_publication: bool # external Store/held-file proof required, synthetic only

class Planner:
    """SQLite manifest stores only keyed local technical scope/identities.
    Production uses protected local metadata and stable DPAPI-held key; POC
    receives test key, never creates account/credential store or opens real DB.
    """
    def __init__(self,path,key):
        if not isinstance(key,bytes) or len(key)!=32:raise Refused("invalid key")
        self._key=key
        self.db=sqlite3.connect(path,isolation_level=None)
        # Old manifests only had scopes, not persistent grant/ownership. Their
        # opaque identifiers cannot safely be reverse-mapped to a native
        # binding. Never silently migrate any existing nonempty history.
        try:
            tables={r[0] for r in self.db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            if "manifest_identity" in tables:
                required={"manifest_identity","grants","retired_revisions","scan","targets","jobs","observations","partials","history"}
                if not required<=tables:raise Refused("manifest ownership schema incomplete")
                saved=self.db.execute("SELECT key_check FROM manifest_identity WHERE singleton=1").fetchone()
                if saved!=(self.mac("manifest-key-v1"),):raise Refused("manifest identity mismatch")
                columns={r[1] for r in self.db.execute("PRAGMA table_info(scan)")}
                if not {"commitment","invalidated"}<=columns:raise Refused("manifest commitment schema incomplete")
            elif any(name in tables and self.db.execute(f"SELECT 1 FROM {name} LIMIT 1").fetchone()
                     for name in ("grants","retired_revisions","scan","targets","jobs","observations","partials","history")):
                raise Refused("legacy manifest requires explicit verified migration")
        except BaseException:
            self.db.close();raise
        self.db.executescript("""
        PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS manifest_identity(singleton INTEGER PRIMARY KEY CHECK(singleton=1),key_check TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS grants(device TEXT PRIMARY KEY,archive TEXT NOT NULL UNIQUE,
          account TEXT NOT NULL,library TEXT NOT NULL,zone TEXT NOT NULL,
          epoch INTEGER NOT NULL CHECK(epoch>=0),scope TEXT NOT NULL UNIQUE,active INTEGER NOT NULL CHECK(active IN(0,1)));
        CREATE TABLE IF NOT EXISTS retired_revisions(scope TEXT NOT NULL,revision TEXT NOT NULL,PRIMARY KEY(scope,revision));
        CREATE TABLE IF NOT EXISTS scan(scope TEXT PRIMARY KEY,revision TEXT NOT NULL,
          stable INTEGER NOT NULL,generation INTEGER NOT NULL DEFAULT 1,cursor INTEGER NOT NULL DEFAULT 0,page TEXT,next_cursor INTEGER,
          final_page INTEGER NOT NULL DEFAULT 0,active INTEGER NOT NULL DEFAULT 1,
          finished INTEGER NOT NULL DEFAULT 0,complete INTEGER NOT NULL DEFAULT 0,
          commitment TEXT NOT NULL,invalidated INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS targets(scope TEXT,target TEXT,settled INTEGER NOT NULL DEFAULT 0,
          PRIMARY KEY(scope,target));
        CREATE TABLE IF NOT EXISTS jobs(scope TEXT,page TEXT,resource TEXT,target TEXT,
          version TEXT,size INTEGER,state TEXT,sha TEXT,
          PRIMARY KEY(scope,page,resource));
        CREATE TABLE IF NOT EXISTS observations(scope TEXT,target TEXT,resource TEXT,version TEXT,
          size INTEGER,sha TEXT,PRIMARY KEY(scope,target,resource,version));
        CREATE TABLE IF NOT EXISTS partials(scope TEXT,page TEXT,resource TEXT,revision TEXT,
          version TEXT,stage TEXT,size INTEGER,done INTEGER,prefix TEXT,
          PRIMARY KEY(scope,page,resource));
        CREATE TABLE IF NOT EXISTS history(history_scope TEXT,target TEXT,PRIMARY KEY(history_scope,target));
        """)
        # Empty legacy POC files may be initialized, never nonempty ones.
        with self.tx():
            columns={r[1] for r in self.db.execute("PRAGMA table_info(scan)")}
            if "commitment" not in columns:
                self.db.execute("ALTER TABLE scan ADD COLUMN commitment TEXT NOT NULL DEFAULT ''")
            if "invalidated" not in columns:
                self.db.execute("ALTER TABLE scan ADD COLUMN invalidated INTEGER NOT NULL DEFAULT 0")
            self.db.execute("INSERT OR IGNORE INTO manifest_identity VALUES(1,?)",(self.mac("manifest-key-v1"),))
            if self.db.execute("SELECT key_check FROM manifest_identity WHERE singleton=1").fetchone()!=(self.mac("manifest-key-v1"),):
                raise Refused("manifest identity mismatch")
    def close(self):self.db.close()
    def mac(self,*values):
        return hmac.new(self._key,json.dumps(values,ensure_ascii=False,separators=(",",":")).encode("utf8"),hashlib.sha256).hexdigest()
    def scope(self,b):
        b.validate();return self.mac("scope",b.device,b.archive,b.account,b.library,b.zone,b.epoch)
    def history_scope(self,b):
        b.validate();return self.mac("history",b.device,b.archive)
    def revision(self,r):
        r.validate();return self.mac("rev",r.phone_snapshot,r.cloud_revision,r.stable_cloud_proven)
    def target(self,row):return self.mac("target",local_uuid(row.phone_uuid),row.role)
    def _grant_values(self,b):
        b.validate()
        return (self.mac("device",b.device),self.mac("archive",b.archive),
                self.mac("account",b.account),self.mac("library",b.library),
                self.mac("zone",b.zone),b.epoch,self.scope(b))
    def register(self,b):
        """Explicit synthetic grant enrollment only; future native caller must
        prove Registry/ArchiveGuard/account ownership before calling. Reservations
        survive cancellation. No archive/account reassignment in this POC."""
        values=self._grant_values(b)
        with self.tx():
            existing=self.db.execute("SELECT archive,account,library,zone,epoch,scope,active FROM grants WHERE device=?",(values[0],)).fetchone()
            if existing:
                if existing[:4]!=values[1:5]:raise Refused("registered binding identity cannot be changed")
                if existing[4]==b.epoch:
                    if existing[5]!=values[6] or not existing[6]:raise Refused("binding epoch cancelled")
                    return
                if existing[6] or b.epoch<=existing[4]:raise Refused("explicit cancellation and newer epoch required")
                self.db.execute("UPDATE grants SET epoch=?,scope=?,active=1 WHERE device=?",(b.epoch,values[6],values[0]))
            else:
                if self.db.execute("SELECT 1 FROM grants WHERE archive=?",(values[1],)).fetchone():
                    raise Refused("archive reserved for another device")
                self.db.execute("INSERT INTO grants VALUES(?,?,?,?,?,?,?,1)",values)
    def _require_grant(self,b,*,active=True):
        values=self._grant_values(b)
        row=self.db.execute("SELECT archive,account,library,zone,epoch,scope,active FROM grants WHERE device=?",(values[0],)).fetchone()
        if not row or row[:6]!=values[1:] or (active and row[6]!=1):
            raise Refused("unregistered, stale or cancelled binding")
        return values[6]
    def _snapshot(self,b,rows):
        # Order-independent commitment includes multiplicity and every relevant
        # local role, mapping and eligibility observation, never raw persisted.
        members=[];targets=set();n=0
        for row in rows:
            n+=1
            if n>MAX_ROWS:raise Refused("phone snapshot budget")
            row.validate()
            if row.binding!=b:continue
            members.append(row)
            if row.state=="never_saved_cloud":targets.add(self.target(row))
        hashes=sorted(self.mac("snapshot-row-v1",local_uuid(row.phone_uuid),row.cloud_guid,row.role,row.mapping_proven,
            row.state,row.verified_version,row.verified_size,row.verified_sha) for row in members)
        return self.mac("snapshot-v1",self.scope(b),hashes),targets,members
    def _mark_invalidated(self,scope,rev,commitment):
        # Caller transaction commits the invalidation before reporting refusal.
        row=self.db.execute("SELECT commitment,invalidated FROM scan WHERE scope=? AND revision=?",(scope,rev)).fetchone()
        if not row:raise Refused("stale or inactive scan")
        if row[1]:return False
        if row[0]!=commitment:
            self.db.execute("UPDATE scan SET invalidated=1 WHERE scope=? AND revision=?",(scope,rev))
            return False
        return True
    def _check_current_snapshot(self,b,r,rows):
        # This separate committed transaction makes a known state/mapping
        # mismatch terminal for this revision even when the caller refuses it.
        rev=self.revision(r);commitment,_,members=self._snapshot(b,rows)
        with self.tx():
            scope=self._require_grant(b)
            same=self._mark_invalidated(scope,rev,commitment)
        if not same:raise Refused("snapshot evidence changed; fresh revision required")
        return scope,rev,members,commitment
    @contextmanager
    def tx(self):
        self.db.execute("BEGIN IMMEDIATE")
        try:yield
        except BaseException:self.db.execute("ROLLBACK");raise
        else:self.db.execute("COMMIT")
    def start(self,b,r,rows,*,force_full=False):
        rev=self.revision(r);commitment,targets,_=self._snapshot(b,rows)
        invalid=False
        with self.tx():
            scope=self._require_grant(b)
            if self.db.execute("SELECT 1 FROM retired_revisions WHERE scope=? AND revision=?",(scope,rev)).fetchone():
                raise Refused("retired revision")
            old=self.db.execute("SELECT revision,stable,cursor,active,commitment,invalidated FROM scan WHERE scope=?",(scope,)).fetchone()
            if old and not old[3]:raise Refused("binding epoch cancelled")
            if old and old[0]==rev:
                if old[4]!=commitment or old[5]:
                    self.db.execute("UPDATE scan SET invalidated=1 WHERE scope=?",(scope,))
                    invalid=True
                elif old[1] and r.stable_cloud_proven and not force_full:return old[2]
            if not invalid:
                if old and old[0]!=rev:
                    self.db.execute("INSERT OR IGNORE INTO retired_revisions VALUES(?,?)",(scope,old[0]))
                self.db.execute("INSERT INTO scan(scope,revision,stable,commitment) VALUES(?,?,?,?) ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision,stable=excluded.stable,commitment=excluded.commitment,generation=scan.generation+1,cursor=0,page=NULL,next_cursor=NULL,final_page=0,finished=0,complete=0,invalidated=0",
                                (scope,rev,int(r.stable_cloud_proven),commitment))
                self.db.execute("DELETE FROM targets WHERE scope=?",(scope,))
                self.db.executemany("INSERT INTO targets(scope,target) VALUES(?,?)",((scope,t) for t in targets))
        if invalid:raise Refused("snapshot evidence changed; fresh revision required")
        return 0
    def _state(self,scope,rev):
        row=self.db.execute("SELECT cursor,page,next_cursor,final_page,active,finished,generation FROM scan WHERE scope=? AND revision=? AND invalidated=0",(scope,rev)).fetchone()
        if not row or not row[4] or row[5]:raise Refused("stale or inactive scan")
        return row
    def prepare_page(self,b,r,rows,resources,*,logical_records,cursor,next_cursor,final=False):
        scope,rev,members,commitment=self._check_current_snapshot(b,r,rows)
        if type(cursor) is not int or type(next_cursor) is not int or cursor<0 or next_cursor<cursor or (next_cursor==cursor and not final):
            raise Refused("invalid cursor")
        # Rank cursor counts logical CPLAsset records, not master or resource count.
        roster=[];roster_set=set()
        for record in logical_records:
            opaque(record)
            if len(roster)>=MAX_PAGE or record in roster_set:raise Refused("logical roster ambiguous")
            roster.append(record);roster_set.add(record)
        if next_cursor!=cursor+len(roster):raise Refused("cursor does not match logical roster")
        # Asset identity is shared by all of its roles (especially Live still
        # and motion). A contradictory unproven observation is also evidence
        # of ambiguity; it must never let another role acquire the asset.
        uid_guids={};guid_uids={};role_seen=set();ambiguous_uids=set()
        for row in members:
            uid=local_uuid(row.phone_uuid)
            role_key=(uid,row.role)
            if role_key in role_seen:ambiguous_uids.add(uid)
            role_seen.add(role_key)
            if row.cloud_guid is not None:
                uid_guids.setdefault(uid,set()).add(row.cloud_guid)
                guid_uids.setdefault(row.cloud_guid,set()).add(uid)
        ambiguous_uids.update(uid for uid,guids in uid_guids.items() if len(guids)!=1)
        for uids in guid_uids.values():
            if len(uids)!=1:ambiguous_uids.update(uids)
        mapping={}
        for row in members:
            if (local_uuid(row.phone_uuid) not in ambiguous_uids and
                    row.mapping_proven is True and row.cloud_guid is not None):
                mapping[(row.cloud_guid,row.role)]=row
        page_items=[];seen=set()
        for res in resources:
            if len(page_items)>=MAX_PAGE:raise Refused("page budget")
            res.validate()
            if res.scope!=b.scope:raise Refused("cross-library page")
            if res.asset_record not in roster_set:raise Refused("resource outside logical roster")
            key=(res.asset_record,res.role)
            if key in seen:raise Refused("duplicate cloud logical resource")
            seen.add(key)
            page_items.append(res)
        # Exact logical asset, role, master, version, size, original and ordinal.
        with self.tx():
            if self._require_grant(b)!=scope:raise Refused("stale binding")
            st=self._state(scope,rev)
            page=self.mac("page",rev,st[6],cursor,next_cursor,final,roster,
                [(x.asset_record,x.master_record,x.role,x.version,x.size,x.original) for x in page_items])
            if st[0]!=cursor:raise Refused("cursor stale")
            if st[1] is not None:
                if st[1]!=page:raise Refused("pending page changed")
                return self._tickets(scope,rev,page)
            for x in page_items:
                row=mapping.get((x.asset_record,x.role))
                if row is None:continue # account asset outside any proven phone role
                target=self.target(row)
                if x.original is not True:continue # remains unresolved if target
                resource=self.mac("resource",x.asset_record,x.master_record,x.role)
                version=self.mac("version",x.version)
                if row.state=="present_verified":
                    if row.verified_version==x.version and row.verified_size==x.size:
                        # Existing verified local resource is enough only with exact source version.
                        self.db.execute("UPDATE targets SET settled=1 WHERE scope=? AND target=?",(scope,target))
                    continue
                if row.state!="never_saved_cloud":continue # never restore old removed automatically
                # If previously saved in journal but catalog now says never saved, require revalidation.
                if self.db.execute("SELECT 1 FROM history WHERE history_scope=? AND target=? LIMIT 1",(self.history_scope(b),target)).fetchone():
                    continue
                expected=self.db.execute("SELECT 1 FROM targets WHERE scope=? AND target=? AND settled=0",(scope,target)).fetchone()
                if not expected:continue
                self.db.execute("INSERT INTO jobs VALUES(?,?,?,?,?,?,?,NULL)",(scope,page,resource,target,version,x.size,"pending"))
            self.db.execute("UPDATE scan SET page=?,next_cursor=?,final_page=? WHERE scope=?",(page,next_cursor,int(final),scope))
            return self._tickets(scope,rev,page)
    def _tickets(self,scope,rev,page):
        return tuple(Ticket(scope,rev,page,t,r,v,s) for r,t,v,s in self.db.execute(
            "SELECT resource,target,version,size FROM jobs WHERE scope=? AND page=? AND state='pending' ORDER BY resource",(scope,page)))
    def settle(self,b,r,receipt,*,current_rows):
        scope,rev,_,_=self._check_current_snapshot(b,r,current_rows);t=receipt.ticket
        if t.scope!=scope or t.revision!=rev or receipt.verified_publication is not True or type(receipt.size) is not int or receipt.size!=t.size or not sha(receipt.sha256):
            raise Refused("invalid publication receipt")
        with self.tx():
            if self._require_grant(b)!=scope:raise Refused("stale binding")
            st=self._state(scope,rev)
            if st[1]!=t.page:raise Refused("receipt page stale")
            row=self.db.execute("SELECT target,version,size,state,sha FROM jobs WHERE scope=? AND page=? AND resource=?",(scope,t.page,t.resource)).fetchone()
            if not row or row[:3]!=(t.target,t.version,t.size):raise Refused("receipt resource mismatch")
            if row[3]=="verified":
                if row[4]!=receipt.sha256:raise Refused("receipt digest mismatch")
                return # idempotent
            if row[3]!="pending":raise Refused("receipt state stale")
            self.db.execute("UPDATE jobs SET state='verified',sha=? WHERE scope=? AND page=? AND resource=?",(receipt.sha256,scope,t.page,t.resource))
            self.db.execute("INSERT INTO observations VALUES(?,?,?,?,?,?)",(scope,t.target,t.resource,t.version,t.size,receipt.sha256))
            self.db.execute("INSERT OR IGNORE INTO history VALUES(?,?)",(self.history_scope(b),t.target))
            self.db.execute("UPDATE targets SET settled=1 WHERE scope=? AND target=?",(scope,t.target))
            self.db.execute("DELETE FROM partials WHERE scope=? AND page=? AND resource=?",(scope,t.page,t.resource))
    def save_partial(self,b,r,t,*,stage_identity,bytes_done,prefix_sha,stage_fsynced,current_rows):
        # Future caller supplies actual held-stage physical identity and durable
        # flush+prefix evidence, never an arbitrary user path. Model only.
        scope,rev,_,_=self._check_current_snapshot(b,r,current_rows)
        if (t.scope,t.revision)!=(scope,rev) or stage_fsynced is not True or type(bytes_done) is not int or not sha(prefix_sha) or not 0<bytes_done<t.size:
            raise Refused("invalid partial checkpoint")
        stage=self.mac("stage",opaque(stage_identity))
        with self.tx():
            if self._require_grant(b)!=scope:raise Refused("stale binding")
            st=self._state(scope,rev)
            if st[1]!=t.page:raise Refused("partial page stale")
            row=self.db.execute("SELECT target,version,size,state FROM jobs WHERE scope=? AND page=? AND resource=?",
                                (scope,t.page,t.resource)).fetchone()
            if row!=(t.target,t.version,t.size,"pending"):raise Refused("partial resource stale")
            prior=self.db.execute("SELECT stage,done,prefix FROM partials WHERE scope=? AND page=? AND resource=?",
                                  (scope,t.page,t.resource)).fetchone()
            if prior and (prior[0]!=stage or prior[1]>bytes_done or (prior[1]==bytes_done and prior[2]!=prefix_sha)):
                raise Refused("partial identity or offset changed")
            self.db.execute("INSERT INTO partials VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(scope,page,resource) DO UPDATE SET done=excluded.done,prefix=excluded.prefix",
                            (scope,t.page,t.resource,rev,t.version,stage,t.size,bytes_done,prefix_sha))
    def load_partial(self,b,r,t,*,stage_identity,current_rows):
        scope,rev,_,_=self._check_current_snapshot(b,r,current_rows)
        if (t.scope,t.revision)!=(scope,rev):raise Refused("partial revision stale")
        with self.tx():
            if self._require_grant(b)!=scope:raise Refused("stale binding")
            st=self._state(scope,rev)
            if st[1]!=t.page:raise Refused("partial page stale")
            row=self.db.execute("SELECT revision,version,stage,size,done,prefix FROM partials WHERE scope=? AND page=? AND resource=?",
                                (scope,t.page,t.resource)).fetchone()
            expected=(rev,t.version,self.mac("stage",opaque(stage_identity)),t.size)
            if not row or row[:4]!=expected:return None
            return Partial(scope,t.resource,t.version,rev,row[2],t.size,row[4],row[5])
    def commit_page(self,b,r,*,current_rows):
        scope,rev,_,_=self._check_current_snapshot(b,r,current_rows)
        with self.tx():
            if self._require_grant(b)!=scope:raise Refused("stale binding")
            st=self._state(scope,rev)
            if st[1] is None:raise Refused("no pending page")
            if self.db.execute("SELECT 1 FROM jobs WHERE scope=? AND page=? AND state='pending' LIMIT 1",(scope,st[1])).fetchone():
                raise Refused("page still pending")
            remaining=self.db.execute("SELECT count(*) FROM targets WHERE scope=? AND settled=0",(scope,)).fetchone()[0]
            self.db.execute("UPDATE scan SET cursor=?,page=NULL,next_cursor=NULL,final_page=0,finished=?,complete=? WHERE scope=?",
                            (st[2],st[3],int(bool(st[3]) and remaining==0),scope))
            return {"cursor":st[2],"finished":bool(st[3]),"complete":bool(st[3]) and remaining==0,"remaining":remaining}
    def cancel(self,b):
        with self.tx():
            scope=self._require_grant(b,active=False)
            self.db.execute("UPDATE grants SET active=0 WHERE scope=?",(scope,))
            self.db.execute("UPDATE scan SET active=0 WHERE scope=?",(scope,))

@dataclass(frozen=True)
class Partial:
    scope: str=field(repr=False)
    resource: str=field(repr=False)
    version: str=field(repr=False)
    revision: str=field(repr=False)
    stage_identity: str=field(repr=False)
    expected_size: int
    bytes_done: int
    prefix_sha: str=field(repr=False)

def resume_offset(saved,current,*,local_prefix_sha,remote_prefix_sha,remote_prefix_verified):
    """Only exact full reread prefix proof permits offset; no ETag/size shortcut.
    Actual remote read, File identity, no-clobber Store not implemented here."""
    if saved!=current or not 0<saved.bytes_done<saved.expected_size:
        return None
    if not remote_prefix_verified or not sha(saved.prefix_sha) or saved.prefix_sha!=local_prefix_sha or saved.prefix_sha!=remote_prefix_sha:
        return None
    return saved.bytes_done

def overlap_aggregate(binding,phone_guid_rows,cloud_logical_records):
    """Aggregate diagnostic only; exact strings, no automatic mapping grant.
    Inputs must be coherent same library scope in future real test; this
    function doesn't establish authority or read any external data."""
    binding.validate()
    local={};cloud={};by_uuid={};n=0
    for b,uid,guid in phone_guid_rows:
        n+=1
        if n>MAX_ROWS:raise Refused("diagnostic budget")
        if b!=binding:continue
        uid=local_uuid(uid)
        if guid is None:continue
        opaque(guid)
        local[guid]=local.get(guid,0)+1
        by_uuid.setdefault(uid,set()).add(guid)
    n=0
    for scope,record in cloud_logical_records:
        n+=1
        if n>MAX_ROWS:raise Refused("diagnostic budget")
        if scope!=binding.scope:continue
        opaque(record);cloud[record]=cloud.get(record,0)+1
    multi_guid={g for values in by_uuid.values() if len(values)>1 for g in values}
    matched=sum(1 for k,v in local.items() if v==1 and k not in multi_guid and cloud.get(k)==1)
    ambiguous=sum(1 for k,v in local.items() if v>1 or k in multi_guid or cloud.get(k,0)>1)
    return {"local_unique_keys":len(local),"cloud_unique_keys":len(cloud),
            "exact_unique_overlap":matched,"ambiguous_local_keys":ambiguous,
            "local_without_unique_overlap":len(local)-matched}
