//! Feature-off V4 native protocol. No renderer, endpoint, path, credentials,
//! download or archive API. Uses the same exact private worker Job pipe as V3.
//! Provider claims are not independent proof; only native writer may settle.
use super::{Error,PrivatePipe,Session,SessionGrant,OperationScope};
#[cfg(feature="experimental-cloud-v4-session-wire")]
#[path="cloud_v4_session.rs"]
pub(crate) mod remembered;
use sha2::{Digest,Sha256};
use std::{collections::{HashMap,HashSet,VecDeque},ptr,sync::atomic::{compiler_fence,Ordering}};

pub(super) const MAX_FRAMES:u32=512;
pub(super) const MAX_TOTAL:usize=256*1024;
pub(super) const MAX_PAGES:u8=4;
pub(super) const MAX_PAGE_ASSETS:u16=16;
pub(super) const MAX_TICKETS:u16=32;
const MAX_COUNT:u64=1_000_000;
const MAX_RESOURCE:u64=32*1024*1024*1024;
pub const MAX_STAGE:u64=MAX_RESOURCE; // bounded native streaming verifier; no proportional allocation

pub struct Grant{operation:[u8;32],epoch:u64,key:[u8;32]}
impl Grant{
    /// Key is the native binding-derived key, not installation master secret.
    /// Caller must obtain it from the separately verified native scope.
    pub fn from_native_binding(operation:[u8;32],epoch:u64,key:[u8;32])->Result<Self,Error>{
        OperationScope::new(operation,epoch).map_err(|_|Error::Grant)?;
        if key==[0;32]||key==operation{return Err(Error::Grant)}
        Ok(Self{operation,epoch,key})
    }
    pub(super) fn operation(&self)->[u8;32]{self.operation}
    pub(super) fn scope(&self)->OperationScope{OperationScope::new(self.operation,self.epoch).expect("validated scope")}
    pub(super) fn hello(&self)->Vec<u8>{
        let mut out=Vec::with_capacity(72);out.extend(self.operation);out.extend(self.epoch.to_le_bytes());out.extend(self.key);out
    }
}
impl Drop for Grant{
    fn drop(&mut self){for x in &mut self.key{unsafe{ptr::write_volatile(x,0)}}compiler_fence(Ordering::SeqCst)}
}
#[derive(Clone,PartialEq,Eq)]
pub struct SourceScope{
    operation:[u8;32],epoch:u64,account:[u8;32],library:[u8;32],zone:[u8;32],count:u64,
}
impl SourceScope{
    pub fn operation(&self)->[u8;32]{self.operation}
    pub fn epoch(&self)->u64{self.epoch}
    pub fn account(&self)->[u8;32]{self.account}
    pub fn library(&self)->[u8;32]{self.library}
    pub fn zone(&self)->[u8;32]{self.zone}
    pub fn library_count(&self)->u64{self.count}
}
/// Opaque native checkpoint; no raw provider identities or renderer input.
#[derive(Clone,PartialEq,Eq)]
pub struct Checkpoint([u8;172]);
impl Checkpoint{
    pub fn as_bytes(&self)->&[u8;172]{&self.0}
    /// Shape only: native resume separately checks binding-key MAC and source.
    pub fn from_storage(bytes:[u8;172])->Option<Self>{
        let c=Self(bytes);
        (c.rank()>0&&u64::from(c.rank())<=c.count()&&c.count()<=MAX_COUNT&&
         [0,32,64,108,140].iter().all(|&i|word::<32>(&c.0,i)!=[0;32])).then_some(c)
    }
    pub fn rank(&self)->u32{u32::from_le_bytes(word(&self.0,104))}
    pub fn count(&self)->u64{u64::from_le_bytes(word(&self.0,96))}
    pub fn at_end(&self)->bool{u64::from(self.rank())==self.count()}
    fn exact_scope(&self,s:&SourceScope)->bool{
        self.0[..32]==s.account&&self.0[32..64]==s.library&&self.0[64..96]==s.zone&&self.count()==s.count
    }
    fn valid_mac(&self,key:&[u8;32])->bool{
        let expected=checkpoint_mac(key,&self.0);
        expected.iter().zip(&self.0[140..]).fold(0u8,|a,(x,y)|a|(x^y))==0
    }
}
fn hex(b:&[u8])->String{b.iter().map(|v|format!("{v:02x}")).collect()}
fn mac(key:&[u8;32],message:&[u8])->[u8;32]{
    // RFC 2104 HMAC-SHA256, fixed 32byte key, 64byte block.
    let mut inner=[0x36u8;64];let mut outer=[0x5cu8;64];
    for i in 0..32{inner[i]^=key[i];outer[i]^=key[i];}
    let mut h=Sha256::new();h.update(inner);h.update(message);let digest=h.finalize();
    let mut h=Sha256::new();h.update(outer);h.update(digest);let result=h.finalize().into();
    for x in inner.iter_mut().chain(outer.iter_mut()){unsafe{ptr::write_volatile(x,0)}}
    compiler_fence(Ordering::SeqCst);result
}
fn checkpoint_mac(key:&[u8;32],b:&[u8;172])->[u8;32]{
    let text=format!(r#"["checkpoint-v1","{}","{}","{}",{},{},"{}"]"#,
        hex(&b[..32]),hex(&b[32..64]),hex(&b[64..96]),u64::from_le_bytes(word(b,96)),
        u32::from_le_bytes(word(b,104)),hex(&b[108..140]));
    mac(key,text.as_bytes())
}
fn boundary(key:&[u8;32],source:&SourceScope,rank:u32,tickets:&[Ticket])->Result<[u8;32],Error>{
    let last=tickets.last().ok_or(Error::Protocol)?;
    let mut details=tickets.iter().filter(|t|t.asset==last.asset).map(|t|{
        let role=match t.role{Role::Still=>"original_still",Role::Video=>"original_video",Role::LiveMotion=>"original_live_motion"};
        let uti=match t.uti{Uti::Jpeg=>"public.jpeg",Uti::Png=>"public.png",Uti::Heic=>"public.heic",Uti::Heif=>"public.heif",Uti::QuickTime=>"com.apple.quicktime-movie",Uti::Mpeg4=>"public.mpeg-4"};
        (hex(&t.master),hex(&t.generation),role,t.size,uti)
    }).collect::<Vec<_>>();
    details.sort();
    let joined=details.iter().map(|(m,g,r,n,u)|format!(r#"["{m}","{g}","{r}",{n},"{u}"]"#)).collect::<Vec<_>>().join(",");
    let text=format!(r#"["boundary-v1","{}","{}","{}",{},"{}",[{}]]"#,
        hex(&source.account),hex(&source.library),hex(&source.zone),rank,hex(&last.asset),joined);
    Ok(mac(key,text.as_bytes()))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum Role{Still=1,Video=2,LiveMotion=3}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum Uti{Jpeg=1,Png=2,Heic=3,Heif=4,QuickTime=5,Mpeg4=6}
#[derive(Clone,PartialEq,Eq)]
pub struct Ticket{
    source:SourceScope,token:[u8;32],asset:[u8;32],master:[u8;32],
    generation:[u8;32],signed_url_grant:[u8;32],size:u64,role:Role,uti:Uti,
    capture_utc_ms:Option<i64>,
}
impl Ticket{
    pub fn source(&self)->&SourceScope{&self.source}
    pub fn token(&self)->[u8;32]{self.token}
    pub fn asset(&self)->[u8;32]{self.asset}
    pub fn master(&self)->[u8;32]{self.master}
    pub fn generation(&self)->[u8;32]{self.generation}
    pub fn signed_url_grant(&self)->[u8;32]{self.signed_url_grant}
    pub fn size(&self)->u64{self.size}
    pub fn role(&self)->Role{self.role}
    pub fn uti(&self)->Uti{self.uti}
    /// Authenticated CPLAsset assetDate, Unix milliseconds UTC; missing is unknown.
    pub fn capture_utc_ms(&self)->Option<i64>{self.capture_utc_ms}
    /// Exact role/UTI checked by wire; actual writer authorization, provider
    /// MIME/container validation and native disk capacity remain mandatory.
    pub fn supported_stage(&self)->bool{self.size>0&&self.size<=MAX_STAGE}
}
#[cfg(test)]
pub(crate) fn fixture_source(operation:[u8;32],epoch:u64,account:[u8;32],library:[u8;32],zone:[u8;32],count:u64)->SourceScope{
    SourceScope{operation,epoch,account,library,zone,count}
}
#[cfg(test)]
pub(crate) fn fixture_ticket(source:SourceScope,token:[u8;32],asset:[u8;32],master:[u8;32],generation:[u8;32],
    signed_url_grant:[u8;32],size:u64,role:Role,uti:Uti)->Ticket{
    Ticket{source,token,asset,master,generation,signed_url_grant,size,role,uti,capture_utc_ms:None}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum Finality{More=1,Complete=2,Budget=3}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum DeferReason{UnsupportedTransport=1,NotExactPhoneScope=2,Unavailable=3}
/// Native overlay only, not a provider claim or wire field.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
#[repr(u8)]
pub enum RememberSaveOutcome{#[default]NotAttempted=0,Persisted=1,Declined=2,Unavailable=3,RetainedPrior=4}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Progress{
    pub remember_save:RememberSaveOutcome,
    /// Native in-flight FETCH. Never set by a provider result.
    pub fetching:bool,
    pub save_reason:u8,pub page_reason:u8,pub unavailable_assets:u32,
    /// Per logical gap, exact validated reason codes 1 through 5.
    pub unavailable_by_reason:[u32;5],
    pub library_count:Option<u64>,
    pub scanned_assets:u32,
    pub resumed_from:u32,
    pub next_rank:u32,
    pub reached_provider_end:bool,
    pub restarted:bool,
    pub planned_resources:u32,
    pub skipped_saved:u32,
    pub deferred:u32,
    pub deferred_unsupported:u32,
    pub deferred_scope:u32,
    pub deferred_unavailable:u32,
    pub reported_staged:u32,
    pub staged:u32,
    pub committed:u32,
    // Native adapter overlays these only after actual durable writer outcome,
    // never from provider counts or ACK alone.
    pub published_originals:u32,
    pub content_aliases:u32,
    pub recovered_receipts:u32,
    pub failed:u32,
    pub reported_stage_bytes:u64,
    pub staged_bytes:u64,
    pub committed_bytes:u64,
    pub closed:bool,
    pub enumeration_complete:bool,
    pub failure:Option<FailureClass>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum FailureClass{Protocol,RetryableTransport,StaleOrCancelled,ProviderCount,ProviderPage,ProviderFetch,ProviderRefused,Authentication,LocalDisk,NativeVerification}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct PageReceipt{pub scanned_assets:u32,pub planned_resources:u16,pub finality:Finality}
/// Worker claim only. This cannot be used as a verified archive resource.
#[derive(Clone,PartialEq,Eq)]
pub struct FetchProof{ticket:Ticket,sha:[u8;32]}
impl FetchProof{
    pub fn ticket(&self)->&Ticket{&self.ticket}
    pub fn reported_sha256(&self)->[u8;32]{self.sha}
}
#[derive(Default)]
pub(super) struct State{
    source:Option<SourceScope>,pages:u8,rank:u32,finality:Option<Finality>,
    tokens:HashSet<[u8;32]>,assets:HashSet<[u8;32]>,pending:VecDeque<Ticket>,
    fetched:Option<FetchProof>,verified:bool,progress:Progress,
    resume_decided:bool,expected_boundary:Option<[u8;32]>,checkpoint:Option<Checkpoint>,
    #[cfg(feature="experimental-cloud-v4-session-wire")]
    restored_source:Option<[[u8;32];3]>,
    #[cfg(feature="experimental-cloud-v4-session-wire")]
    save_attempted:bool,
}
fn word<const N:usize>(b:&[u8],offset:usize)->[u8;N]{b[offset..offset+N].try_into().expect("validated frame")}
fn nonzero(b:[u8;32])->Result<[u8;32],Error>{if b==[0;32]{Err(Error::Protocol)}else{Ok(b)}}
fn role(v:u8)->Result<Role,Error>{Ok(match v{1=>Role::Still,2=>Role::Video,3=>Role::LiveMotion,_=>return Err(Error::Protocol)})}
fn uti(v:u8)->Result<Uti,Error>{Ok(match v{1=>Uti::Jpeg,2=>Uti::Png,3=>Uti::Heic,4=>Uti::Heif,5=>Uti::QuickTime,6=>Uti::Mpeg4,_=>return Err(Error::Protocol)})}
fn ticket(p:&[u8],source:&SourceScope)->Result<Ticket,Error>{
    if !matches!(p.len(),172|184)||p[170..172]!=[0,0]{return Err(Error::Protocol)}
    let capture_utc_ms=if p.len()==172{None}else{
        let ms=i64::from_le_bytes(word(p,172));
        if p[181..]!=[0;3]{return Err(Error::Protocol)}
        match p[180]{0 if ms==0=>None,1 if (-62135596800000..253402300800000).contains(&ms)=>Some(ms),_=>return Err(Error::Protocol)}
    };
    let size=u64::from_le_bytes(word(p,160));let role=role(p[168])?;let uti=uti(p[169])?;
    if size==0||size>MAX_RESOURCE||!matches!((role,uti),(Role::Still,Uti::Jpeg|Uti::Png|Uti::Heic|Uti::Heif)|(Role::Video,Uti::QuickTime|Uti::Mpeg4)|(Role::LiveMotion,Uti::QuickTime)){return Err(Error::Protocol)}
    Ok(Ticket{source:source.clone(),token:nonzero(word(p,0))?,asset:nonzero(word(p,32))?,
        master:nonzero(word(p,64))?,generation:nonzero(word(p,96))?,signed_url_grant:nonzero(word(p,128))?,size,role,uti,capture_utc_ms})
}
// An unavailable logical asset conveys no ticket or file authority. Only
// the exact opaque identity can participate in a settled page boundary.
struct UnavailableAsset{offset:u8,reason:u8,asset:[u8;32],master:[u8;32],generation:[u8;32]}
impl UnavailableAsset{
    fn boundary(&self,key:&[u8;32],s:&SourceScope,rank:u32)->[u8;32]{
        let line=format!(r#"["unavailable-v1","{}","{}","{}",{},"{}","{}","{}",{}]"#,
            hex(&s.account),hex(&s.library),hex(&s.zone),rank,hex(&self.asset),hex(&self.master),hex(&self.generation),self.reason);
        mac(key,line.as_bytes())
    }
}
fn page_header(p:&[u8],state:&State)->Result<(u16,u16,Finality,Vec<UnavailableAsset>),Error>{
    if p.len()<12||p[10..12]!=[0,0]||p.len()!=12+98*usize::from(p[9]){return Err(Error::Protocol)}
    let count=state.source.as_ref().ok_or(Error::Protocol)?.count;
    let start=u32::from_le_bytes(word(p,0));let rows=u16::from_le_bytes(word(p,4));
    let n=u16::from_le_bytes(word(p,6));
    let end=u64::from(start)+u64::from(rows);
    let f=match p[8]{1=>Finality::More,2=>Finality::Complete,3=>Finality::Budget,_=>return Err(Error::Protocol)};
    let offered=rows.checked_sub(u16::from(p[9])).ok_or(Error::Protocol)?;
    if start!=state.rank||rows>MAX_PAGE_ASSETS||n>MAX_TICKETS||n<offered||n>2*offered||end>count||
        (rows==0&&!(count==0&&state.pages==0&&f==Finality::Complete))||
        match f{Finality::Complete=>end!=count,Finality::More=>end>=count||state.pages+1>=MAX_PAGES,
            Finality::Budget=>end>=count||state.pages+1!=MAX_PAGES}
    {return Err(Error::Protocol)}
    let mut gaps=Vec::<UnavailableAsset>::new();
    for entry in p[12..].chunks_exact(98){
        let g=UnavailableAsset{offset:entry[0],reason:entry[1],asset:nonzero(word(entry,2))?,
            master:nonzero(word(entry,34))?,generation:nonzero(word(entry,66))?};
        if u16::from(g.offset)>=rows||!(1..=5).contains(&g.reason)||state.assets.contains(&g.asset)||
            gaps.iter().any(|x|x.offset>=g.offset||x.asset==g.asset){return Err(Error::Protocol)}
        gaps.push(g);
    }
    Ok((rows,n,f,gaps))
}
fn validate_group(tickets:&[Ticket],rows:u16,state:&State)->Result<(),Error>{
    let mut previous=None;let mut previous_date=None;let mut tokens=HashSet::new();let mut groups:HashMap<[u8;32],(Option<([u8;32],Role)>,Option<[u8;32]>)>=HashMap::new();
    for t in tickets{
        if state.tokens.contains(&t.token)||!tokens.insert(t.token)||state.assets.contains(&t.asset){return Err(Error::Protocol)}
        if previous!=Some(t.asset)&&groups.contains_key(&t.asset){return Err(Error::Protocol)}
        if previous==Some(t.asset)&&previous_date!=t.capture_utc_ms{return Err(Error::Protocol)}
        previous=Some(t.asset);previous_date=t.capture_utc_ms;let group=groups.entry(t.asset).or_default();
        match t.role {
            Role::Still|Role::Video=>{if group.0.replace((t.master,t.role)).is_some(){return Err(Error::Protocol)}}
            Role::LiveMotion=>{if group.0!=Some((t.master,Role::Still))||group.1.replace(t.master).is_some(){return Err(Error::Protocol)}}
        }
    }
    if groups.len()!=usize::from(rows){return Err(Error::Protocol)}
    for (_, (primary,motion)) in groups{
        let Some((master,role))=primary else{return Err(Error::Protocol)};
        if let Some(m)=motion{if m!=master||role!=Role::Still{return Err(Error::Protocol)}}
    }
    Ok(())
}
fn ok_ack(kind:u8,p:&[u8],t:&Ticket,decision:u8)->bool{
    kind==26&&p.len()==36&&p[..32]==t.token&&p[32]==decision&&p[33..]==[0,0,0]
}
fn provider_refusal(kind:u8,p:&[u8],request:u8)->Option<FailureClass>{
    if kind!=7||p.len()!=24||p[0]!=3||!p[3..].iter().all(|&x|x==0){return None}
    match (request,p[1],p[2]){
        (20,9,37)=>Some(FailureClass::ProviderCount),
        (22,9,42)=>Some(FailureClass::ProviderPage),
        (27,4,10)=>Some(FailureClass::ProviderFetch),
        _=>None,
    }
}

impl<P:PrivatePipe> Session<P>{
    /// Actual native factory still has no V4 package pin; this constructor
    /// reuses the same private pipe contract and exact held-child PID.
    pub(crate) fn connect_v4(pipe:P,grant:Grant,pid:u32)->Result<Self,Error>{
        Self::new_grant(pipe,SessionGrant::V4(grant),pid)
    }
    pub(crate) fn v4_progress(&self)->Progress{self.v4.as_ref().map(|s|s.progress).unwrap_or_default()}
    fn current_v4(&self)->Result<&State,Error>{
        if !self.authenticated||self.failed||self.proof_done{return Err(Error::Protocol)}
        self.v4.as_ref().ok_or(Error::Protocol)
    }
    fn current_ticket(&self,t:&Ticket)->Result<(),Error>{
        let state=self.current_v4()?;
        if state.pending.front()!=Some(t){return Err(Error::Protocol)}
        Ok(())
    }
    pub(crate) fn v4_abort(&mut self,class:FailureClass){
        if let Some(s)=self.v4.as_mut(){
            if s.progress.failure.is_none(){
                if !s.pending.is_empty(){s.progress.failed+=1;}
                s.progress.failure=Some(class);
            }
        }
        if !self.failed{self.failed=true;self.pipe.terminate();}
    }
    fn protect<T>(&mut self,r:Result<T,Error>)->Result<T,Error>{
        if let Err(e)=&r{
            let class=match e{Error::Grant|Error::Protocol=>FailureClass::Protocol,Error::Transport=>FailureClass::RetryableTransport,
                Error::Stale|Error::Cancelled=>FailureClass::StaleOrCancelled,Error::Refused=>FailureClass::ProviderRefused,
                Error::AuthenticationPhase(_)=>FailureClass::Authentication};
            self.v4_abort(class);
        }
        r
    }
    fn provider_error(&mut self,kind:u8,p:&[u8],request:u8)->Result<(),Error>{
        if let Some(class)=provider_refusal(kind,p,request){self.v4_abort(class);return Err(Error::Refused)}
        Ok(())
    }
    pub(crate) fn v4_source(&mut self,mut authorized:impl FnMut()->bool)->Result<SourceScope,Error>{
        let result=(||{
            if self.current_v4()?.source.is_some(){return Err(Error::Protocol)}
            if !authorized(){return Err(Error::Stale)}
            self.send(20,&[])?;let (kind,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            self.provider_error(kind,&p,20)?;
            if kind!=21||p.len()!=104{return Err(Error::Protocol)}
            let count=u64::from_le_bytes(word(&p,96));
            if count>MAX_COUNT{return Err(Error::Protocol)}
            let SessionGrant::V4(g)=&self.grant else{return Err(Error::Protocol)};
            let source=SourceScope{operation:g.operation,epoch:g.epoch,account:nonzero(word(&p,0))?,
                library:nonzero(word(&p,32))?,zone:nonzero(word(&p,64))?,count};
            let state=self.v4.as_mut().ok_or(Error::Protocol)?;
            #[cfg(feature="experimental-cloud-v4-session-wire")]
            if state.restored_source.is_some_and(|expected|expected!=[source.account,source.library,source.zone]){
                return Err(Error::Grant);
            }
            state.progress.library_count=Some(count);state.source=Some(source.clone());Ok(source)
        })();
        self.protect(result)
    }
    /// A checkpoint is only a continuation hint. The native owner loads it
    /// from its exact archive/binding/epoch storage, never from renderer.
    /// The provider revalidates the prior boundary before accepting rank.
    pub(crate) fn v4_resume(&mut self,checkpoint:&Checkpoint,mut authorized:impl FnMut()->bool)->Result<u32,Error>{
        let result=(||{
            let s=self.current_v4()?;
            if s.resume_decided||s.pages!=0{return Err(Error::Protocol)}
            let scope=s.source.as_ref().ok_or(Error::Protocol)?;
            let SessionGrant::V4(grant)=&self.grant else{return Err(Error::Protocol)};
            if !authorized(){return Err(Error::Stale)}
            // Bad stored scope/MAC or already-complete checkpoint starts a fresh audit.
            if !checkpoint.exact_scope(scope)||!checkpoint.valid_mac(&grant.key)||checkpoint.at_end(){
                let s=self.v4.as_mut().ok_or(Error::Protocol)?;s.resume_decided=true;s.progress.restarted=true;return Ok(0)
            }
            self.send(31,checkpoint.as_bytes())?;let (kind,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            if kind==40{
                if p.len()!=1||!(6..=15).contains(&p[0]){return Err(Error::Protocol)}
                self.v4.as_mut().ok_or(Error::Protocol)?.progress.page_reason=p[0];
                self.v4_abort(FailureClass::ProviderPage);
                return Err(Error::Refused)
            }
            if kind!=32||p.len()!=8||p[1..4]!=[0;3]{return Err(Error::Protocol)}
            let rank=u32::from_le_bytes(word(&p,4));
            if !matches!((p[0],rank),(2,0))&&!(p[0]==1&&rank==checkpoint.rank()){return Err(Error::Protocol)}
            let s=self.v4.as_mut().ok_or(Error::Protocol)?;
            s.resume_decided=true;s.rank=rank;s.progress.resumed_from=rank;s.progress.next_rank=rank;s.progress.restarted=rank==0;
            Ok(rank)
        })();self.protect(result)
    }
    /// Native storage may copy this only under the same live binding/epoch.
    /// It is set solely after all tickets in a nonempty page are settled+ACKed.
    pub(crate) fn v4_checkpoint(&self)->Option<Checkpoint>{
        self.current_v4().ok()?.checkpoint.clone()
    }
    fn accept_checkpoint(&mut self,mut authorized:impl FnMut()->bool)->Result<(),Error>{
        let s=self.current_v4()?;
        let expected=s.expected_boundary.ok_or(Error::Protocol)?;
        let rank=s.rank;let source=s.source.clone().ok_or(Error::Protocol)?;
        if !authorized(){return Err(Error::Stale)}
        let (kind,p)=self.receive()?;
        if !authorized(){return Err(Error::Stale)}
        if kind!=33||p.len()!=172{return Err(Error::Protocol)}
        let c=Checkpoint::from_storage(word(&p,0)).ok_or(Error::Protocol)?;
        let SessionGrant::V4(grant)=&self.grant else{return Err(Error::Protocol)};
        if !c.exact_scope(&source)||!c.valid_mac(&grant.key)||c.rank()!=rank||c.0[108..140]!=expected{return Err(Error::Protocol)}
        let s=self.v4.as_mut().ok_or(Error::Protocol)?;
        s.expected_boundary=None;s.progress.next_rank=rank;s.checkpoint=Some(c);Ok(())
    }
    pub(crate) fn v4_page(&mut self,mut authorized:impl FnMut()->bool)->Result<PageReceipt,Error>{
        let result=(||{
            let state=self.current_v4()?;
            if state.pages>=MAX_PAGES||!state.pending.is_empty()||state.fetched.is_some()||state.expected_boundary.is_some()||
                matches!(state.finality,Some(Finality::Complete|Finality::Budget)){return Err(Error::Protocol)}
            let source=state.source.clone().ok_or(Error::Protocol)?;
            if !authorized(){return Err(Error::Stale)}
            self.send(22,&[])?;let (kind,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            if kind==40{
                if p.len()!=1||!(6..=15).contains(&p[0]){return Err(Error::Protocol)}
                self.v4.as_mut().ok_or(Error::Protocol)?.progress.page_reason=p[0];
                self.v4_abort(FailureClass::ProviderPage);
                return Err(Error::Refused)
            }
            self.provider_error(kind,&p,22)?;
            if kind!=23{return Err(Error::Protocol)}
            let (rows,n,finality,gaps)=page_header(&p,self.current_v4()?)?;
            let mut tickets=Vec::with_capacity(usize::from(n));
            for _ in 0..n{
                if !authorized(){return Err(Error::Stale)}
                let (kind,p)=self.receive()?;
                if kind!=24{return Err(Error::Protocol)}
                tickets.push(ticket(&p,&source)?);
            }
            if !authorized(){return Err(Error::Stale)}
            validate_group(&tickets,rows-gaps.len() as u16,self.current_v4()?)?;
            if tickets.iter().any(|t|gaps.iter().any(|g|g.asset==t.asset)){return Err(Error::Protocol)}
            let SessionGrant::V4(grant)=&self.grant else{return Err(Error::Protocol)};
            let current_rank=self.current_v4()?.rank;
            let expected_boundary=if rows==0{None}else{
                let rank=current_rank+u32::from(rows)-1;
                Some(match gaps.last().filter(|g|u16::from(g.offset)+1==rows){
                    Some(g)=>g.boundary(&grant.key,&source,rank),
                    None=>boundary(&grant.key,&source,rank,&tickets)?,
                })
            };
            let s=self.v4.as_mut().ok_or(Error::Protocol)?;
            s.pages+=1;s.rank+=u32::from(rows);s.finality=Some(finality);s.resume_decided=true;s.expected_boundary=expected_boundary;
            s.progress.scanned_assets+=u32::from(rows);s.progress.planned_resources+=u32::from(n);
            s.progress.unavailable_assets+=gaps.len() as u32;
            for gap in gaps{
                s.progress.unavailable_by_reason[usize::from(gap.reason-1)]+=1;
                if s.progress.page_reason==0{s.progress.page_reason=gap.reason}
                s.assets.insert(gap.asset);
            }
            for t in tickets{s.tokens.insert(t.token);s.assets.insert(t.asset);s.pending.push_back(t);}
            let scanned_assets=s.rank;
            if n==0&&rows>0{self.accept_checkpoint(&mut authorized)?;}
            Ok(PageReceipt{scanned_assets,planned_resources:n,finality})
        })();
        self.protect(result)
    }
    pub(crate) fn v4_next_ticket(&self)->Option<Ticket>{self.current_v4().ok()?.pending.front().cloned()}
    /// Native caller is responsible for an exact durable archive reverified
    /// receipt before invoking this method. A provider claim is insufficient.
    pub(crate) fn v4_skip(&mut self,t:&Ticket,local_sha:[u8;32],authorized:impl FnMut()->bool)->Result<(),Error>{
        if local_sha==[0;32]{return self.protect(Err(Error::Grant))}
        let mut payload=t.token.to_vec();payload.extend(local_sha);
        self.v4_settle(t,25,&payload,1,authorized)
    }
    pub(crate) fn v4_defer(&mut self,t:&Ticket,reason:DeferReason,authorized:impl FnMut()->bool)->Result<(),Error>{
        let mut payload=t.token.to_vec();payload.extend([reason as u8,0,0,0]);
        self.v4_settle(t,30,&payload,2,authorized)
    }
    pub(crate) fn v4_fetch(&mut self,t:&Ticket,mut authorized:impl FnMut()->bool)->Result<Option<FetchProof>,Error>{
        let result=(||{
            self.current_ticket(t)?;
            if !t.supported_stage()||self.current_v4()?.fetched.is_some(){return Err(Error::Grant)}
            if !authorized(){return Err(Error::Stale)}
            self.send(27,&t.token)?;let (kind,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            if kind==41{
                if p.as_slice()!=t.token{return Err(Error::Protocol)}
                return Ok(None)
            }
            self.provider_error(kind,&p,27)?;
            if kind!=28||p.len()!=104||p[..32]!=t.token||u64::from_le_bytes(word(&p,32))!=t.size||
                p[72..]!=t.signed_url_grant{return Err(Error::Protocol)}
            let proof=FetchProof{ticket:t.clone(),sha:nonzero(word(&p,40))?};
            let s=self.v4.as_mut().ok_or(Error::Protocol)?;
            s.progress.reported_staged+=1;s.progress.reported_stage_bytes+=t.size;s.fetched=Some(proof.clone());Ok(Some(proof))
        })();
        self.protect(result)
    }
    /// Native factory calls only after exact held staged file was independently
    /// hashed. A worker report alone cannot advance the verified stage count.
    pub(crate) fn v4_mark_local_verified(&mut self,proof:&FetchProof,local_sha:[u8;32])->Result<(),Error>{
        let result=(||{
            let s=self.current_v4()?;
            if s.verified||s.fetched.as_ref()!=Some(proof)||local_sha!=proof.sha||local_sha==[0;32]{return Err(Error::Grant)}
            let s=self.v4.as_mut().ok_or(Error::Protocol)?;
            s.verified=true;s.progress.staged+=1;s.progress.staged_bytes+=proof.ticket.size;Ok(())
        })();
        self.protect(result)
    }
    /// Commit only after native exact held bytes and durable publication are
    /// independently verified. ACK is protocol progress, not archive proof.
    pub(crate) fn v4_commit(&mut self,proof:&FetchProof,verified_sha:[u8;32],authorized:impl FnMut()->bool)->Result<(),Error>{
        if verified_sha!=proof.sha||verified_sha==[0;32]||!self.current_v4().is_ok_and(|s|s.verified&&s.fetched.as_ref()==Some(proof)){
            return self.protect(Err(Error::Grant))
        }
        let mut payload=proof.ticket.token.to_vec();payload.extend(verified_sha);
        self.v4_settle(&proof.ticket,29,&payload,3,authorized)
    }
    fn v4_settle(&mut self,t:&Ticket,kind:u8,payload:&[u8],decision:u8,mut authorized:impl FnMut()->bool)->Result<(),Error>{
        let result=(||{
            self.current_ticket(t)?;
            if (decision==3)!=self.current_v4()?.fetched.is_some(){return Err(Error::Protocol)}
            if !authorized(){return Err(Error::Stale)}
            self.send(kind,payload)?;let (reply,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            if !ok_ack(reply,&p,t,decision){return Err(Error::Protocol)}
            let s=self.v4.as_mut().ok_or(Error::Protocol)?;
            s.pending.pop_front();s.fetched=None;s.verified=false;
            match decision{1=>s.progress.skipped_saved+=1,2=>{
                s.progress.deferred+=1;
                match payload[32]{1=>s.progress.deferred_unsupported+=1,2=>s.progress.deferred_scope+=1,3=>s.progress.deferred_unavailable+=1,_=>return Err(Error::Protocol)}
            },
                3=>{s.progress.committed+=1;s.progress.committed_bytes+=t.size},_=>return Err(Error::Protocol)}
            if s.pending.is_empty(){self.accept_checkpoint(&mut authorized)?;}
            Ok(())
        })();
        self.protect(result)
    }
    pub(crate) fn v4_close(&mut self,mut authorized:impl FnMut()->bool)->Result<Progress,Error>{
        let result=(||{
            let s=self.current_v4()?;
            if !s.pending.is_empty()||s.fetched.is_some()||s.expected_boundary.is_some()||!matches!(s.finality,Some(Finality::Complete|Finality::Budget)){return Err(Error::Protocol)}
            if !authorized(){return Err(Error::Stale)}
            self.send(14,&[])?;self.expect_proof_result(6,7,0)?;
            if self.pipe.wait_exit()?!=0||!authorized(){return Err(Error::Stale)}
            let s=self.v4.as_mut().ok_or(Error::Protocol)?;
            s.progress.closed=true;
            // Complete means only provider enumeration reached its count.
            // Deferred/failed are not archived and never counted committed.
            s.progress.reached_provider_end=s.finality==Some(Finality::Complete);
            s.progress.enumeration_complete=s.progress.reached_provider_end&&s.progress.resumed_from==0;
            self.proof_done=true;Ok(s.progress)
        })();
        self.protect(result)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::cloud_owner_wire::{Mode,SecretPayload};
    use sha2::{Digest,Sha256};
    use std::io::{Cursor,Read};
    const OP:[u8;32]=[7;32];const KEY:[u8;32]=[8;32];const PID:u32=1234;
    struct Pipe{input:Cursor<Vec<u8>>,output:Vec<u8>,killed:bool}
    impl PrivatePipe for Pipe{
        fn read_exact(&mut self,b:&mut[u8])->Result<(),Error>{self.input.read_exact(b).map_err(|_|Error::Transport)}
        fn write_all(&mut self,b:&[u8])->Result<(),Error>{self.output.extend(b);Ok(())}
        fn wait_exit(&mut self)->Result<u32,Error>{Ok(0)}
        fn terminate(&mut self){self.killed=true}
    }
    fn frame(out:&mut Vec<(u8,Vec<u8>)>,kind:u8,p:Vec<u8>){out.push((kind,p))}
    fn result(status:u8,state:u8,phase:u8)->Vec<u8>{let mut p=vec![0;24];p[..3].copy_from_slice(&[status,state,phase]);p}
    fn auth()->Vec<(u8,Vec<u8>)>{
        let mut out=Vec::new();let mut ack=OP.to_vec();ack.extend(PID.to_le_bytes());
        frame(&mut out,2,ack);frame(&mut out,4,vec![1]);frame(&mut out,7,result(1,2,1));out
    }
    fn checkpoint_payload(scope:&SourceScope,rank:u32,tickets:&[Ticket])->Vec<u8>{
        let mut c=[0u8;172];
        c[..32].copy_from_slice(&scope.account);c[32..64].copy_from_slice(&scope.library);c[64..96].copy_from_slice(&scope.zone);
        c[96..104].copy_from_slice(&scope.count.to_le_bytes());c[104..108].copy_from_slice(&rank.to_le_bytes());
        c[108..140].copy_from_slice(&boundary(&KEY,scope,rank-1,tickets).unwrap());
        let m=checkpoint_mac(&KEY,&c);c[140..].copy_from_slice(&m);c.to_vec()
    }
    // Existing fixture transcripts include the new mandatory page checkpoint
    // only after the final ACK. Invalid tickets never fabricate one.
    fn session(frames:Vec<(u8,Vec<u8>)>)->Session<Pipe>{
        let mut scope=None;let mut rank=0;let mut expected=0;let mut tickets=Vec::new();let mut receipts=0;
        let mut out=Vec::new();
        for (k,p) in frames{
            match k{
                21=>scope=Some(SourceScope{operation:OP,epoch:1,account:word(&p,0),library:word(&p,32),zone:word(&p,64),count:u64::from_le_bytes(word(&p,96))}),
                23=>{rank=u32::from_le_bytes(word(&p,0))+u32::from(u16::from_le_bytes(word(&p,4)));
                    expected=usize::from(u16::from_le_bytes(word(&p,6)));tickets.clear();receipts=0;},
                24=>{if let Some(s)=scope.as_ref(){if let Ok(t)=ticket(&p,s){tickets.push(t);}}},
                26=>receipts+=1,
                _=>{}
            }
            out.push((k,p));
            if k==26&&receipts==expected&&expected>0&&tickets.len()==expected{
                out.push((33,checkpoint_payload(scope.as_ref().unwrap(),rank,&tickets)));
            }
        }
        raw_session(out)
    }
    fn raw_session(frames:Vec<(u8,Vec<u8>)>)->Session<Pipe>{
        let mut bytes=Vec::new();
        for (i,(kind,p)) in frames.into_iter().enumerate(){bytes.extend(b"IPX1");bytes.extend([4,kind,0,0]);bytes.extend(((i+1)as u32).to_le_bytes());bytes.extend((p.len()as u32).to_le_bytes());bytes.extend(p);}
        let mut s=Session::connect_v4(Pipe{input:Cursor::new(bytes),output:vec![],killed:false},Grant::from_native_binding(OP,1,KEY).unwrap(),PID).unwrap();
        s.run(&mut||true,|mode,_|match mode{
            Mode::AppleAccount=>SecretPayload::login(&"synthetic@example.invalid".encode_utf16().collect::<Vec<_>>(),&"fixture-only".encode_utf16().collect::<Vec<_>>()),
            Mode::VerificationCode=>SecretPayload::code(&[49,50,51,52,53,54]),
        }).unwrap();s
    }
    fn source(out:&mut Vec<(u8,Vec<u8>)>,count:u64){let mut p=vec![1;32];p.extend([2;32]);p.extend([3;32]);p.extend(count.to_le_bytes());frame(out,21,p)}
    fn header(out:&mut Vec<(u8,Vec<u8>)>,start:u32,rows:u16,n:u16,f:u8){
        let mut p=start.to_le_bytes().to_vec();p.extend(rows.to_le_bytes());p.extend(n.to_le_bytes());p.extend([f,0,0,0]);frame(out,23,p)
    }
    fn item(out:&mut Vec<(u8,Vec<u8>)>,token:u8,asset:u8,master:u8,role:u8,uti:u8,size:u64){
        let mut p=Vec::new();for x in [token,asset,master,token+30,token+50]{p.extend([x;32]);}
        p.extend(size.to_le_bytes());p.extend([role,uti,0,0]);frame(out,24,p)
    }
    fn ack(out:&mut Vec<(u8,Vec<u8>)>,token:u8,decision:u8){let mut p=vec![token;32];p.extend([decision,0,0,0]);frame(out,26,p)}
    fn proof(out:&mut Vec<(u8,Vec<u8>)>,token:u8,size:u64,sha:[u8;32]){
        let mut p=vec![token;32];p.extend(size.to_le_bytes());p.extend(sha);p.extend([token+50;32]);frame(out,28,p)
    }
    fn end(out:&mut Vec<(u8,Vec<u8>)>){frame(out,7,result(1,6,7))}
    #[test]
    fn unavailable_asset_advances_only_with_opaque_verified_boundary(){
        let mut f=auth();source(&mut f,2);header(&mut f,0,1,0,1);
        let h=&mut f.last_mut().unwrap().1;
        h[9]=1;h.extend([0,3]);h.extend([10;32]);h.extend([11;32]);h.extend([12;32]);
        let scope=fixture_source(OP,1,[1;32],[2;32],[3;32],2);
        let gap=UnavailableAsset{offset:0,reason:3,asset:[10;32],master:[11;32],generation:[12;32]};
        let mut cp=[0;172];
        cp[..32].fill(1);cp[32..64].fill(2);cp[64..96].fill(3);
        cp[96]=2;cp[104]=1;cp[108..140].copy_from_slice(&gap.boundary(&KEY,&scope,0));
        let sig=checkpoint_mac(&KEY,&cp);cp[140..].copy_from_slice(&sig);
        frame(&mut f,33,cp.to_vec());
        header(&mut f,1,1,1,2);item(&mut f,19,20,30,1,1,8);ack(&mut f,19,1);end(&mut f);
        let mut s=session(f.clone());s.v4_source(||true).unwrap();
        assert_eq!(s.v4_page(||true).unwrap().planned_resources,0);
        assert!(s.v4_next_ticket().is_none());assert_eq!(s.v4_checkpoint().unwrap().rank(),1);
        s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();s.v4_skip(&t,[9;32],||true).unwrap();
        let p=s.v4_close(||true).unwrap();assert_eq!((p.next_rank,p.unavailable_assets,p.planned_resources,p.skipped_saved),(2,1,1,1));assert_eq!(p.unavailable_by_reason,[0,0,1,0,0]);
        for (offset,value) in [(12,1),(13,0),(13,6),(14,99)]{
            let mut bad=f.clone();bad.iter_mut().find(|(k,_)|*k==23).unwrap().1[offset]=value;
            let mut s=session(bad);s.v4_source(||true).unwrap();assert!(s.v4_page(||true).is_err());
            assert!(s.v4_checkpoint().is_none());assert!(s.pipe.killed);
        }
    }
    #[test]
    fn mixed_gap_reasons_count_every_validated_object_once(){
        let mut f=auth();source(&mut f,4);header(&mut f,0,4,1,2);
        let h=&mut f.last_mut().unwrap().1;h[9]=3;
        for (offset,reason,asset) in [(0u8,1u8,10u8),(1,3,11),(2,3,12)]{
            h.extend([offset,reason]);h.extend([asset;32]);h.extend([asset+30;32]);h.extend([asset+60;32]);
        }
        item(&mut f,19,20,30,1,1,8);ack(&mut f,19,1);end(&mut f);
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();
        let ticket=s.v4_next_ticket().unwrap();s.v4_skip(&ticket,[9;32],||true).unwrap();
        let p=s.v4_close(||true).unwrap();
        assert_eq!(p.unavailable_assets,3);assert_eq!(p.unavailable_by_reason,[1,0,2,0,0]);assert_eq!(p.page_reason,1);
    }
    #[test]
    fn page_refusal_reason_is_bounded_and_does_not_expire_session(){
        for code in [0,5,6,9,14,15,16,255]{
            let mut f=auth();source(&mut f,5);frame(&mut f,40,vec![code]);let mut s=session(f);
            s.v4_source(||true).unwrap();assert!(s.v4_page(||true).is_err());
            let p=s.v4_progress();
            if (6..=15).contains(&code){assert_eq!(p.page_reason,code);assert_eq!(p.failure,Some(FailureClass::ProviderPage))}
            else{assert_eq!(p.page_reason,0);assert_eq!(p.failure,Some(FailureClass::Protocol))}
        }
    }
    #[test]
    fn v4_exact_paged_skip_fetch_independent_sha_commit_and_clean_exit(){
        let data=b"synthetic fixture bytes";let sha:[u8;32]=Sha256::digest(data).into();
        let mut f=auth();source(&mut f,2);header(&mut f,0,2,2,2);
        item(&mut f,10,20,30,1,1,8);item(&mut f,11,21,31,2,5,data.len()as u64);
        ack(&mut f,10,1);proof(&mut f,11,data.len()as u64,sha);ack(&mut f,11,3);end(&mut f);
        let mut s=session(f);
        // Existing private HELLO framing + derived key only; no raw account.
        assert_eq!(&s.pipe.output[..6],b"IPX1\x04\x01");
        assert_eq!(u32::from_le_bytes(word(&s.pipe.output,12)),72);
        assert_eq!(&s.pipe.output[16..48],&OP);assert_eq!(&s.pipe.output[56..88],&KEY);
        let scope=s.v4_source(||true).unwrap();assert_eq!(scope.library_count(),2);assert_eq!(scope.epoch(),1);
        assert_eq!(s.v4_page(||true).unwrap().finality,Finality::Complete);
        let first=s.v4_next_ticket().unwrap();assert_eq!(first.role(),Role::Still);
        s.v4_skip(&first,[42;32],||true).unwrap();
        let second=s.v4_next_ticket().unwrap();assert_eq!(second.role(),Role::Video);assert_eq!(second.uti(),Uti::QuickTime);
        let p=s.v4_fetch(&second,||true).unwrap().unwrap();assert_eq!(s.v4_progress().reported_staged,1);assert_eq!(s.v4_progress().staged,0);
        let independent:[u8;32]=Sha256::digest(data).into();
        s.v4_mark_local_verified(&p,independent).unwrap();
        s.v4_commit(&p,independent,||true).unwrap();
        let progress=s.v4_close(||true).unwrap();
        assert!(progress.closed&&progress.enumeration_complete);assert_eq!((progress.planned_resources,progress.skipped_saved,progress.staged,progress.committed,progress.failed),(2,1,1,1,0));
        assert_eq!(progress.committed_bytes,data.len()as u64);assert!(s.v4_next_ticket().is_none());
    }
    #[test]
    fn v4_mp4_id6_is_ordinary_video_only(){
        for role in [1,2,3]{
            let mut f=auth();source(&mut f,1);header(&mut f,0,1,1,2);
            item(&mut f,10,20,30,role,6,80);ack(&mut f,10,1);end(&mut f);
            let mut s=session(f);s.v4_source(||true).unwrap();
            if role==2{
                s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();
                assert_eq!(t.uti(),Uti::Mpeg4);assert_eq!(t.role(),Role::Video);
                s.v4_skip(&t,[42;32],||true).unwrap();assert!(s.v4_close(||true).unwrap().closed);
            }else{assert!(s.v4_page(||true).is_err());assert!(s.pipe.killed);}
        }
    }
    #[test]
    fn v4_zero_and_budget_are_not_false_whole_archives(){
        let mut f=auth();source(&mut f,0);header(&mut f,0,0,0,2);end(&mut f);
        let mut s=session(f);s.v4_source(||true).unwrap();assert_eq!(s.v4_page(||true).unwrap().planned_resources,0);
        let p=s.v4_close(||true).unwrap();assert!(p.enumeration_complete);assert_eq!(p.committed,0);
        let mut f=auth();source(&mut f,5);
        for i in 0..4u8{header(&mut f,u32::from(i),1,1,if i==3{3}else{1});item(&mut f,10+i,20+i,30+i,1,1,8);ack(&mut f,10+i,2);}
        end(&mut f);let mut s=session(f);s.v4_source(||true).unwrap();
        for _ in 0..4{s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();s.v4_defer(&t,DeferReason::NotExactPhoneScope,||true).unwrap();}
        let p=s.v4_close(||true).unwrap();assert!(p.closed&&!p.enumeration_complete);assert_eq!((p.deferred,p.deferred_scope,p.committed),(4,4,0));
    }
    #[test]
    fn v4_roles_u64_stage_size_and_group_conflicts(){
        let large=17*1024*1024+1;
        let mut f=auth();source(&mut f,1);header(&mut f,0,1,2,2);
        item(&mut f,10,20,30,1,3,large);item(&mut f,11,20,30,3,5,large);
        ack(&mut f,10,2);ack(&mut f,11,2);end(&mut f);
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();
        for role in [Role::Still,Role::LiveMotion]{let t=s.v4_next_ticket().unwrap();assert_eq!(t.role(),role);assert_eq!(t.size(),large);assert!(t.supported_stage());s.v4_defer(&t,DeferReason::Unavailable,||true).unwrap();}
        assert_eq!(s.v4_close(||true).unwrap().deferred_unavailable,2);
        // Duplicate resource token, conflicting role, missing primary,
        // over-budget, or wrong rank all terminate rather than skip.
        for case in 0..5{
            let mut f=auth();source(&mut f,1);
            match case{
                0=>{header(&mut f,0,1,2,2);item(&mut f,10,20,30,1,1,8);item(&mut f,10,20,30,3,5,8);}
                1=>{header(&mut f,0,1,2,2);item(&mut f,10,20,30,2,5,8);item(&mut f,11,20,30,3,5,8);}
                2=>{header(&mut f,0,1,1,2);item(&mut f,10,20,30,3,5,8);}
                3=>{header(&mut f,0,1,1,2);item(&mut f,10,20,30,1,1,MAX_STAGE+1);}
                _=>{header(&mut f,1,1,1,2);item(&mut f,10,20,30,1,1,8);}
            }
            let mut s=session(f);s.v4_source(||true).unwrap();assert!(s.v4_page(||true).is_err());assert!(s.pipe.killed);assert_eq!(s.v4_progress().planned_resources,0);
        }
    }
    #[test]
    fn v4_commit_without_native_rehash_and_replayed_token_fail_closed(){
        let sha=[77;32];let mut f=auth();source(&mut f,1);header(&mut f,0,1,1,2);item(&mut f,10,20,30,1,1,8);proof(&mut f,10,8,sha);
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();
        let p=s.v4_fetch(&t,||true).unwrap().unwrap();assert!(s.v4_commit(&p,sha,||true).is_err());assert!(s.pipe.killed);
        assert_eq!((s.v4_progress().reported_staged,s.v4_progress().staged,s.v4_progress().committed),(1,0,0));
        let mut f=auth();source(&mut f,2);header(&mut f,0,1,1,1);item(&mut f,10,20,30,1,1,8);ack(&mut f,10,1);
        header(&mut f,1,1,1,2);item(&mut f,10,21,31,1,1,8);
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();s.v4_skip(&t,sha,||true).unwrap();
        assert!(s.v4_page(||true).is_err());assert!(s.pipe.killed);assert_eq!(s.v4_progress().committed,0);
    }
    #[test]
    fn exact_unavailable_media_needs_native_defer_and_never_counts_as_staged(){
        for id in [10,11]{
            let mut f=auth();source(&mut f,2);header(&mut f,0,2,2,2);
            item(&mut f,10,20,30,1,1,8);item(&mut f,11,21,31,1,1,8);
            frame(&mut f,41,vec![id;32]);ack(&mut f,10,2);ack(&mut f,11,1);
            let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();
            let t=s.v4_next_ticket().unwrap();let got=s.v4_fetch(&t,||true);
            if id!=10{assert!(got.is_err());assert!(s.pipe.killed);continue}
            assert!(got.unwrap().is_none());assert_eq!(s.v4_progress().deferred,0);
            s.v4_defer(&t,DeferReason::Unavailable,||true).unwrap();
            let second=s.v4_next_ticket().unwrap();s.v4_skip(&second,[42;32],||true).unwrap();
            let p=s.v4_progress();assert_eq!((p.deferred_unavailable,p.skipped_saved,p.staged,p.committed),(1,1,0,0));
        }
    }
    #[test]
    fn v4_fixed_failures_and_cancel_never_publish(){
        let mut f=auth();frame(&mut f,7,result(3,9,37));let mut s=session(f);assert!(s.v4_source(||true).is_err());assert_eq!(s.v4_progress().failure,Some(FailureClass::ProviderCount));
        let mut f=auth();source(&mut f,1);frame(&mut f,7,result(3,9,42));let mut s=session(f);s.v4_source(||true).unwrap();assert!(s.v4_page(||true).is_err());assert_eq!(s.v4_progress().failure,Some(FailureClass::ProviderPage));
        let mut f=auth();source(&mut f,1);header(&mut f,0,1,1,2);item(&mut f,10,20,30,1,1,8);frame(&mut f,7,result(3,4,10));
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();
        assert!(s.v4_fetch(&t,||true).is_err());assert_eq!(s.v4_progress().failure,Some(FailureClass::ProviderFetch));assert_eq!(s.v4_progress().committed,0);
        let mut f=auth();source(&mut f,1);header(&mut f,0,1,1,2);item(&mut f,10,20,30,1,1,8);
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();
        assert!(s.v4_skip(&t,[42;32],||false).is_err());assert_eq!(s.v4_progress().failure,Some(FailureClass::StaleOrCancelled));assert!(s.pipe.killed);assert_eq!(s.v4_progress().skipped_saved,0);
    }
    fn resume_reply(rank:u32)->Vec<u8>{
        let mut p=vec![if rank==0{2}else{1},0,0,0];p.extend(rank.to_le_bytes());p
    }
    #[test]
    fn v4_resume_150_assets_across_three_jobs_reaches_end_without_false_global_snapshot(){
        let mut saved=None;let mut rank=0;let mut total=0;
        for job in 0..3{
            let mut f=auth();source(&mut f,150);
            if rank>0{frame(&mut f,32,resume_reply(rank));}
            let start=rank;
            for page in 0..4{
                let rows=(150-rank).min(16)as u16;
                if rows==0{break}
                let finality=if rank+u32::from(rows)==150{2}else if page==3{3}else{1};
                header(&mut f,rank,rows,rows,finality);
                for i in 0..rows{let n=(rank+u32::from(i)+1)as u8;item(&mut f,n,n,n,1,1,8);}
                for i in 0..rows{let n=(rank+u32::from(i)+1)as u8;ack(&mut f,n,1);}
                rank+=u32::from(rows);
            }
            end(&mut f);let mut s=session(f);s.v4_source(||true).unwrap();
            if let Some(c)=saved.as_ref(){assert_eq!(s.v4_resume(c,||true).unwrap(),start);}
            loop{
                let page=s.v4_page(||true).unwrap();
                while let Some(t)=s.v4_next_ticket(){let before=s.v4_checkpoint();s.v4_skip(&t,[42;32],||true).unwrap();
                    if s.v4_next_ticket().is_some(){assert_eq!(before.as_ref().map(Checkpoint::rank),s.v4_checkpoint().as_ref().map(Checkpoint::rank));}}
                saved=s.v4_checkpoint();
                if page.finality!=Finality::More{break}
            }
            let p=s.v4_close(||true).unwrap();assert_eq!(p.resumed_from,start);assert_eq!(p.next_rank,rank);
            assert_eq!(p.scanned_assets,rank-start);assert_eq!(p.skipped_saved,p.scanned_assets);total+=p.scanned_assets;
            assert_eq!(p.reached_provider_end,job==2);assert!(!p.enumeration_complete);
        }
        assert_eq!(total,150);assert!(saved.unwrap().at_end());
    }
    #[test]
    fn v4_checkpoint_vectors_revalidate_or_restart_and_no_torn_advance(){
        let mut f=auth();source(&mut f,5);header(&mut f,0,1,1,1);item(&mut f,10,20,30,1,1,8);ack(&mut f,10,1);
        let mut s=session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();
        assert!(s.v4_checkpoint().is_none());let t=s.v4_next_ticket().unwrap();s.v4_skip(&t,[42;32],||true).unwrap();
        let c=s.v4_checkpoint().unwrap();assert_eq!(hex(&c.0[108..140]),"0df5a518c7d6799f7d9934e82faf453a633237fab0283fa312f2029bfe2d2b97");
        assert_eq!(hex(&c.0[140..]),"0de2cc1a43a182e0321606c9692b3b5f736901b46dc253a139b5bb5bcecc2cb8");
        for mode in 0..4{
            let mut f=auth();source(&mut f,if mode==1{6}else{5});
            let mut cp=c.clone();if mode==2{cp.0[141]^=1;}
            if mode==0{frame(&mut f,32,resume_reply(0));}
            if mode==3{frame(&mut f,32,resume_reply(2));}
            let mut s=session(f);s.v4_source(||true).unwrap();
            if mode==3{assert!(s.v4_resume(&cp,||true).is_err());assert!(s.pipe.killed);}
            else{assert_eq!(s.v4_resume(&cp,||true).unwrap(),0);assert!(s.v4_progress().restarted)}
        }
        let mut f=auth();source(&mut f,5);header(&mut f,0,1,1,1);item(&mut f,10,20,30,1,1,8);ack(&mut f,10,1);
        let mut bad=c.0;bad[108]^=1;let hash=checkpoint_mac(&KEY,&bad);bad[140..].copy_from_slice(&hash);
        frame(&mut f,33,bad.to_vec());
        let mut s=raw_session(f);s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();let t=s.v4_next_ticket().unwrap();
        assert!(s.v4_skip(&t,[42;32],||true).is_err());assert!(s.pipe.killed);assert_eq!(s.v4_progress().next_rank,0);
    }

    #[test]
    fn v4_capture_date_exact_asset_utc_and_legacy_unknown(){
        let scope=fixture_source(OP,1,[1;32],[2;32],[3;32],1);
        let mut f=Vec::new();item(&mut f,10,20,30,1,1,8);
        let legacy=f[0].1.clone();assert_eq!(ticket(&legacy,&scope).unwrap().capture_utc_ms(),None);
        for (ms,known,ok) in [(-86400000i64,1,true),(0,1,true),(0,0,true),(1,0,false),(-62135596800001,1,false),(253402300800000,1,false),(1,2,false)]{
            let mut payload=legacy.clone();payload.extend(ms.to_le_bytes());payload.extend([known,0,0,0]);
            let parsed=ticket(&payload,&scope);
            assert_eq!(parsed.is_ok(),ok);
            if let Ok(t)=parsed{assert_eq!(t.capture_utc_ms(),if known==1{Some(ms)}else{None})}
        }
        let mut a=legacy; a.extend(10i64.to_le_bytes());a.extend([1,0,0,0]);
        let first=ticket(&a,&scope).unwrap();
        let mut f=Vec::new();item(&mut f,11,20,30,3,5,9);
        let mut b=f[0].1.clone();b.extend(11i64.to_le_bytes());b.extend([1,0,0,0]);
        let second=ticket(&b,&scope).unwrap();
        assert!(validate_group(&[first.clone(),second],1,&State::default()).is_err());
        b[172..180].copy_from_slice(&10i64.to_le_bytes());
        assert!(validate_group(&[first,ticket(&b,&scope).unwrap()],1,&State::default()).is_ok());
    }

}
