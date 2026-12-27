//! Bounded redacted technical journal. No identifiers, paths, strings from
//! provider, or secret material can enter the typed record.
use crate::{cloud_worker_factory::Error,cloud_owner_wire::v4::{Progress,FailureClass}};
const LEGACY:&str="utc\tphase\terror\tauth_phase\tfailure\tremember_save\tlibrary\tscanned\tresumed\tnext\tplanned\tskipped\tdeferred\tcommitted\tpublished\tfailed\n";
const PREVIOUS:&str="utc\tphase\terror\tauth_phase\tfailure\tremember_save\tlibrary\tscanned\tresumed\tnext\tplanned\tskipped\tdeferred\tcommitted\tpublished\tfailed\tsave_reason\tpage_reason\tunavailable_assets\n";
const PREVIOUS_23:&str="utc\tphase\terror\tauth_phase\tfailure\tremember_save\tlibrary\tscanned\tresumed\tnext\tplanned\tskipped\tdeferred\tcommitted\tpublished\tfailed\tsave_reason\tpage_reason\tunavailable_assets\tdeferred_reason_known\tdeferred_unsupported\tdeferred_scope\tdeferred_unavailable\n";
const HEADER:&str="utc\tphase\terror\tauth_phase\tfailure\tremember_save\tlibrary\tscanned\tresumed\tnext\tplanned\tskipped\tdeferred\tcommitted\tpublished\tfailed\tsave_reason\tpage_reason\tunavailable_assets\tdeferred_reason_known\tdeferred_unsupported\tdeferred_scope\tdeferred_unavailable\tgap_reason_known\tgap_missing_master\tgap_alternate_resource\tgap_unsupported_type\tgap_unusable_original\tgap_incomplete_motion\n";
pub(crate) const MAX_BYTES:usize=16*1024;
const LIMIT:usize=48;
#[derive(Clone,Copy)]
pub struct Entry{utc:u64,phase:u8,error:u8,auth_phase:u8,failure:u8,remember_save:u8,counts:[u64;23]}
fn error_code(e:Error)->(u8,u8,u8){
    use Error::*;
    // phase: 1 completed, 2 partial, 3 retry, 4 authentication/session issue,
    // 5 stale/cancel, 6 local/archive, 7 refusal/protocol error.
    match e{
        Package=>(6,1,0),PackagePin=>(6,2,0),ScratchBase=>(6,3,0),ScratchCopy=>(6,4,0),
        ScratchAcl=>(6,5,0),AppContainerProfile=>(6,6,0),Capability=>(6,7,0),
        PrivatePipe=>(3,8,0),ChildCreate=>(6,9,0),ChildIdentity=>(6,10,0),
        ChildJob=>(6,11,0),ChildResume=>(6,12,0),WorkerTransport=>(3,13,0),
        WorkerProtocol=>(7,14,0),WorkerRefused=>(7,15,0),AuthenticationPhase(v)=>(4,16,v),
        SessionRequired=>(4,17,0),SessionUnavailable=>(3,18,0),Disabled=>(6,19,0),
        Native=>(6,20,0),Identity=>(7,21,0),Deadline=>(3,22,0),Cleanup=>(6,23,0),
        Stale=>(5,24,0),Refused=>(7,25,0),
    }
}
impl Entry{
    pub fn terminal(utc:u64,result:&Result<Progress,Error>,last:Option<Progress>)->Self{
        let p=result.as_ref().ok().copied().or(last).unwrap_or_default();
        let(phase,error,auth_phase)=match result{
            Ok(p) if p.closed&&p.reached_provider_end&&p.enumeration_complete&&p.unavailable_assets==0&&p.deferred==0&&p.failed==0&&p.skipped_saved.checked_add(p.committed)==Some(p.planned_resources)=>(1,0,0),
            Ok(_)=>(2,0,0),Err(e)=>error_code(*e),
        };
        let failure=match p.failure{
            None=>0,Some(FailureClass::Protocol)=>1,Some(FailureClass::RetryableTransport)=>2,
            Some(FailureClass::StaleOrCancelled)=>3,Some(FailureClass::ProviderCount)=>4,
            Some(FailureClass::ProviderPage)=>5,Some(FailureClass::ProviderFetch)=>6,
            Some(FailureClass::ProviderRefused)=>7,Some(FailureClass::Authentication)=>8,
            Some(FailureClass::LocalDisk)=>9,Some(FailureClass::NativeVerification)=>10,
        };
        Self{utc,phase,error,auth_phase,failure,remember_save:p.remember_save as u8,counts:[p.library_count.unwrap_or(0),p.scanned_assets.into(),p.resumed_from.into(),
            p.next_rank.into(),p.planned_resources.into(),p.skipped_saved.into(),p.deferred.into(),p.committed.into(),
            p.published_originals.into(),p.failed.into(),p.save_reason.into(),p.page_reason.into(),p.unavailable_assets.into(),1,p.deferred_unsupported.into(),p.deferred_scope.into(),p.deferred_unavailable.into(),1,p.unavailable_by_reason[0].into(),p.unavailable_by_reason[1].into(),p.unavailable_by_reason[2].into(),p.unavailable_by_reason[3].into(),p.unavailable_by_reason[4].into()]}
    }
    fn line(&self)->String{
        let mut out=format!("{}\t{}\t{}\t{}\t{}\t{}",self.utc,self.phase,self.error,self.auth_phase,self.failure,self.remember_save);
        for n in self.counts{out.push_str(&format!("\t{n}"))}out.push('\n');out
    }
}
// Reject anything outside exactly emitted record grammar. Never preserve an
// unknown/tampered report or rewrite a non-journal file as a log.
fn valid(line:&str,columns:usize)->bool{
    if line.len()>256{return false}
    let fields:Vec<_>=line.split('\t').collect();
    if fields.len()!=columns||fields.iter().any(|f|f.is_empty()||!f.bytes().all(|b|b.is_ascii_digit())){return false}
    let Ok(n)=fields.into_iter().map(str::parse::<u64>).collect::<Result<Vec<_>,_>>()else{return false};
    (columns==16||(n[16]<=32&&n[17]<=15&&n[18]<=n[7]))&&(columns<23||(n[19]==0&&n[20..23]==[0;3])||(n[19]==1&&n[20].checked_add(n[21]).and_then(|v|v.checked_add(n[22]))==Some(n[12])))&&(columns<29||(n[23]==0&&n[24..29]==[0;5])||(n[23]==1&&n[24..29].iter().try_fold(0u64,|a,&v|a.checked_add(v))==Some(n[18])))&&(1..=7).contains(&n[1])&&n[2]<=25&&n[3]<=255&&n[4]<=10&&n[5]<=4&&(n[2]==16||n[3]==0)&&n[7..].iter().all(|&v|v<=u64::from(u32::MAX))
}
pub(crate) fn append(prior:Option<&[u8]>,entry:Entry)->Option<Vec<u8>>{
    let mut lines=Vec::new();let mut columns=29;
    if let Some(prior)=prior{
        if prior.len()>MAX_BYTES{return None}
        let raw=std::str::from_utf8(prior).ok()?;
        let header=if raw.starts_with(LEGACY){columns=16;LEGACY}else if raw.starts_with(PREVIOUS){columns=19;PREVIOUS}else if raw.starts_with(PREVIOUS_23){columns=23;PREVIOUS_23}else{HEADER};
        let text=raw.strip_prefix(header)?;
        if !text.ends_with('\n'){return None}
        lines=text.lines().collect::<Vec<_>>();
        if lines.len()>LIMIT||lines.iter().any(|x|!valid(x,columns)){return None}
    }
    let mut out=HEADER.to_owned();
    for line in lines.iter().skip(lines.len().saturating_sub(LIMIT-1)){out.push_str(line);for _ in columns..29{out.push_str("\t0")}out.push('\n');}
    let line=entry.line();if !valid(line.trim_end_matches('\n'),29){return None}out.push_str(&line);
    (out.len()<=MAX_BYTES).then(||out.into_bytes())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn upgrade_only_valid_legacy_rows_and_bound_diagnostics(){
        let old=format!("{LEGACY}1\t7\t15\t0\t5\t2\t80\t8\t0\t8\t9\t8\t1\t0\t0\t0\n");
        let entry=|reason|Entry::terminal(2,&Err(Error::SessionUnavailable),Some(Progress{save_reason:reason,..Default::default()}));
        let log=String::from_utf8(append(Some(old.as_bytes()),entry(6)).unwrap()).unwrap();
        assert!(log.lines().nth(1).unwrap().ends_with("\t0\t0\t0"));
        assert!(log.ends_with("\t6\t0\t0\t1\t0\t0\t0\t1\t0\t0\t0\t0\t0\n"));
        assert!(append(Some(log.as_bytes()),entry(255)).is_none());
    }
    #[test]fn reason_counts_do_not_invent_history(){
        let prev=format!("{PREVIOUS}2\t2\t0\t0\t0\t1\t80\t8\t0\t8\t9\t5\t4\t0\t0\t0\t0\t0\t0\n");
        let p=Progress{deferred:4,deferred_scope:2,deferred_unsupported:1,deferred_unavailable:1,..Default::default()};
        let log=String::from_utf8(append(Some(prev.as_bytes()),Entry::terminal(3,&Ok(p),None)).unwrap()).unwrap();
        assert!(log.lines().nth(1).unwrap().ends_with("\t0\t0\t0\t0"));
        assert!(log.ends_with("\t1\t1\t2\t1\t1\t0\t0\t0\t0\t0\n"));
        let invalid=Progress{deferred:2,deferred_scope:1,..Default::default()};
        assert!(append(None,Entry::terminal(3,&Ok(invalid),None)).is_none());
    }
    #[test]fn gap_counts_migrate_without_inventing_history_and_reject_mismatch(){
        let prev=format!("{PREVIOUS_23}2\t2\t0\t0\t0\t1\t80\t8\t0\t8\t9\t5\t4\t0\t0\t0\t0\t3\t3\t1\t1\t2\t1\n");
        let p=Progress{scanned_assets:8,unavailable_assets:3,unavailable_by_reason:[1,0,2,0,0],..Default::default()};
        let log=String::from_utf8(append(Some(prev.as_bytes()),Entry::terminal(3,&Ok(p),None)).unwrap()).unwrap();
        let old=log.lines().nth(1).unwrap().split('\t').collect::<Vec<_>>();
        let new=log.lines().nth(2).unwrap().split('\t').collect::<Vec<_>>();
        assert_eq!(&old[23..29],&["0";6]);assert_eq!(&new[23..29],&["1","1","0","2","0","0"]);
        let invalid=Progress{unavailable_by_reason:[0;5],..p};
        assert!(append(None,Entry::terminal(3,&Ok(invalid),None)).is_none());
    }
    #[test]fn bounded_and_only_fixed_numeric_records(){
        let mut prior=None;
        for i in 0..(LIMIT+17){
            let entry=Entry::terminal(i as u64,&Err(Error::WorkerTransport),Some(Progress{committed:2,..Default::default()}));
            prior=Some(append(prior.as_deref(),entry).unwrap());
        }
        let data=prior.unwrap();let text=std::str::from_utf8(&data).unwrap();
        assert_eq!(text.lines().count(),LIMIT+1);assert!(text.lines().nth(1).unwrap().starts_with("17\t3\t13\t0\t0\t0\t"));
        assert!(data.len()<MAX_BYTES);assert!(append(Some(b"synthetic-secret"),Entry::terminal(1,&Err(Error::Native),None)).is_none());
    }
}
