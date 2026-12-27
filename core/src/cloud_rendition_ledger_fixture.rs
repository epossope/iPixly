use rusqlite::{params,Connection,OptionalExtension};
use sha2::{Digest,Sha256};
use std::path::Path;

// Synthetic fixture only: no production opener, API, path or network grant.
// Scope is the exact stable native archive+account+library+zone commitment.
type Hash=[u8;32];
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Identity{scope:Hash,asset:Hash,master:Hash}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Tier{Thumb=1,Medium=2,Original=3}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Error{Invalid,Conflict,Integrity,Storage}
impl From<rusqlite::Error> for Error{fn from(_:rusqlite::Error)->Self{Self::Storage}}
type Result<T>=std::result::Result<T,Error>;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Outcome{Published,ContentAlias,AlreadySaved}
struct Proof {identity:Identity,tier:Tier,generation:Hash,size:u64,sha:Hash,bytes:Vec<u8>}
impl Proof {
    // Independent retained bytes proof, not the provider opaque fileChecksum.
    // For production the constructor must be sealed behind reviewed transport
    // and decoded MIME, with original and rendition wire proof types distinct.
    fn synthetic(identity:Identity,tier:Tier,generation:Hash,size:u64,sha:Hash,bytes:Vec<u8>)->Result<Self>{
        if [identity.scope,identity.asset,identity.master,generation].iter().any(|x|*x==[0;32]) || size==0 || size>16*1024*1024{return Err(Error::Invalid)}
        if bytes.len() as u64!=size||Hash::from(Sha256::digest(&bytes))!=sha{return Err(Error::Integrity)}
        Ok(Self{identity,tier,generation,size,sha,bytes})
    }
}
struct Ledger(Connection);
impl Ledger {
    fn open(path:&Path)->Result<Self>{
        let c=Connection::open(path)?;
        c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS logical(
                id INTEGER PRIMARY KEY, scope BLOB NOT NULL CHECK(length(scope)=32),
                asset BLOB NOT NULL CHECK(length(asset)=32), master BLOB NOT NULL CHECK(length(master)=32),
                favorite INTEGER NOT NULL DEFAULT 0 CHECK(favorite IN(0,1)),
                hidden INTEGER NOT NULL DEFAULT 0 CHECK(hidden IN(0,1)),
                UNIQUE(scope,asset), UNIQUE(id,scope));
            CREATE TABLE IF NOT EXISTS memberships(
                logical INTEGER NOT NULL REFERENCES logical(id), album INTEGER NOT NULL,
                PRIMARY KEY(logical,album));
            CREATE TABLE IF NOT EXISTS bytes(
                scope BLOB NOT NULL CHECK(length(scope)=32), sha BLOB NOT NULL CHECK(length(sha)=32),
                size INTEGER NOT NULL CHECK(size>0), body BLOB NOT NULL CHECK(length(body)=size),
                PRIMARY KEY(scope,sha,size));
            CREATE TABLE IF NOT EXISTS receipts(
                logical INTEGER NOT NULL REFERENCES logical(id), scope BLOB NOT NULL,
                tier INTEGER NOT NULL CHECK(tier BETWEEN 1 AND 3), generation BLOB NOT NULL CHECK(length(generation)=32),
                sha BLOB NOT NULL, size INTEGER NOT NULL,
                PRIMARY KEY(logical,tier),
                FOREIGN KEY(logical,scope) REFERENCES logical(id,scope),
                FOREIGN KEY(scope,sha,size) REFERENCES bytes(scope,sha,size));")?;
        Ok(Self(c))
    }
    fn save(&mut self,p:Proof)->Result<(i64,Outcome)>{
        let t=self.0.transaction()?;
        let id=t.query_row("SELECT id,master FROM logical WHERE scope=?1 AND asset=?2",params![&p.identity.scope[..],&p.identity.asset[..]],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?;
        let id=match id{
            Some((id,master)) if master==p.identity.master=>id,
            Some(_)=>return Err(Error::Conflict),
            None=>{t.execute("INSERT INTO logical(scope,asset,master) VALUES(?1,?2,?3)",params![&p.identity.scope[..],&p.identity.asset[..],&p.identity.master[..]])?;t.last_insert_rowid()}
        };
        let prior=t.query_row("SELECT generation,sha,size FROM receipts WHERE logical=?1 AND tier=?2",params![id,p.tier as i64],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,i64>(2)?))).optional()?;
        // Same tier with a different version is not a retry; require explicit
        // future reconciliation rather than silently replacing either receipt.
        if let Some((g,h,n))=prior{
            if g!=p.generation||h!=p.sha||n!=p.size as i64{return Err(Error::Conflict)}
            let b=t.query_row("SELECT body FROM bytes WHERE scope=?1 AND sha=?2 AND size=?3",params![&p.identity.scope[..],&p.sha[..],p.size as i64],|r|r.get::<_,Vec<u8>>(0))?;
            if b!=p.bytes{return Err(Error::Integrity)}
            t.commit()?;return Ok((id,Outcome::AlreadySaved))
        }
        let stored=t.query_row("SELECT body FROM bytes WHERE scope=?1 AND sha=?2 AND size=?3",params![&p.identity.scope[..],&p.sha[..],p.size as i64],|r|r.get::<_,Vec<u8>>(0)).optional()?;
        let disposition=if let Some(b)=stored{
            if b!=p.bytes{return Err(Error::Integrity)}
            Outcome::ContentAlias
        }else{
            t.execute("INSERT INTO bytes(scope,sha,size,body) VALUES(?1,?2,?3,?4)",params![&p.identity.scope[..],&p.sha[..],p.size as i64,&p.bytes])?;
            Outcome::Published
        };
        t.execute("INSERT INTO receipts(logical,scope,tier,generation,sha,size) VALUES(?1,?2,?3,?4,?5,?6)",params![id,&p.identity.scope[..],p.tier as i64,&p.generation[..],&p.sha[..],p.size as i64])?;
        t.commit()?;
        Ok((id,disposition))
    }
    fn state(&self,id:i64)->Result<(bool,bool,bool,i64,i64)>{
        // Candidate fixture rechecks retained byte integrity before reporting
        // an original complete. Production needs bounded held-file proof.
        let mut q=self.0.prepare("SELECT r.sha,r.size,b.body FROM receipts r LEFT JOIN bytes b ON b.scope=r.scope AND b.sha=r.sha AND b.size=r.size WHERE r.logical=?1")?;
        let mut rows=q.query([id])?;
        while let Some(r)=rows.next()?{
            let h:Vec<u8>=r.get(0)?;let n:i64=r.get(1)?;let body:Option<Vec<u8>>=r.get(2)?;
            let body=body.ok_or(Error::Integrity)?;
            if body.len() as i64!=n||h!=Hash::from(Sha256::digest(&body)){return Err(Error::Integrity)}
        }
        Ok(self.0.query_row("SELECT favorite,hidden, NOT EXISTS(SELECT 1 FROM receipts WHERE logical=l.id AND tier=3), COALESCE((SELECT max(tier) FROM receipts WHERE logical=l.id),0), (SELECT count(*) FROM memberships WHERE logical=l.id) FROM logical l WHERE id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?)
    }
}
fn identity(scope:u8,asset:u8,master:u8)->Identity{Identity{scope:[scope;32],asset:[asset;32],master:[master;32]}}
fn proof(i:Identity,t:Tier,g:u8,b:&[u8])->Proof{Proof::synthetic(i,t,[g;32],b.len() as u64,Sha256::digest(b).into(),b.to_vec()).unwrap()}
#[test]
fn durable_upgrade_keeps_tile_favorite_and_membership(){
    let d=tempfile::tempdir().unwrap();let p=d.path().join("fixture.db");let i=identity(1,2,3);
    let mut l=Ledger::open(&p).unwrap();
    let (id,out)=l.save(proof(i,Tier::Thumb,4,b"thumbnail")).unwrap();assert_eq!(out,Outcome::Published);
    l.0.execute("UPDATE logical SET favorite=1,hidden=1 WHERE id=?1",[id]).unwrap();
    l.0.execute("INSERT INTO memberships(logical,album) VALUES(?1,8)",[id]).unwrap();
    assert_eq!(l.state(id).unwrap(),(true,true,true,1,1));drop(l);
    let mut l=Ledger::open(&p).unwrap();
    assert_eq!(l.save(proof(i,Tier::Medium,5,b"medium")).unwrap(),(id,Outcome::Published));
    assert_eq!(l.state(id).unwrap(),(true,true,true,2,1));drop(l);
    let mut l=Ledger::open(&p).unwrap();
    assert_eq!(l.save(proof(i,Tier::Original,6,b"original")).unwrap(),(id,Outcome::Published));
    assert_eq!(l.state(id).unwrap(),(true,true,false,3,1));drop(l);
    let mut l=Ledger::open(&p).unwrap();
    assert_eq!(l.save(proof(i,Tier::Original,6,b"original")).unwrap(),(id,Outcome::AlreadySaved));
    assert_eq!(l.state(id).unwrap(),(true,true,false,3,1));
    assert_eq!(l.0.query_row("SELECT count(*) FROM logical",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}
#[test]
fn byte_alias_never_merges_identity_or_closes_pending(){
    let d=tempfile::tempdir().unwrap();let mut l=Ledger::open(&d.path().join("fixture.db")).unwrap();
    let a=identity(1,2,3);let b=identity(1,7,3);let c=identity(9,2,3);
    let (x,_)=l.save(proof(a,Tier::Original,4,b"same")).unwrap();
    let (y,o)=l.save(proof(b,Tier::Medium,4,b"same")).unwrap();assert_ne!(x,y);assert_eq!(o,Outcome::ContentAlias);assert!(l.state(y).unwrap().2);
    let (z,o)=l.save(proof(c,Tier::Medium,4,b"same")).unwrap();assert_ne!(x,z);assert_eq!(o,Outcome::Published);
    assert_eq!(l.save(proof(b,Tier::Original,5,b"same")).unwrap(),(y,Outcome::ContentAlias));assert!(!l.state(y).unwrap().2);
    assert_eq!(l.0.query_row("SELECT count(*) FROM bytes",[],|r|r.get::<_,i64>(0)).unwrap(),2);
}
#[test]
fn inconsistent_identity_version_or_bytes_refused_without_partial_rows(){
    let d=tempfile::tempdir().unwrap();let mut l=Ledger::open(&d.path().join("fixture.db")).unwrap();let i=identity(1,2,3);
    let (id,_)=l.save(proof(i,Tier::Medium,4,b"medium")).unwrap();
    assert_eq!(l.save(proof(identity(1,2,9),Tier::Original,5,b"original")),Err(Error::Conflict));
    assert_eq!(l.save(proof(i,Tier::Medium,9,b"medium")),Err(Error::Conflict));
    assert_eq!(l.save(proof(i,Tier::Medium,4,b"corrupt")),Err(Error::Conflict));
    assert!(matches!(Proof::synthetic(i,Tier::Original,[5;32],8,[4;32],b"original".to_vec()),Err(Error::Integrity)));
    assert_eq!(l.state(id).unwrap(),(false,false,true,2,0));
    assert_eq!(l.0.query_row("SELECT count(*) FROM receipts",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(l.0.query_row("SELECT count(*) FROM bytes",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn corrupt_retained_bytes_cannot_prove_original_saved(){
    let d=tempfile::tempdir().unwrap();let mut l=Ledger::open(&d.path().join("fixture.db")).unwrap();let i=identity(1,2,3);
    let (id,_)=l.save(proof(i,Tier::Original,4,b"original")).unwrap();
    l.0.execute("UPDATE bytes SET body=?1",[&b"CORRUPT!"[..]]).unwrap();
    assert_eq!(l.state(id),Err(Error::Integrity));
    assert_eq!(l.save(proof(i,Tier::Original,4,b"original")),Err(Error::Integrity));
}
// Separate fixed fixture frame, deliberately not V4 Wire/Ticket/Receipt.
// Eight magic bytes, native operation, epoch, six exact commitments, tier,
// UTI, size, transport digest, then bounded staged payload. No URL/path.
const RECEIPT_HEADER:usize=282;
fn hex32(s:&str)->Hash{
    assert_eq!(s.len(),64);
    let mut out=[0;32];
    for (i,b) in out.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).unwrap()}
    out
}
struct ExpectedRendition{
    operation:Hash,epoch:u64,account:Hash,library:Hash,zone:Hash,archive_scope:Hash,asset:Hash,master:Hash,generation:Hash,
}
fn expected_rendition()->ExpectedRendition{
    // Synthetic fixture commitments independently pinned to exact known
    // account/zone/master/asset + generation (not learned from child output).
    ExpectedRendition{
        operation:[b'x';32],epoch:1,
        account:hex32("f72c0d681a4f4b334963b9935873ddb4fb8fa698dcbdc6365da5d3736726df04"),
        library:hex32("d85dd4653e456920b6774629f61dc303fa07307e90316e35f815be065329f7fb"),
        zone:hex32("a89867206d0402d29780debd05e43a059e5567ce281bbdac4fd99a02c02d1daf"),
        archive_scope:[9;32],
        asset:hex32("6d07399e08a5330fd257c777c1000e5f4eedff36a9f819153b09b5e1b32ae9b0"),
        master:hex32("64af1b7d772ec75dad5853b742d1f9aaa5fbf79076d5442d29f7d9dfe1251523"),
        generation:hex32("b3e47bade1716c5d7534076b264d1c88a157453f38c609264277b0ec12a9bd86")
    }
}
struct NativeRenditionReceipt(Proof);
fn receive_rendition(frame:&[u8], grant:&ExpectedRendition)->Result<NativeRenditionReceipt>{
    use std::io::{Read,Seek,SeekFrom,Write};
    if frame.len()<RECEIPT_HEADER||&frame[..8]!=b"IPXRND01"||frame[8..40]!=grant.operation||
        u64::from_le_bytes(frame[40..48].try_into().unwrap())!=grant.epoch||
        frame[48..80]!=grant.account||frame[80..112]!=grant.library||frame[112..144]!=grant.zone||
        frame[144..176]!=grant.asset||frame[176..208]!=grant.master||frame[208..240]!=grant.generation||
        frame[240]!=2||frame[241]!=2{return Err(Error::Invalid)}
    let size=u64::from_le_bytes(frame[242..250].try_into().unwrap());
    if size==0||size>16*1024*1024||frame.len()-RECEIPT_HEADER!=size as usize{return Err(Error::Integrity)}
    let digest:Hash=frame[250..282].try_into().unwrap();
    // Native independently retains its own anonymous tempfile, reads back
    // exact bytes and never trusts the child digest as proof by itself.
    let mut file=tempfile::tempfile().map_err(|_|Error::Storage)?;
    file.write_all(&frame[RECEIPT_HEADER..]).map_err(|_|Error::Storage)?;
    file.sync_all().map_err(|_|Error::Storage)?;
    file.seek(SeekFrom::Start(0)).map_err(|_|Error::Storage)?;
    let mut bytes=Vec::new();file.take(size+1).read_to_end(&mut bytes).map_err(|_|Error::Storage)?;
    if bytes.get(..8)!=Some(&b"\x89PNG\r\n\x1a\n"[..])||!bytes.ends_with(b"IEND\xaeB`\x82"){return Err(Error::Integrity)}
    Ok(NativeRenditionReceipt(Proof::synthetic(Identity{scope:grant.archive_scope,asset:grant.asset,master:grant.master},
        Tier::Medium,grant.generation,size,digest,bytes)?))
}
fn child_frame()->Vec<u8>{
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("tools").join("icloud-direct-lab");
    let python=if cfg!(windows){"py"}else{"python3"};
    let mut c=std::process::Command::new(python);
    if cfg!(windows){c.arg("-3.11");}
    let result=c.args(["-B","rendition_native_slice_fixture.py"]).current_dir(root).output().expect("fixed synthetic Python fixture");
    assert!(result.status.success(),"synthetic fixture subprocess failed");
    assert!(result.stderr.is_empty(),"unexpected fixture diagnostics");
    result.stdout
}
#[test]
fn actual_python_transport_native_received_and_durable_original_upgrade(){
    let frame=child_frame();let e=expected_rendition();
    let received=receive_rendition(&frame,&e).unwrap();
    let i=received.0.identity;assert_eq!(received.0.sha,hex32("9832c1b5d5678c8244564ff937af29852d3d66c43d2c049adde38d86aeef4a6b"));
    let d=tempfile::tempdir().unwrap();let p=d.path().join("cross-language.db");let mut l=Ledger::open(&p).unwrap();
    let (id,out)=l.save(received.0).unwrap();assert_eq!(out,Outcome::Published);
    l.0.execute("UPDATE logical SET favorite=1 WHERE id=?1",[id]).unwrap();
    l.0.execute("INSERT INTO memberships(logical,album) VALUES(?1,8)",[id]).unwrap();
    assert_eq!(l.state(id).unwrap(),(true,false,true,2,1));drop(l);
    let mut l=Ledger::open(&p).unwrap();
    assert_eq!(l.save(receive_rendition(&frame,&e).unwrap().0).unwrap(),(id,Outcome::AlreadySaved));
    // Original arrives through distinct synthetic native proof, never by
    // relabeling or promoting received rendition bytes.
    assert_eq!(l.save(proof(i,Tier::Original,7,b"separate synthetic original")).unwrap(),(id,Outcome::Published));
    assert_eq!(l.state(id).unwrap(),(true,false,false,3,1));
    assert_eq!(l.0.query_row("SELECT count(*) FROM logical",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}
#[test]
fn native_rejects_tampered_scope_tier_generation_digest_length_and_body(){
    let frame=child_frame();let e=expected_rendition();
    for offset in [0,8,40,48,80,112,144,176,208,240,241,242,250,282]{
        let mut bad=frame.clone();bad[offset]^=1;
        assert!(receive_rendition(&bad,&e).is_err(),"accepted altered frame at {offset}");
    }
    assert!(receive_rendition(&frame[..frame.len()-1],&e).is_err());
    let mut trailing=frame;trailing.push(0);assert!(receive_rendition(&trailing,&e).is_err());
}
