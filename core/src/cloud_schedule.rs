//! Feature-off cloud scheduling policy: no network, file I/O, secrets or publication.
const LIGHT:u64=600;
const INCOMPLETE:u64=1800;
const FULL:u64=21600;
const BACKOFF:[u64;4]=[5,15,60,300];
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Kind{Lightweight,Full}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Wait{Disabled,Paused,Archive,Network,Reauthenticate,Retry,Running,NotDue,Exhausted}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Readiness{pub archive_exact:bool,pub network_ready:bool,pub session_available:bool}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Lease{serial:u64,epoch:u64,pub kind:Kind}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Decision{Start(Lease),Wait(Wait)}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Finish{Checked{full_complete:bool},More{advanced:bool},Temporary{retry_after_seconds:Option<u64>},Reauthenticate,ArchiveUnavailable,Cancelled}
/// One lane per exact authorized account/archive binding. Clock is monotonic
/// seconds, never persisted. Persist actual scan receipts separately. On
/// restart a full check is due unless a durable complete receipt is recent.
/// A caller must cancel stale leases and recheck held scope before publication.
pub struct Lane{
    epoch:u64,serial:u64,enabled:bool,paused:bool,
    light:u64,full:u64,retry:u64,attempts:usize,running:Option<Lease>,
    reauth:bool,manual:bool,
}
impl Lane{
    pub fn new(now:u64,epoch:u64,enabled:bool,last_complete_age_seconds:Option<u64>)->Self{
        let first=now.saturating_add(60);Self{epoch,serial:0,enabled,paused:false,
            light:first,full:last_complete_age_seconds.map_or(first,|age|now.saturating_add(FULL.saturating_sub(age).max(60))),
            retry:0,attempts:0,running:None,reauth:false,manual:false}
    }
    pub fn set_enabled(&mut self,v:bool){self.enabled=v}
    pub fn set_paused(&mut self,v:bool){self.paused=v}
    pub fn request_full(&mut self){self.manual=true}
    pub fn authenticated(&mut self){self.reauth=false}
    pub fn change_epoch(&mut self,epoch:u64,now:u64){
        if epoch==self.epoch{return} self.epoch=epoch;self.reauth=false;self.manual=true;
        self.light=now;self.full=now;self.retry=0;self.attempts=0;
        // Never clear the running slot until the previous worker actually exits.
    }
    pub fn should_stop(&self,lease:Lease)->bool{
        self.running!=Some(lease)||lease.epoch!=self.epoch||!self.enabled||self.paused
    }
    pub fn poll(&mut self,now:u64,r:Readiness)->Decision{
        use Decision::Wait as W;
        if self.running.is_some(){return W(Wait::Running)}
        if !self.enabled{return W(Wait::Disabled)}
        if self.paused{return W(Wait::Paused)}
        if !r.archive_exact||self.epoch==0{return W(Wait::Archive)}
        if self.reauth||!r.session_available{return W(Wait::Reauthenticate)}
        if !r.network_ready{return W(Wait::Network)}
        if now<self.retry{return W(Wait::Retry)}
        let kind=if self.manual||now>=self.full{Kind::Full}
            else if now>=self.light{Kind::Lightweight}else{return W(Wait::NotDue)};
        let Some(serial)=self.serial.checked_add(1)else{return W(Wait::Exhausted)};
        self.serial=serial;let lease=Lease{serial,epoch:self.epoch,kind};
        self.running=Some(lease);self.manual=false;Decision::Start(lease)
    }
    /// Only call after the owned worker settles. Old epochs never mark
    /// new bindings synchronized. Nothing here requests any deletion.
    pub fn finish(&mut self,now:u64,lease:Lease,result:Finish)->bool{
        if self.running!=Some(lease){return false}
        self.running=None;if lease.epoch!=self.epoch{return false}
        match result{
            Finish::Checked{full_complete}=>{
                self.attempts=0;self.retry=0;self.light=now.saturating_add(LIGHT);
                if lease.kind==Kind::Full{self.full=now.saturating_add(if full_complete{FULL}else{INCOMPLETE})}
            }
            Finish::More{advanced}=>{
                // A successfully persisted continuation is more work, not a completed audit.
                // A zero-progress batch is retried with bounded backoff instead of spinning.
                if advanced{self.attempts=0;self.retry=now.saturating_add(2)}else{self.retry=now.saturating_add(BACKOFF[self.attempts.min(3)]);self.attempts=self.attempts.saturating_add(1).min(3)}
                self.retry_kind(lease,now);
            }
            Finish::Temporary{retry_after_seconds}=>{
                let delay=BACKOFF[self.attempts.min(3)].max(retry_after_seconds.unwrap_or(0));
                self.attempts=self.attempts.saturating_add(1).min(3);
                self.retry=now.saturating_add(delay);self.retry_kind(lease,now);
            }
            Finish::Reauthenticate=>{self.reauth=true;self.attempts=0;self.retry=0;self.retry_kind(lease,now);}
            Finish::ArchiveUnavailable=>{self.retry=now.saturating_add(60);self.retry_kind(lease,now);}
            Finish::Cancelled=>{self.light=now.saturating_add(LIGHT);if lease.kind==Kind::Full{self.full=now.saturating_add(INCOMPLETE)}}
        }true
    }
    fn retry_kind(&mut self,lease:Lease,now:u64){if lease.kind==Kind::Full{self.manual=true}else{self.light=now}}
}
#[cfg(test)]mod tests{
    use super::*;
    const R:Readiness=Readiness{archive_exact:true,network_ready:true,session_available:true};
    fn start(l:&mut Lane,t:u64,k:Kind)->Lease{match l.poll(t,R){Decision::Start(x)=>{assert_eq!(x.kind,k);x},v=>panic!("{v:?}")}}
    #[test]fn cadence(){let mut l=Lane::new(0,1,true,Some(0));assert_eq!(l.poll(59,R),Decision::Wait(Wait::NotDue));let a=start(&mut l,60,Kind::Lightweight);assert!(l.finish(70,a,Finish::Checked{full_complete:false}));assert_eq!(l.poll(669,R),Decision::Wait(Wait::NotDue));let b=start(&mut l,670,Kind::Lightweight);assert!(l.finish(671,b,Finish::Checked{full_complete:false}));let c=start(&mut l,FULL,Kind::Full);assert!(l.finish(FULL+5,c,Finish::Checked{full_complete:true}));assert_eq!(l.full,2*FULL+5);}
    #[test]fn persisted_due(){let mut l=Lane::new(100,1,true,Some(FULL-120));let a=start(&mut l,160,Kind::Lightweight);assert!(l.finish(161,a,Finish::Checked{full_complete:false}));start(&mut l,220,Kind::Full);let mut stale=Lane::new(100,1,true,Some(FULL+100));assert_eq!(stale.poll(159,R),Decision::Wait(Wait::NotDue));start(&mut stale,160,Kind::Full);}
    #[test]fn incomplete(){let mut l=Lane::new(0,1,true,None);let a=start(&mut l,60,Kind::Full);assert!(l.finish(80,a,Finish::Checked{full_complete:false}));assert_eq!(l.full,80+INCOMPLETE);l.request_full();let b=start(&mut l,81,Kind::Full);assert!(l.finish(82,b,Finish::Checked{full_complete:true}));}
    #[test]fn stale(){let mut l=Lane::new(0,1,true,None);let a=start(&mut l,60,Kind::Full);l.change_epoch(2,61);assert!(l.should_stop(a));assert_eq!(l.poll(61,R),Decision::Wait(Wait::Running));assert!(!l.finish(62,a,Finish::Checked{full_complete:true}));let b=start(&mut l,62,Kind::Full);assert!(!l.finish(63,a,Finish::Checked{full_complete:true}));assert!(!l.should_stop(b));}
    #[test]fn manual_auth(){let mut l=Lane::new(0,1,true,Some(0));l.request_full();assert_eq!(l.poll(0,Readiness{network_ready:false,..R}),Decision::Wait(Wait::Network));assert_eq!(l.poll(0,Readiness{archive_exact:false,..R}),Decision::Wait(Wait::Archive));assert_eq!(l.poll(0,Readiness{session_available:false,..R}),Decision::Wait(Wait::Reauthenticate));let a=start(&mut l,1,Kind::Full);assert!(l.finish(2,a,Finish::Reauthenticate));assert_eq!(l.poll(1000,R),Decision::Wait(Wait::Reauthenticate));l.authenticated();start(&mut l,1000,Kind::Full);}
    #[test]fn retry_and_pause(){let mut l=Lane::new(0,1,true,None);let a=start(&mut l,60,Kind::Full);assert!(l.finish(70,a,Finish::Temporary{retry_after_seconds:Some(3600)}));l.request_full();assert_eq!(l.poll(3669,R),Decision::Wait(Wait::Retry));let b=start(&mut l,3670,Kind::Full);l.set_paused(true);assert!(l.should_stop(b));assert!(l.finish(3671,b,Finish::Cancelled));assert_eq!(l.poll(9999,R),Decision::Wait(Wait::Paused));l.set_paused(false);let c=start(&mut l,9999,Kind::Full);l.set_enabled(false);assert!(l.should_stop(c));assert!(l.finish(10000,c,Finish::Cancelled));assert_eq!(l.poll(10001,R),Decision::Wait(Wait::Disabled));}
    #[test]fn continuation(){let mut l=Lane::new(0,1,true,None);let a=start(&mut l,60,Kind::Full);assert!(l.finish(70,a,Finish::More{advanced:true}));assert_eq!(l.poll(71,R),Decision::Wait(Wait::Retry));let b=start(&mut l,72,Kind::Full);assert!(l.finish(73,b,Finish::More{advanced:false}));assert_eq!(l.poll(77,R),Decision::Wait(Wait::Retry));let c=start(&mut l,78,Kind::Full);assert!(l.finish(79,c,Finish::More{advanced:false}));assert_eq!(l.poll(93,R),Decision::Wait(Wait::Retry));start(&mut l,94,Kind::Full);}
    #[test]fn backoff(){let mut l=Lane::new(0,1,true,None);let mut t=60;for n in [5,15,60,300,300]{let a=start(&mut l,t,Kind::Full);assert!(l.finish(t,a,Finish::Temporary{retry_after_seconds:None}));assert_eq!(l.poll(t+n-1,R),Decision::Wait(Wait::Retry));t+=n;}}
}
