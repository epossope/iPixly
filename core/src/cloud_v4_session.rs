//! Feature-off remembered session wire. Only opaque DPAPI ciphertext crosses
//! the reviewed private Job pipe. Native DPAPI/type/owner/epoch validation is
//! a separate mandatory adapter; a worker report is never restorable proof.
use super::{word,Error,Finality,PrivatePipe,Session,SessionGrant,SourceScope,FailureClass};
use sha2::{Digest,Sha256};
use std::{ptr,sync::atomic::{compiler_fence,Ordering}};
const MAX_CIPHER:usize=16*1024;
const CHUNK:usize=4092;
const MIN_UTC:u64=946684800;
const MAX_UTC:u64=4102444800;

pub(crate) struct RememberScope{source:[[u8;32];3],entropy:[u8;32]}
impl RememberScope{
    /// Only the native reviewed binding grant adapter may supply these
    /// commitments and DPAPI entropy. No operation nonce or renderer input.
    pub(crate) fn from_native_scope(source:[[u8;32];3],entropy:[u8;32])->Result<Self,Error>{
        if source.iter().any(|x|*x==[0;32])||entropy==[0;32]{return Err(Error::Grant)}
        Ok(Self{source,entropy})
    }
    fn matches(&self,s:&SourceScope)->bool{self.source==[s.account(),s.library(),s.zone()]}
}
impl Drop for RememberScope{fn drop(&mut self){for b in &mut self.entropy{unsafe{ptr::write_volatile(b,0)}}compiler_fence(Ordering::SeqCst)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum SessionStatus{Ready,Refused,ReauthRequired,Unavailable}
fn status(n:u8)->Result<SessionStatus,Error>{Ok(match n{1=>SessionStatus::Ready,2=>SessionStatus::Refused,3=>SessionStatus::ReauthRequired,4=>SessionStatus::Unavailable,_=>return Err(Error::Protocol)})}
/// Untrusted worker report: native MUST use DPAPI inspect against the exact
/// current grant, validate plaintext schema/scope/expiry, then atomically store.
pub(crate) struct ReportedCiphertext{bytes:Vec<u8>,expires:u64,sha:[u8;32]}
impl ReportedCiphertext{
    pub(crate) fn into_bytes(self)->Vec<u8>{self.bytes}
    pub(crate) fn expires(&self)->u64{self.expires}
    pub(crate) fn sha256(&self)->[u8;32]{self.sha}
}
pub(crate) enum SaveResult{Reported(ReportedCiphertext),NotSaved(SessionStatus)}
/// Native typed factory constructs this only from freshly DPAPI-inspected
/// exact stored candidate; this low-level wire validates digest and bounds
/// again but cannot attest plaintext.
pub(crate) struct InspectedCiphertext<'a>{bytes:&'a[u8],expires:u64,sha:[u8;32]}
impl<'a> InspectedCiphertext<'a>{
    pub(crate) fn from_native_inspected(bytes:&'a[u8],expires:u64,sha:[u8;32],now:u64)->Result<Self,Error>{
        if !valid_metadata(bytes.len(),expires,sha,now)||digest(bytes)!=sha{return Err(Error::Grant)}
        Ok(Self{bytes,expires,sha})
    }
}
fn digest(data:&[u8])->[u8;32]{Sha256::digest(data).into()}
fn valid_metadata(n:usize,expires:u64,sha:[u8;32],now:u64)->bool{
    (1..=MAX_CIPHER).contains(&n)&&(MIN_UTC..MAX_UTC).contains(&now)&&now<expires&&expires<MAX_UTC&&sha!=[0;32]
}
fn chunk_count(n:usize)->usize{n.div_ceil(CHUNK)}
fn chunk_header(i:usize,n:usize)->Vec<u8>{let mut p=(i as u16).to_le_bytes().to_vec();p.extend((n as u16).to_le_bytes());p}

impl<P:PrivatePipe> Session<P>{
    /// Caller explicitly opted to remember this exact binding. Only at a
    /// verified SOURCE before any page, or settled terminal page/window.
    pub(crate) fn v4_save_session(&mut self,scope:&RememberScope,now:u64,mut authorized:impl FnMut()->bool)->Result<SaveResult,Error>{
        let r=(||{
            let s=self.current_v4()?;
            let at_source=s.pages==0&&s.finality.is_none();
            let terminal=s.pages>0&&matches!(s.finality,Some(Finality::Complete|Finality::Budget));
            if s.save_attempted||(!at_source&&!terminal)||!s.pending.is_empty()||s.fetched.is_some()||s.expected_boundary.is_some()||
                !scope.matches(s.source.as_ref().ok_or(Error::Grant)?)||!(MIN_UTC..MAX_UTC).contains(&now){return Err(Error::Grant)}
            if !authorized(){return Err(Error::Stale)}
            self.v4.as_mut().ok_or(Error::Protocol)?.save_attempted=true;
            self.send(34,&scope.entropy)?;
            let (kind,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            if kind!=35||p.len()!=48||!matches!(p[1],0..=15|19..=32)||p[2..4]!=[0;2]||(p[0]==1&&p[1]!=0){return Err(Error::Protocol)}
            let status=status(p[0])?;
            if status!=SessionStatus::Ready{
                if p[4..].iter().any(|&x|x!=0){return Err(Error::Protocol)}
                self.v4.as_mut().ok_or(Error::Protocol)?.progress.save_reason=p[1];
                return Ok(SaveResult::NotSaved(status))
            }
            let n=u32::from_le_bytes(word(&p,4)) as usize;
            let expires=u64::from_le_bytes(word(&p,8));let sha=word(&p,16);
            if !valid_metadata(n,expires,sha,now){return Err(Error::Protocol)}
            let count=chunk_count(n);let mut bytes=Vec::with_capacity(n);
            for i in 0..count{
                if !authorized(){return Err(Error::Stale)}
                let (kind,p)=self.receive()?;
                if !authorized(){return Err(Error::Stale)}
                let expected=(n-bytes.len()).min(CHUNK);
                if kind!=36||p.len()!=4+expected||p[..4]!=chunk_header(i,count){return Err(Error::Protocol)}
                bytes.extend_from_slice(&p[4..]);
            }
            if bytes.len()!=n||digest(&bytes)!=sha{return Err(Error::Protocol)}
            Ok(SaveResult::Reported(ReportedCiphertext{bytes,expires,sha}))
        })();self.protect(r)
    }

    /// Passwordless restore attempt is terminal on rejection. No callback to
    /// owner input and no SIGN_IN, LOGIN_SECRET or CODE_SECRET is available.
    /// Successful restore is still subject to exact SOURCE reauthorization.
    pub(crate) fn v4_restore_session(&mut self,scope:&RememberScope,cipher:InspectedCiphertext<'_>,now:u64,mut authorized:impl FnMut()->bool)->Result<SessionStatus,Error>{
        let result=(||{
            if self.sent!=0||self.received!=0||self.failed||self.authenticated||!matches!(&self.grant,SessionGrant::V4(_)){
                return Err(Error::Protocol)
            }
            if !valid_metadata(cipher.bytes.len(),cipher.expires,cipher.sha,now)||digest(cipher.bytes)!=cipher.sha||!authorized(){
                return Err(Error::Stale)
            }
            let mut hello=self.grant.hello();
            let send=self.send(1,&hello);
            for b in &mut hello{unsafe{ptr::write_volatile(b,0)}}compiler_fence(Ordering::SeqCst);send?;
            let (kind,p)=self.receive()?;
            if kind!=2||p.len()!=36||p[..32]!=self.grant.operation()||p[32..]!=self.pid.to_le_bytes(){return Err(Error::Protocol)}
            if !authorized(){return Err(Error::Stale)}
            let mut begin=Vec::with_capacity(172);
            for x in scope.source{begin.extend(x)}
            begin.extend(scope.entropy);begin.extend((cipher.bytes.len() as u32).to_le_bytes());
            begin.extend(cipher.expires.to_le_bytes());begin.extend(cipher.sha);
            let send=self.send(37,&begin);
            for b in &mut begin{unsafe{ptr::write_volatile(b,0)}}compiler_fence(Ordering::SeqCst);send?;
            let count=chunk_count(cipher.bytes.len());
            for (i,b) in cipher.bytes.chunks(CHUNK).enumerate(){
                if !authorized(){return Err(Error::Stale)}
                let mut p=chunk_header(i,count);p.extend(b);self.send(38,&p)?;
            }
            if !authorized(){return Err(Error::Stale)}
            let (kind,p)=self.receive()?;
            if !authorized(){return Err(Error::Stale)}
            if kind!=39||p.len()!=4||p[1..]!=[0;3]{return Err(Error::Protocol)}
            let outcome=status(p[0])?;
            if outcome==SessionStatus::Ready{
                self.v4.as_mut().ok_or(Error::Protocol)?.restored_source=Some(scope.source);
                self.authenticated=true;
            }else{
                self.v4_abort(if outcome==SessionStatus::ReauthRequired{FailureClass::Authentication}else{FailureClass::RetryableTransport});
            }
            Ok(outcome)
        })();self.protect(result)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use super::super::{Grant,Progress};
    use crate::cloud_owner_wire::{Mode,SecretPayload};
    use std::io::{Cursor,Read};
    const NOW:u64=1_800_000_000;
    const OP:[u8;32]=[7;32];const KEY:[u8;32]=[8;32];const PID:u32=4321;
    struct Pipe{input:Cursor<Vec<u8>>,output:Vec<u8>,killed:bool}
    impl PrivatePipe for Pipe{
        fn read_exact(&mut self,b:&mut[u8])->Result<(),Error>{self.input.read_exact(b).map_err(|_|Error::Transport)}
        fn write_all(&mut self,b:&[u8])->Result<(),Error>{self.output.extend(b);Ok(())}
        fn wait_exit(&mut self)->Result<u32,Error>{Ok(0)}
        fn terminate(&mut self){self.killed=true}
    }
    fn scope()->RememberScope{RememberScope::from_native_scope([[1;32],[2;32],[3;32]],[9;32]).unwrap()}
    fn ack()->Vec<u8>{let mut p=OP.to_vec();p.extend(PID.to_le_bytes());p}
    fn result(s:u8,t:u8,p:u8)->Vec<u8>{let mut x=vec![0;24];x[..3].copy_from_slice(&[s,t,p]);x}
    fn source(first:u8)->Vec<u8>{let mut x=vec![first;32];x.extend([2;32]);x.extend([3;32]);x.extend(0u64.to_le_bytes());x}
    fn header()->Vec<u8>{let mut h=vec![0;12];h[8]=2;h}
    fn pipe(frames:Vec<(u8,Vec<u8>)>)->Session<Pipe>{
        let mut bytes=vec![];
        for (i,(k,p)) in frames.into_iter().enumerate(){bytes.extend(b"IPX1");bytes.extend([4,k,0,0]);bytes.extend(((i+1)as u32).to_le_bytes());bytes.extend((p.len()as u32).to_le_bytes());bytes.extend(p);}
        Session::connect_v4(Pipe{input:Cursor::new(bytes),output:vec![],killed:false},Grant::from_native_binding(OP,1,KEY).unwrap(),PID).unwrap()
    }
    fn sent(s:&Session<Pipe>)->Vec<u8>{
        let b=&s.pipe.output;let mut i=0;let mut types=vec![];
        while i<b.len(){types.push(b[i+5]);let n=u32::from_le_bytes(word(b,i+12)) as usize;i+=16+n}
        types
    }
    fn save_session(mut frames:Vec<(u8,Vec<u8>)>)->Session<Pipe>{
        let mut f=vec![(2,ack()),(4,vec![1]),(7,result(1,2,1)),(21,source(1)),(23,header())];f.append(&mut frames);
        let mut s=pipe(f);s.run(&mut||true,|mode,_|{assert_eq!(mode,Mode::AppleAccount);
            SecretPayload::login(&"synthetic@example.invalid".encode_utf16().collect::<Vec<_>>(),&"fixture".encode_utf16().collect::<Vec<_>>())}).unwrap();
        s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();s
    }
    fn save_result(code:u8,b:&[u8],expires:u64,sha:[u8;32])->Vec<u8>{
        let mut p=vec![code,0,0,0];p.extend((b.len()as u32).to_le_bytes());p.extend(expires.to_le_bytes());p.extend(sha);p
    }
    fn chunks(b:&[u8])->Vec<(u8,Vec<u8>)>{
        let n=chunk_count(b.len());b.chunks(CHUNK).enumerate().map(|(i,v)|{let mut p=chunk_header(i,n);p.extend(v);(36,p)}).collect()
    }
    #[test]
    fn remembered_save_before_first_page_reports_durable_candidate_and_survives_later_transport_failure(){
        let data=vec![0x55;32];let sha=digest(&data);
        let mut f=vec![(2,ack()),(4,vec![1]),(7,result(1,2,1)),(21,source(1)),(35,save_result(1,&data,NOW+100,sha))];
        f.extend(chunks(&data));
        let mut s=pipe(f);s.run(&mut||true,|mode,_|{assert_eq!(mode,Mode::AppleAccount);
            SecretPayload::login(&"synthetic@example.invalid".encode_utf16().collect::<Vec<_>>(),&"fixture".encode_utf16().collect::<Vec<_>>())}).unwrap();
        s.v4_source(||true).unwrap();
        let SaveResult::Reported(r)=s.v4_save_session(&scope(),NOW,||true).unwrap() else{panic!("fixture")};
        assert_eq!(r.sha256(),sha);
        assert!(matches!(s.v4_page(||true),Err(Error::Transport)));
        assert!(s.pipe.killed);assert_eq!(r.into_bytes(),data);
        assert_eq!(sent(&s),[1,3,5,20,34,22]);
    }
    #[test]
    fn remembered_save_exact_max_chunks_and_no_false_archive_outcome(){
        let data=vec![0x55;MAX_CIPHER];let sha=digest(&data);let mut f=vec![(35,save_result(1,&data,NOW+100,sha))];
        f.extend(chunks(&data));f.push((7,result(1,6,7)));
        let mut s=save_session(f);let SaveResult::Reported(r)=s.v4_save_session(&scope(),NOW,||true).unwrap() else{panic!("fixture")};
        assert_eq!(r.sha256(),sha);assert_eq!(r.expires(),NOW+100);assert_eq!(r.into_bytes(),data);
        let Progress{closed,committed,..}=s.v4_close(||true).unwrap();assert!(closed);assert_eq!(committed,0);
        assert_eq!(sent(&s),[1,3,5,20,22,34,14]);
    }
    #[test]
    fn setup_reasons_cannot_claim_native_persistence(){
        for code in [15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,255]{
            let mut p=save_result(4,&[],0,[0;32]);p[1]=code;
            let mut s=save_session(vec![(35,p)]);
            assert_eq!(s.v4_save_session(&scope(),NOW,||true).is_ok(),matches!(code,15|19..=32));
        }
    }
    #[test]
    fn remembered_save_refusal_zero_and_torn_cipher_fails(){
        for code in [2,3,4]{
            let mut s=save_session(vec![(35,save_result(code,&[],0,[0;32])),(7,result(1,6,7))]);
            assert!(matches!(s.v4_save_session(&scope(),NOW,||true).unwrap(),SaveResult::NotSaved(_)));assert!(s.v4_close(||true).is_ok());
        }
        let bytes=vec![0x55;CHUNK+8];
        for which in 0..5{
            let mut f=vec![(35,save_result(1,&bytes,if which==0{NOW}else{NOW+100},if which==1{[3;32]}else{digest(&bytes)}))];
            let mut c=chunks(&bytes);
            if which==2{c[1].1[..2].copy_from_slice(&0u16.to_le_bytes())}
            if which==3{c.pop();}
            if which==4{c[1].1.pop();}
            f.extend(c);let mut s=save_session(f);
            assert!(s.v4_save_session(&scope(),NOW,||true).is_err());assert!(s.pipe.killed);
        }
    }
    #[test]
    fn remembered_restore_never_password_fallback_and_exact_source(){
        let bytes=vec![0x11;MAX_CIPHER];let c=||InspectedCiphertext::from_native_inspected(&bytes,NOW+60,digest(&bytes),NOW).unwrap();
        for n in 1..=4{
            let mut f=vec![(2,ack()),(39,vec![n,0,0,0])];
            if n==1{f.extend([(21,source(1)),(23,header()),(7,result(1,6,7))]);}
            let mut s=pipe(f);
            assert_eq!(s.v4_restore_session(&scope(),c(),NOW,||true).unwrap(),status(n).unwrap());
            if n==1{s.v4_source(||true).unwrap();s.v4_page(||true).unwrap();s.v4_close(||true).unwrap();}
            else{assert!(s.pipe.killed);assert!(s.run(&mut||true,|_,_|panic!("must not prompt")).is_err());}
            assert!(sent(&s).iter().all(|k|!matches!(k,3|5|6)));
        }
        let mut s=pipe(vec![(2,ack()),(39,vec![1,0,0,0]),(21,source(4))]);
        s.v4_restore_session(&scope(),c(),NOW,||true).unwrap();assert!(s.v4_source(||true).is_err());assert!(s.pipe.killed);
    }
    #[test]
    fn remembered_rotation_missing_and_revoke_do_not_send_secrets(){
        let bytes=[0x99;8];let sha=digest(&bytes);
        assert!(InspectedCiphertext::from_native_inspected(&[],NOW+60,[1;32],NOW).is_err());
        assert!(InspectedCiphertext::from_native_inspected(&bytes,NOW,sha,NOW).is_err());
        assert!(InspectedCiphertext::from_native_inspected(&bytes,NOW+60,[1;32],NOW).is_err());
        let mut s=pipe(vec![(2,ack())]);let mut checks=0;
        let c=InspectedCiphertext::from_native_inspected(&bytes,NOW+60,sha,NOW).unwrap();
        assert!(s.v4_restore_session(&scope(),c,NOW,||{checks+=1;checks==1}).is_err());
        assert_eq!(sent(&s),[1]);assert!(s.pipe.killed);
        let mut s=pipe(vec![(2,ack()),(4,vec![1])]);
        let c=InspectedCiphertext::from_native_inspected(&bytes,NOW+60,sha,NOW).unwrap();
        assert!(s.v4_restore_session(&scope(),c,NOW,||true).is_err());assert!(s.pipe.killed);
        assert!(sent(&s).iter().all(|k|!matches!(k,3|5|6)));
    }
}
