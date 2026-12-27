// Feature-off physical rendition persistence. Not wired to V4 or renderer.
// The only production entry takes a sealed stage AND current archive owner,
// writer lease and caller authorization; no production constructor exists
// until the new rendition wire and visibility/removed-history proof are reviewed.
use super::Catalog;
use crate::{apple_archive_bindings::{ArchiveGuard,Enrollment,Registry},metadata,store::Store,jobs::JobManager};
use crate::cloud_reconciliation::ingestion::{Record,ReceiptDisposition};
use rusqlite::{params,OptionalExtension,TransactionBehavior,Transaction};
use sha2::{Digest,Sha256};
use std::{fs::File,io::{Read,Seek,SeekFrom},path::Path};

type R<T>=Result<T,Failure>;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Failure{Authority,Conflict,Integrity,Unresolved,Storage}
impl From<rusqlite::Error> for Failure{fn from(_:rusqlite::Error)->Self{Self::Storage}}
const MAX_SIZE:u64=16*1024*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Tier{Thumb=1,Medium=2}
fn hex(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn digest(b:&[u8])->String{Sha256::digest(b).iter().map(|v|format!("{v:02x}")).collect()}
#[derive(Clone)]
struct Evidence{scope:String,role:String,master:String,generation:String,tier:Tier,size:u64,sha:String}
impl Evidence{
    fn valid(&self)->bool{[&self.scope,&self.role,&self.master,&self.generation,&self.sha].iter().all(|s|hex(s))&&self.size>0&&self.size<=MAX_SIZE}
    fn rel(&self)->String{format!("cloud-renditions/{}/{}.blob",self.scope,self.sha)}
}
/// Private physical stage. Never deserialize, never construct from original
/// Ticket or renderer. Future wire adapter must prove exact visible source,
/// role/generation and independent response bytes before obtaining this.
pub(crate) struct SealedRendition{e:Evidence,file:File,epoch:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum State{Saved,AlreadySaved,ContentAlias}
fn init(c:&Catalog)->R<()>{
    c.db.execute_batch("CREATE TABLE IF NOT EXISTS cloud_rendition_object(
        id INTEGER PRIMARY KEY,scope TEXT NOT NULL,role TEXT NOT NULL,master TEXT NOT NULL,
        favorite INTEGER NOT NULL DEFAULT 0 CHECK(favorite IN(0,1)),
        hidden INTEGER NOT NULL DEFAULT 0 CHECK(hidden IN(0,1)),
        original_asset INTEGER UNIQUE REFERENCES assets(id) ON DELETE RESTRICT,
        UNIQUE(scope,role),UNIQUE(id,scope));
        CREATE TABLE IF NOT EXISTS cloud_rendition_album(
        object_id INTEGER NOT NULL REFERENCES cloud_rendition_object(id),
        album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,PRIMARY KEY(object_id,album_id));
        CREATE TABLE IF NOT EXISTS cloud_rendition_blob(
        scope TEXT NOT NULL,sha TEXT NOT NULL,size INTEGER NOT NULL CHECK(size>0),
        rel TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN('reserved','published')),
        PRIMARY KEY(scope,sha,size));
        CREATE TABLE IF NOT EXISTS cloud_rendition_receipt(
        object_id INTEGER NOT NULL,scope TEXT NOT NULL,tier INTEGER NOT NULL CHECK(tier IN(1,2)),
        generation TEXT NOT NULL,sha TEXT NOT NULL,size INTEGER NOT NULL,
        PRIMARY KEY(object_id,tier),FOREIGN KEY(object_id,scope) REFERENCES cloud_rendition_object(id,scope),
        FOREIGN KEY(scope,sha,size) REFERENCES cloud_rendition_blob(scope,sha,size));")?;
    Ok(())
}
fn verify_stage(stage:&mut SealedRendition)->R<()>{
    let e=&stage.e;
    if !e.valid()||stage.epoch==0{return Err(Failure::Integrity)}
    let m=stage.file.metadata().map_err(|_|Failure::Integrity)?;
    if !m.is_file()||m.len()!=e.size{return Err(Failure::Integrity)}
    stage.file.seek(SeekFrom::Start(0)).map_err(|_|Failure::Integrity)?;
    let mut bytes=Vec::new();(&mut stage.file).take(e.size+1).read_to_end(&mut bytes).map_err(|_|Failure::Integrity)?;
    // Initial scope is PNG still only, with strict container boundaries;
    // full decoder/parser proof remains a required wire activation gate.
    if bytes.len() as u64!=e.size||digest(&bytes)!=e.sha||bytes.get(..8)!=Some(&b"\x89PNG\r\n\x1a\n"[..])||!bytes.ends_with(b"IEND\xaeB`\x82"){return Err(Failure::Integrity)}
    stage.file.seek(SeekFrom::Start(0)).map_err(|_|Failure::Integrity)?;Ok(())
}
fn exact_object(t:&Transaction<'_>,e:&Evidence)->R<(i64,bool)>{
    let prior=t.query_row("SELECT id,master,hidden,original_asset FROM cloud_rendition_object WHERE scope=?1 AND role=?2",
        params![e.scope,e.role],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?,r.get::<_,Option<i64>>(3)?))).optional()?;
    if let Some((id,master,hidden,linked))=prior{
        if master!=e.master||hidden||linked.is_some(){return Err(Failure::Conflict)}
        return Ok((id,false))
    }
    t.execute("INSERT INTO cloud_rendition_object(scope,role,master) VALUES(?1,?2,?3)",params![e.scope,e.role,e.master])?;
    Ok((t.last_insert_rowid(),true))
}
// This backend uses the current production Store's held/no-replace primitive.
// Ledger blob directory is inside service metadata, not normal imported files.
// No path supplied by provider; no unknown preexisting file is adopted.
fn persist(c:&Catalog,store:&Store,mut stage:SealedRendition, mut current:impl FnMut()->bool)->R<(i64,State)>{
    if !current(){return Err(Failure::Authority)}
    verify_stage(&mut stage)?;
    init(c)?;let e=&stage.e;let rel=e.rel();
    let (id,prior,state)={
        let t=Transaction::new_unchecked(&c.db,TransactionBehavior::Immediate)?;
        // Any existing original-role record, including hidden, removed or
        // content alias, blocks new rendition publication until reconciliation.
        let original_table=t.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cloud_ingested_role')",[],|r|r.get::<_,bool>(0))?;
        if original_table&&t.query_row("SELECT EXISTS(SELECT 1 FROM cloud_ingested_role WHERE scope_key=?1 AND role_key=?2)",params![e.scope,e.role],|r|r.get::<_,bool>(0))?{return Err(Failure::Conflict)}
        let (id,_)=exact_object(&t,e)?;
        let prior=t.query_row("SELECT generation,sha,size FROM cloud_rendition_receipt WHERE object_id=?1 AND tier=?2",
            params![id,e.tier as i64],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).optional()?;
        if prior.as_ref().is_some_and(|(g,h,n)|g!=&e.generation||h!=&e.sha||*n!=e.size as i64){return Err(Failure::Conflict)}
        let blob=t.query_row("SELECT state,rel FROM cloud_rendition_blob WHERE scope=?1 AND sha=?2 AND size=?3",
            params![e.scope,e.sha,e.size as i64],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
        let state=if let Some((s,p))=blob{if p!=rel{return Err(Failure::Conflict)}s}else{
            if store.cloud_target_exists(&rel).map_err(|_|Failure::Storage)?{return Err(Failure::Unresolved)}
            t.execute("INSERT INTO cloud_rendition_blob VALUES(?1,?2,?3,?4,'reserved')",params![e.scope,e.sha,e.size as i64,rel])?;
            "reserved".into()
        };
        if !current(){return Err(Failure::Authority)}t.commit()?;(id,prior.is_some(),state)
    };
    let alias=state=="published";
    if prior&&!alias{return Err(Failure::Unresolved)}
    if !alias {
        // Crash after rename but before DB publication: refuse adoption or
        // deletion even if bytes happen to match. Reserved+absent retries.
        if state!="reserved"||store.cloud_target_exists(&rel).map_err(|_|Failure::Storage)?{return Err(Failure::Unresolved)}
        if !current(){return Err(Failure::Authority)}
        store.publish_new_cloud(&mut stage.file,&rel,e.size,&e.sha,&mut current).map_err(|_|Failure::Unresolved)?;
    }
    if store.cloud_verify(&rel,e.size,&e.sha,||!current()).ok()!=Some(Some(true)){return Err(Failure::Integrity)}
    if !current(){return Err(Failure::Authority)}
    let t=Transaction::new_unchecked(&c.db,TransactionBehavior::Immediate)?;
    let (same,_)=exact_object(&t,e)?;if same!=id||!current(){return Err(Failure::Authority)}
    if !alias&&t.execute("UPDATE cloud_rendition_blob SET state='published' WHERE scope=?1 AND sha=?2 AND size=?3 AND state='reserved'",
        params![e.scope,e.sha,e.size as i64])?!=1{return Err(Failure::Conflict)}
    if !prior{t.execute("INSERT INTO cloud_rendition_receipt VALUES(?1,?2,?3,?4,?5,?6)",params![id,e.scope,e.tier as i64,e.generation,e.sha,e.size as i64])?;}
    if !current(){return Err(Failure::Authority)}t.commit()?;
    Ok((id,if prior{State::AlreadySaved}else if alias{State::ContentAlias}else{State::Saved}))
}
/// Sealed production entry, disabled by default and currently no constructor.
/// Real caller must also prove exact source visibility and known-removal veto
/// in its sealed receipt; cannot substitute a boolean from renderer.
#[allow(dead_code)]
pub(crate) fn persist_sealed(root:&ArchiveGuard,install:&Path,registry:&Registry,phone:Option<&Enrollment>,
    loan:&metadata::BorrowedArchiveLease<'_>,stage:SealedRendition,mut authorized:impl FnMut()->bool)->R<()>{
    let scope=stage.e.scope.clone();let epoch=stage.epoch;
    let (meta,lease)=metadata::cloud_writer_lease(root.root(),install,Some(loan)).map_err(|_|Failure::Authority)?;
    let current=||authorized()&&lease.current(&meta)&&registry.cloud_writer_owner(root,&scope,phone).ok()==Some(epoch)&&
        metadata::existing_install_metadata(root.root(),install).ok().as_ref()==Some(&meta);
    let mut current=current;if !current(){return Err(Failure::Authority)}
    let c=Catalog::open(&meta.join("catalog.db")).map_err(|_|Failure::Storage)?;
    let store=Store::new(meta.clone()).map_err(|_|Failure::Storage)?;
    persist(&c,&store,stage,&mut current).map(|_|())
}
// Attach after existing native original has actually settled, never by hash
// alone. Published-original catalog + queue receipt + held original bytes
// are mandatory. A content alias or a mapped phone asset is NOT a proven
// one-logical-tile upgrade; leave pending rather than merge.
fn link_original(c:&Catalog,root_store:&Store,jobs:&JobManager,r:&Record,original_master:&str,mut current:impl FnMut()->bool)->R<i64>{
    if !current()||!hex(original_master)||jobs.cloud_scope_current(&r.scope_key,r.epoch).ok()!=Some(true)||r.disposition!=ReceiptDisposition::PublishedOriginal||r.live_still.is_some()||r.uuid.is_some()||
        jobs.cloud_completed_prior(r).ok()!=Some(Some(true))||c.cloud_alias_prior(r).ok()!=Some(Some(true)){return Err(Failure::Authority)}
    let asset=c.cloud_still_asset(&r.scope_key,&r.role_key).map_err(|_|Failure::Storage)?.ok_or(Failure::Conflict)?;
    if root_store.cloud_verify(&r.rel,r.size,&r.sha,||!current()).ok()!=Some(Some(true)){return Err(Failure::Integrity)}
    if !current(){return Err(Failure::Authority)}
    let t=Transaction::new_unchecked(&c.db,TransactionBehavior::Immediate)?;
    let (id,favorite,hidden,old,master)=t.query_row("SELECT id,favorite,hidden,original_asset,master FROM cloud_rendition_object WHERE scope=?1 AND role=?2",
        params![r.scope_key,r.role_key],|x|Ok((x.get::<_,i64>(0)?,x.get::<_,bool>(1)?,x.get::<_,bool>(2)?,x.get::<_,Option<i64>>(3)?,x.get::<_,String>(4)?)))?;
    if master!=original_master{return Err(Failure::Conflict)}
    if let Some(old)=old{return if old==asset{Ok(id)}else{Err(Failure::Conflict)}}
    if !current()||c.cloud_alias_prior(r).ok()!=Some(Some(true)){return Err(Failure::Authority)}
    t.execute("UPDATE assets SET favorite=max(favorite,?2),hidden=max(hidden,?3) WHERE id=?1",params![asset,favorite,hidden])?;
    t.execute("INSERT OR IGNORE INTO album_members(album_id,asset_id) SELECT album_id,?2 FROM cloud_rendition_album WHERE object_id=?1",params![id,asset])?;
    if t.execute("UPDATE cloud_rendition_object SET original_asset=?2 WHERE id=?1 AND original_asset IS NULL",params![id,asset])?!=1{return Err(Failure::Conflict)}
    if !current(){return Err(Failure::Authority)}t.commit()?;Ok(id)
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::io::Write;
    use crate::cloud_reconciliation::ingestion::ProofTier;
    const PNG:&[u8]=&[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,2,0,0,0,2,8,2,0,0,0,253,212,154,115,0,0,0,18,73,68,65,84,120,156,99,248,207,192,0,194,12,255,129,0,0,31,238,5,251,11,217,104,139,0,0,0,0,73,69,78,68,174,66,96,130];
    fn stage(role:&str,tier:Tier,generation:&str)->SealedRendition{
        let mut file=tempfile::tempfile().unwrap();file.write_all(PNG).unwrap();file.sync_all().unwrap();
        SealedRendition{e:Evidence{scope:"1".repeat(64),role:role.repeat(64),master:"3".repeat(64),generation:generation.repeat(64),tier,size:PNG.len() as u64,sha:digest(PNG)},file,epoch:1}
    }
    fn catalog(d:&Path)->Catalog{Catalog::open(&d.join("catalog.db")).unwrap()}
    #[test]
    fn actual_store_retry_scope_content_alias_and_no_original_claim(){
        let d=tempfile::tempdir().unwrap();let store=Store::new(d.path().to_owned()).unwrap();let c=catalog(d.path());
        let a=stage("2",Tier::Medium,"4");let rel=a.e.rel();
        let (id,state)=persist(&c,&store,a,||true).unwrap();assert_eq!(state,State::Saved);
        assert_eq!(std::fs::read(store.root().join(&rel)).unwrap(),PNG);
        assert!(c.library().unwrap().is_empty());drop(c);
        let c=catalog(d.path());
        assert_eq!(persist(&c,&store,stage("2",Tier::Medium,"4"),||true).unwrap(),(id,State::AlreadySaved));
        let (other,state)=persist(&c,&store,stage("5",Tier::Thumb,"6"),||true).unwrap();assert_ne!(id,other);assert_eq!(state,State::ContentAlias);
        assert_eq!(c.db.query_row("SELECT count(*) FROM cloud_rendition_blob",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(c.db.query_row("SELECT count(*) FROM cloud_rendition_object WHERE original_asset IS NULL",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        assert!(matches!(persist(&c,&store,stage("2",Tier::Medium,"8"),||true),Err(Failure::Conflict)));
        std::fs::write(store.root().join(&rel),vec![0;PNG.len()]).unwrap();
        assert!(matches!(persist(&c,&store,stage("2",Tier::Medium,"4"),||true),Err(Failure::Integrity)));
    }
    #[test]
    fn preexisting_or_revoke_never_adopts_or_overwrites(){
        let d=tempfile::tempdir().unwrap();let store=Store::new(d.path().to_owned()).unwrap();let c=catalog(d.path());
        let a=stage("2",Tier::Medium,"4");let rel=a.e.rel();
        let path=store.root().join(&rel);std::fs::create_dir_all(path.parent().unwrap()).unwrap();std::fs::write(&path,PNG).unwrap();
        assert!(matches!(persist(&c,&store,a,||true),Err(Failure::Unresolved)));
        assert_eq!(std::fs::read(&path).unwrap(),PNG);
        assert!(matches!(persist(&c,&store,stage("5",Tier::Thumb,"6"),||false),Err(Failure::Authority)));
        assert_eq!(c.db.query_row("SELECT count(*) FROM cloud_rendition_receipt",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    #[test]
    fn actual_catalog_original_link_preserves_metadata_without_duplicate(){
        let d=tempfile::tempdir().unwrap();let meta=d.path().join("meta");let root=d.path().join("archive");std::fs::create_dir(&meta).unwrap();std::fs::create_dir(&root).unwrap();
        let store=Store::new(meta.clone()).unwrap();let roots=Store::new(root).unwrap();let c=catalog(&meta);
        let s=stage("2",Tier::Medium,"4");let e=s.e.clone();let (id,_)=persist(&c,&store,s,||true).unwrap();
        c.db.execute("UPDATE cloud_rendition_object SET favorite=1 WHERE id=?1",[id]).unwrap();
        let album=c.db.query_row("INSERT INTO albums(name) VALUES('fixture') RETURNING id",[],|r|r.get::<_,i64>(0)).unwrap();
        c.db.execute("INSERT INTO cloud_rendition_album VALUES(?1,?2)",params![id,album]).unwrap();
        let jobs=JobManager::open(&meta.join("queue.db")).unwrap();jobs.cloud_init(&e.scope,1).unwrap();c.cloud_init().unwrap();
        let original=b"synthetic separately verified original";
        let r=Record{live_still:None,scope_key:e.scope.clone(),role_key:e.role.clone(),evidence:"5".repeat(64),source_version:"6".repeat(64),
            uuid:None,rel:format!("imported/icloud/{}.png",e.role),size:original.len() as u64,sha:digest(original),epoch:1,
            tier:ProofTier::AuthenticatedTransport,disposition:ReceiptDisposition::PublishedOriginal};
        jobs.cloud_reserve(&e.scope,&r).unwrap();
        roots.publish_new_cloud(&original[..],&r.rel,r.size,&r.sha,||true).unwrap();jobs.cloud_published(&r).unwrap();
        c.cloud_register(&e.scope,"photo",&r).unwrap();
        assert!(link_original(&c,&roots,&jobs,&r,&e.master,||true).is_err());jobs.cloud_settle(&r).unwrap();
        assert!(matches!(link_original(&c,&roots,&jobs,&r,&"9".repeat(64),||true),Err(Failure::Conflict)));
        assert!(matches!(persist(&c,&store,stage("2",Tier::Thumb,"7"),||true),Err(Failure::Conflict)));
        assert_eq!(link_original(&c,&roots,&jobs,&r,&e.master,||true).unwrap(),id);
        assert_eq!(link_original(&c,&roots,&jobs,&r,&e.master,||true).unwrap(),id);
        assert_eq!(c.library().unwrap().len(),1);let actual=c.cloud_still_asset(&r.scope_key,&r.role_key).unwrap().unwrap();
        assert!(c.db.query_row("SELECT favorite FROM assets WHERE id=?1",[actual],|r|r.get::<_,bool>(0)).unwrap());
        assert_eq!(c.db.query_row("SELECT count(*) FROM album_members WHERE album_id=?1 AND asset_id=?2",params![album,actual],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(c.db.query_row("SELECT count(*) FROM cloud_rendition_object WHERE original_asset IS NULL",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
}
