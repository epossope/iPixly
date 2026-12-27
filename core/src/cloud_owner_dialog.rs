//! Disabled native iPixly-owned Windows x64 input component. No Tauri command,
//! provider, HTTP, browser, clipboard API, persistence, or real prompt in tests.
//! Trusted app caller must create a one-shot permit only on explicit owner
//! action, after checking actual archive grant and provider challenge state.
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{Ordering, compiler_fence},
};

#[path="cloud_owner_dialog_theme.rs"] mod presentation;
type Hwnd = isize;
const ACCOUNT: u16 = 101;
const SECRET: u16 = 102;
const CODE_IDS: [u16; 6] = [SECRET, 106, 107, 108, 109, 110];
const REQUIRED_HINT: u16 = 105;
const OK: u16 = 1;
const CANCEL: u16 = 2;
const ACCOUNT_MAX: usize = 320;
const SECRET_MAX: usize = 1024;
const CODE_MAX: usize = 6;
const WS_CHILD: u32 = 0x40000000;
const WS_VISIBLE: u32 = 0x10000000;
const WS_TABSTOP: u32 = 0x00010000;
const WS_BORDER: u32 = 0x00800000;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_PASSWORD: u32 = 0x0020;
const ES_NUMBER: u32 = 0x2000;
const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const WM_CLOSE: u32 = 0x0010;
const WM_NCDESTROY: u32 = 0x0082;
const EM_SETLIMITTEXT: u32 = 0x00c5;
const EM_EMPTYUNDOBUFFER: u32 = 0x00cd;
const DWLP_USER: i32 = 16; // x64 only; module is cfg(target_pointer_width=64)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    AppleAccount,
    VerificationCode,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    WrongOwner,
    StaleOperation,
    Cancelled,
    InvalidInput,
    NativeFailure,
}

/// Opaque trusted operation identity and grant epoch, not a renderer-provided
/// value. The app must create an unguessable unique operation identity and
/// keep its active grant/physical archive in its native operation registry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OperationScope {
    operation: [u8; 32],
    epoch: u64,
}
impl OperationScope {
    pub fn new(operation: [u8; 32], epoch: u64) -> Result<Self, Error> {
        if operation == [0; 32] || epoch == 0 {
            return Err(Error::StaleOperation);
        }
        Ok(Self { operation, epoch })
    }
}
/// This is not a renderer request DTO. Never construct from arbitrary IPC HWND,
/// challenge type, account, or URL. Only trusted native current-grant action.
pub struct OwnerPermit {
    owner: Hwnd,
    mode: Mode,
    scope: OperationScope,
}
impl OwnerPermit {
    /// # Safety
    /// Caller must be the trusted app UI thread, after explicit local action,
    /// owning this HWND and verified binding; VerificationCode additionally
    /// requires the current same-account Apple provider's live challenge. This
    /// function can check native window ownership but cannot prove user intent.
    pub unsafe fn from_reviewed_owner_action(
        owner: isize,
        mode: Mode,
        scope: OperationScope,
    ) -> Result<Self, Error> {
        if !native_owner(owner) {
            return Err(Error::WrongOwner);
        }
        Ok(Self { owner, mode, scope })
    }
}

struct SecretBuffer {
    data: Box<[u16]>,
    len: usize,
}
impl SecretBuffer {
    fn new(max: usize) -> Self {
        Self {
            data: vec![0; max + 1].into_boxed_slice(),
            len: 0,
        }
    }
    fn units(&self) -> &[u16] {
        &self.data[..self.len]
    }
    fn validate(&self, max: usize) -> Result<(), Error> {
        if self.len == 0
            || self.len > max
            || self.data.get(self.len) != Some(&0)
            || char::decode_utf16(self.units().iter().copied())
                .any(|c| c.map_or(true, |x| x.is_control()))
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    #[cfg(test)]
    fn fixture(units: &[u16], max: usize) -> Result<Self, Error> {
        if units.len() > max {
            return Err(Error::InvalidInput);
        }
        let mut b = Self::new(max);
        b.data[..units.len()].copy_from_slice(units);
        b.len = units.len();
        Ok(b)
    }
}
impl Drop for SecretBuffer {
    fn drop(&mut self) {
        for x in self.data.iter_mut() {
            unsafe { ptr::write_volatile(x, 0) }
        }
        compiler_fence(Ordering::SeqCst);
    }
}

/// Native-only, one-shot ownership. No Debug/Clone/Serialize, no String or
/// credential getter exposed to webview; trusted provider backend must consume
/// the borrowed UTF-16 slices directly and clear any necessary encoding copy.
/// One-shot evidence that the real native Apple Account dialog was
/// successfully submitted under this already-reviewed operation. It carries
/// no login/password and cannot be constructed from renderer input.
pub struct ArchiveConnectIntent { scope:OperationScope }
impl ArchiveConnectIntent {
    pub(crate) fn matches(&self,operation:[u8;32],epoch:u64)->bool{
        OperationScope::new(operation,epoch).is_ok_and(|s|s==self.scope)
    }
}
pub struct OwnerInput {
    mode: Mode,
    scope: OperationScope,
    account: Option<SecretBuffer>,
    secret: SecretBuffer,
    archive_intent_issued:bool,
}
impl OwnerInput {
    fn checked(
        scope: OperationScope,
        mode: Mode,
        account: Option<SecretBuffer>,
        secret: SecretBuffer,
    ) -> Result<Self, Error> {
        match mode {
            Mode::AppleAccount => {
                let a = account.as_ref().ok_or(Error::InvalidInput)?;
                a.validate(ACCOUNT_MAX)?;
                secret.validate(SECRET_MAX)?;
                if a.units().first().is_some_and(|x| *x == 32)
                    || a.units().last().is_some_and(|x| *x == 32)
                {
                    return Err(Error::InvalidInput);
                }
            }
            Mode::VerificationCode => {
                if account.is_some()
                    || secret.len != CODE_MAX
                    || !secret.units().iter().all(|x| (48..=57).contains(x))
                {
                    return Err(Error::InvalidInput);
                }
                secret.validate(CODE_MAX)?;
            }
        }
        Ok(Self {
            mode,
            scope,
            account,
            secret,
            archive_intent_issued:false,
        })
    }
    #[cfg(test)]
    pub(crate) fn fixture_v4_worker_input(mode:Mode,scope:OperationScope)->Self{
        // Fixed synthetic-only fake account for distinct zero-capability fixture.
        let buf=|text:&str,max|SecretBuffer::fixture(&text.encode_utf16().collect::<Vec<_>>(),max).unwrap();
        match mode{
            Mode::AppleAccount=>Self::checked(scope,mode,Some(buf("synthetic@example.invalid",ACCOUNT_MAX)),buf("synthetic-only",SECRET_MAX)).unwrap(),
            Mode::VerificationCode=>Self::checked(scope,mode,None,buf("123456",CODE_MAX)).unwrap(),
        }
    }
    #[cfg(test)]
    pub(crate) fn fixture_archive_intent(operation:[u8;32],epoch:u64)->ArchiveConnectIntent{
        let scope=OperationScope::new(operation,epoch).unwrap();
        let account=SecretBuffer::fixture(&[65],ACCOUNT_MAX).unwrap();
        let secret=SecretBuffer::fixture(&[66],SECRET_MAX).unwrap();
        let mut input=Self::checked(scope,Mode::AppleAccount,Some(account),secret).unwrap();
        let intent=input.take_archive_connect_intent().unwrap();
        assert!(input.take_archive_connect_intent().is_none());
        intent
    }
    /// Native Connect action plus actual successful Apple Account submission
    /// can mint exactly one archive intent for this operation. A 2FA prompt
    /// cannot do so; no credentials are copied by deriving this witness.
    pub fn take_archive_connect_intent(&mut self)->Option<ArchiveConnectIntent>{
        if self.mode!=Mode::AppleAccount||self.archive_intent_issued{return None}
        self.archive_intent_issued=true;
        Some(ArchiveConnectIntent{scope:self.scope})
    }
    /// Future trusted native adapter only. No persistence or automatic retry;
    /// no invoking this callback after cancellation. Consumes the input value.
    pub fn consume_login<R>(
        self,
        current: OperationScope,
        cancelled: bool,
        receiver: impl FnOnce(&[u16], &[u16]) -> R,
    ) -> Result<R, Error> {
        if cancelled {
            return Err(Error::Cancelled);
        }
        if current != self.scope {
            return Err(Error::StaleOperation);
        }
        if self.mode != Mode::AppleAccount {
            return Err(Error::InvalidInput);
        }
        Ok(receiver(
            self.account.as_ref().ok_or(Error::InvalidInput)?.units(),
            self.secret.units(),
        ))
    }
    pub fn consume_code<R>(
        self,
        current: OperationScope,
        cancelled: bool,
        receiver: impl FnOnce(&[u16]) -> R,
    ) -> Result<R, Error> {
        if cancelled {
            return Err(Error::Cancelled);
        }
        if current != self.scope {
            return Err(Error::StaleOperation);
        }
        if self.mode != Mode::VerificationCode {
            return Err(Error::InvalidInput);
        }
        Ok(receiver(self.secret.units()))
    }
}

// Standard DLGTEMPLATE and DLGITEMTEMPLATE layout. The Vec<u32> backing
// guarantees DWORD alignment, each control starts on DWORD boundary.
fn word(buf: &mut Vec<u16>, v: u16) {
    buf.push(v)
}
fn dword(buf: &mut Vec<u16>, v: u32) {
    buf.push(v as u16);
    buf.push((v >> 16) as u16)
}
fn text(buf: &mut Vec<u16>, v: &str) {
    buf.extend(v.encode_utf16());
    buf.push(0)
}
fn align(buf: &mut Vec<u16>) {
    if buf.len() % 2 != 0 {
        buf.push(0)
    }
}
fn item(buf: &mut Vec<u16>, style: u32, id: u16, class: u16, rect: [u16; 4], title: &str) {
    align(buf);
    dword(buf, style | WS_CHILD | WS_VISIBLE);
    dword(buf, 0);
    buf.extend(rect);
    word(buf, id);
    word(buf, 0xffff);
    word(buf, class);
    text(buf, title);
    word(buf, 0);
}
fn template(mode: Mode) -> Vec<u32> {
    let mut b = Vec::new();
    // Native owned modal, title remains accessible but no redundant titlebar.
    dword(&mut b, 0x80000000 | 0x00000040 | 0x00000800);
    dword(&mut b, 0);
    let login = mode == Mode::AppleAccount;
    word(&mut b, if login { 11 } else { 13 });
    b.extend([0, 0, 212, if login { 192 } else { 151 }]);
    word(&mut b, 0); word(&mut b, 0);
    text(&mut b, if login {"iPixly — Подключить iCloud"} else {"iPixly — Код подтверждения"});
    word(&mut b, 10); text(&mut b, "Segoe UI");
    item(&mut b,0x0d,111,0x82,[91,9,30,24],"");
    item(&mut b,1,103,0x82,[12,37,188,17],if login{"Подключить iCloud"}else{"Код подтверждения"});
    item(&mut b,1,104,0x82,[12,57,188,21],if login{"Войдите в Apple Account, чтобы сохранить фото из iCloud."}else{"Введите 6 цифр с доверенного устройства Apple."});
    if login {
        item(&mut b,0,0xffff,0x82,[20,83,172,10],"Apple Account");
        item(&mut b,WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL,ACCOUNT,0x81,[20,96,172,14],"");
        item(&mut b,0,0xffff,0x82,[20,117,172,10],"Пароль");
        item(&mut b,WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL | ES_PASSWORD,SECRET,0x81,[20,130,172,14],"");
    } else {
        for (index,id) in CODE_IDS.iter().enumerate() {
            item(&mut b,WS_TABSTOP|WS_BORDER|ES_PASSWORD|ES_NUMBER|1,*id,0x81,[20+index as u16*29,86,23,16],"");
        }
    }
    item(&mut b,1,REQUIRED_HINT,0x82,[12,if login{146}else{105},188,11],"");
    item(&mut b,1,112,0x82,[12,if login{155}else{114},188,10],if login{"Пароль не сохраняется."}else{"Код не сохраняется."});
    let y=if login{166}else{125};
    // Equal buttons, conventional Cancel then primary. Native default Enter.
    item(&mut b,WS_TABSTOP,CANCEL,0x80,[18,y,84,18],"Отмена");
    item(&mut b,WS_TABSTOP|1,OK,0x80,[110,y,84,18],"Продолжить");
    align(&mut b);
    b.chunks_exact(2).map(|x|u32::from(x[0])|(u32::from(x[1])<<16)).collect()
}

#[repr(C)]
struct PaintStruct{dc:isize,erase:i32,rect:[i32;4],restore:i32,inc_update:i32,reserved:[u8;32]}
#[link(name = "User32")]
unsafe extern "system" {
    fn IsWindow(hwnd: Hwnd) -> i32;
    fn GetForegroundWindow() -> Hwnd;
    fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
    fn GetAncestor(hwnd: Hwnd, flags: u32) -> Hwnd;
    fn DialogBoxIndirectParamW(
        instance: isize,
        template: *const c_void,
        parent: Hwnd,
        proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
        param: isize,
    ) -> isize;
    fn EndDialog(hwnd: Hwnd, result: isize) -> i32;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn GetDlgItem(hwnd: Hwnd, id: i32) -> Hwnd;
    fn SendMessageW(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize;
    fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
    fn GetWindowTextW(hwnd: Hwnd, buffer: *mut u16, max: i32) -> i32;
    fn SetWindowTextW(hwnd: Hwnd, text: *const u16) -> i32;
    fn SetFocus(hwnd:Hwnd)->Hwnd;
    fn GetParent(hwnd:Hwnd)->Hwnd;
    fn BeginPaint(hwnd:Hwnd,ps:*mut PaintStruct)->isize;
    fn EndPaint(hwnd:Hwnd,ps:*const PaintStruct)->i32;
    fn PostMessageW(hwnd:Hwnd,msg:u32,w:usize,l:isize)->i32;
    fn GetKeyState(key:i32)->i16;
    fn OpenClipboard(hwnd:Hwnd)->i32;
    fn CloseClipboard()->i32;
    fn GetClipboardData(format:u32)->isize;
    fn NotifyWinEvent(event:u32,hwnd:Hwnd,object:i32,child:i32);
}
#[link(name = "Kernel32")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn GlobalLock(handle:isize)->*const u16;
    fn GlobalUnlock(handle:isize)->i32;
    fn GlobalSize(handle:isize)->usize;
}
#[link(name = "Comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(
        hwnd: Hwnd,
        proc: unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize,
        id: usize,
        data: usize,
    ) -> i32;
    fn RemoveWindowSubclass(
        hwnd: Hwnd,
        proc: unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize,
        id: usize,
    ) -> i32;
    fn DefSubclassProc(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize;
}
fn native_owner(hwnd: Hwnd) -> bool {
    if hwnd == 0 {
        return false;
    }
    let mut pid = 0;
    unsafe {
        let foreground_root=GetAncestor(GetForegroundWindow(),2);
        let mut foreground_pid=0;
        let same_family=foreground_root==hwnd||(foreground_root!=0&&GetAncestor(foreground_root,3)==hwnd
            &&GetWindowThreadProcessId(foreground_root,&mut foreground_pid)!=0&&foreground_pid==GetCurrentProcessId());
        IsWindow(hwnd) != 0
            && GetAncestor(hwnd, 2) == hwnd
            && same_family
            && GetWindowThreadProcessId(hwnd, &mut pid) == GetCurrentThreadId()
            && pid == GetCurrentProcessId()
    }
}
unsafe extern "system" fn no_clipboard(
    hwnd: Hwnd,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    _data: usize,
) -> isize {
    match msg {
        // No programmatic or edit-menu cut/copy/paste/clear of these controls.
        0x0300..=0x0303 => 0,
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, no_clipboard, id);
            DefSubclassProc(hwnd, msg, w, l)
        },
        _ => unsafe { DefSubclassProc(hwnd, msg, w, l) },
    }
}
#[cfg(test)]
fn code_index(id:u16)->Option<usize>{CODE_IDS.iter().position(|x|*x==id)}
fn exact_paste(units:&[u16])->bool{units.len()==7 && units[6]==0 && units[..6].iter().all(|x|(48..=57).contains(x))}
unsafe fn focus_code(parent:Hwnd,index:usize){
    if let Some(id)=CODE_IDS.get(index){
        let h=unsafe{GetDlgItem(parent,*id as i32)};
        if h!=0{unsafe{SetFocus(h);SendMessageW(h,0xb1,0,-1);}}
    }
}
unsafe fn paste_code(parent:Hwnd){
    // Only invoked by a deliberate Ctrl+V / Shift+Insert in one native code
    // edit. Never read clipboard for Apple Account/password; no clipboard log.
    if unsafe{OpenClipboard(parent)}==0{return}
    let mut digits=[0u16;7];
    let mut valid=false;
    unsafe{
        let h=GetClipboardData(13); // CF_UNICODETEXT
        if h!=0 && GlobalSize(h)>=14{
            let p=GlobalLock(h);
            if !p.is_null(){
                for (i,x) in digits.iter_mut().enumerate(){*x=ptr::read(p.add(i));}
                valid=exact_paste(&digits);
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        if valid{
            for (i,id) in CODE_IDS.iter().enumerate(){
                let edit=GetDlgItem(parent,*id as i32);
                let mut one=[digits[i],0];
                SetWindowTextW(edit,one.as_ptr());SendMessageW(edit,EM_EMPTYUNDOBUFFER,0,0);
                ptr::write_volatile(&mut one[0],0);
            }
            focus_code(parent,5);
        }
    }
    for x in &mut digits{unsafe{ptr::write_volatile(x,0)}}
    compiler_fence(Ordering::SeqCst);
}
unsafe extern "system" fn code_edit(hwnd:Hwnd,msg:u32,w:usize,l:isize,id:usize,data:usize)->isize{
    let index=data;
    let parent=unsafe{GetParent(hwnd)};
    match msg{
        0x0f|0x318=>unsafe{
            let ctx=GetWindowLongPtrW(parent,DWLP_USER) as *mut DialogContext;
            if ctx.is_null()||!(*ctx).theme.active(){return DefSubclassProc(hwnd,msg,w,l)}
            if msg==0x318{
                return if (*ctx).theme.paint_digit(hwnd,w as isize){1}else{DefSubclassProc(hwnd,msg,w,l)}
            }
            let mut ps:PaintStruct=std::mem::zeroed();
            let dc=BeginPaint(hwnd,&mut ps);
            if dc!=0{(*ctx).theme.paint_digit(hwnd,dc);}
            EndPaint(hwnd,&ps);0
        },
        // Clipboard menu/programmatic paste remains blocked. Only the explicit
        // keyboard gesture below reads the six-digit code from clipboard.
        0x0300..=0x0303=>0,
        0x87=>unsafe{DefSubclassProc(hwnd,msg,w,l)|1}, // DLGC_WANTARROWS
        0x100=>{
            let ctrl=unsafe{GetKeyState(0x11)}<0;
            let shift=unsafe{GetKeyState(0x10)}<0;
            if (ctrl&&w==0x56)||(shift&&w==0x2d){unsafe{paste_code(parent)};return 0}
            match w{
                0x25 if index>0=>{unsafe{focus_code(parent,index-1)};return 0}
                0x27 if index<5=>{unsafe{focus_code(parent,index+1)};return 0}
                0x08 if index>0 && unsafe{GetWindowTextLengthW(hwnd)}==0=>{
                    let previous=unsafe{GetDlgItem(parent,CODE_IDS[index-1] as i32)};
                    unsafe{SetWindowTextW(previous,[0u16].as_ptr());SendMessageW(previous,EM_EMPTYUNDOBUFFER,0,0);focus_code(parent,index-1)}
                    return 0
                }
                _=>{}
            }
            unsafe{DefSubclassProc(hwnd,msg,w,l)}
        }
        0x102 if (48..=57).contains(&w)=>{
            unsafe{
                SendMessageW(hwnd,0xb1,0,-1);
                let result=DefSubclassProc(hwnd,msg,w,l);
                SendMessageW(hwnd,EM_EMPTYUNDOBUFFER,0,0);
                if index<5{focus_code(parent,index+1)}
                result
            }
        }
        0x102 if w!=8=>0, // native default Enter/Tab handled by dialog manager
        WM_NCDESTROY=>unsafe{RemoveWindowSubclass(hwnd,code_edit,id);DefSubclassProc(hwnd,msg,w,l)},
        _=>unsafe{DefSubclassProc(hwnd,msg,w,l)}
    }
}
fn configure_code(hwnd:Hwnd)->bool{
    for (index,id) in CODE_IDS.iter().enumerate(){
        let edit=unsafe{GetDlgItem(hwnd,*id as i32)};
        if edit==0{return false}
        unsafe{SendMessageW(edit,EM_SETLIMITTEXT,1,0);if SetWindowSubclass(edit,code_edit,2,index)==0{return false}}
    }
    true
}
fn read_code(hwnd:Hwnd)->Result<SecretBuffer,FormFailure>{
    let mut code=SecretBuffer::new(CODE_MAX);
    for id in CODE_IDS{
        let part=read(hwnd,id,1).map_err(|e|if e==Error::InvalidInput{FormFailure::Required(RequiredField::Code)}else{FormFailure::Native(e)})?;
        if part.len!=1||!(48..=57).contains(&part.units()[0]){return Err(FormFailure::Required(RequiredField::Code))}
        code.data[code.len]=part.units()[0];code.len+=1;
    }
    Ok(code)
}
fn configure(hwnd: Hwnd, id: u16, max: usize) -> bool {
    let edit = unsafe { GetDlgItem(hwnd, id.into()) };
    if edit == 0 {
        return false;
    }
    unsafe {
        SendMessageW(edit, EM_SETLIMITTEXT, max, 0);
        SetWindowSubclass(edit, no_clipboard, 1, 0) != 0
    }
}
fn read(hwnd: Hwnd, id: u16, max: usize) -> Result<SecretBuffer, Error> {
    let edit = unsafe { GetDlgItem(hwnd, id.into()) };
    if edit == 0 {
        return Err(Error::NativeFailure);
    }
    let len = unsafe { GetWindowTextLengthW(edit) };
    if len <= 0 || len as usize > max {
        return Err(Error::InvalidInput);
    }
    let mut value = SecretBuffer::new(max);
    let copied = unsafe { GetWindowTextW(edit, value.data.as_mut_ptr(), value.data.len() as i32) };
    if copied != len {
        return Err(Error::InvalidInput);
    }
    value.len = copied as usize;
    Ok(value)
}
// Match the pinned provider's basic ASCII email shape without allocating a
// String or logging credentials. Domain label semantics are left to Apple.
fn provider_email(units:&[u16])->bool{
    let Some(at)=units.iter().position(|x|*x==b'@' as u16) else{return false};
    let local=&units[..at];let domain=&units[at+1..];
    let alpha=|u:u16| (65..=90).contains(&u)||(97..=122).contains(&u);
    let digit=|u:u16| (48..=57).contains(&u);
    let local_ok=|u:u16|alpha(u)||digit(u)||[46,95,43,37,39,45].contains(&u);
    let domain_ok=|u:u16|alpha(u)||digit(u)||[46,45].contains(&u);
    let Some(dot)=domain.iter().rposition(|x|*x==46)else{return false};
    !local.is_empty()&&local.iter().copied().all(local_ok)&&dot>0&&domain[..dot].iter().copied().all(domain_ok)&&domain.len()-dot-1>=2&&domain[dot+1..].iter().copied().all(alpha)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum RequiredField{Account,Password,Code}
impl RequiredField{
    fn id(self)->u16{if self==Self::Account{ACCOUNT}else{SECRET}}
    fn hint(self)->&'static str{match self{Self::Account=>"Введите адрес электронной почты.",Self::Password=>"Введите пароль Apple Account.",Self::Code=>"Введите шестизначный код Apple."}}
    fn accepts(self,value:&SecretBuffer)->bool{match self{
        Self::Account=>value.validate(ACCOUNT_MAX).is_ok()&&provider_email(value.units()),
        Self::Password=>value.validate(SECRET_MAX).is_ok(),
        Self::Code=>value.validate(CODE_MAX).is_ok()&&value.len==CODE_MAX&&value.units().iter().all(|x|(48..=57).contains(x)),
    }}
}
enum FormFailure{Required(RequiredField),Native(Error)}
fn form_field(hwnd:Hwnd,field:RequiredField,max:usize)->Result<SecretBuffer,FormFailure>{
    let value=read(hwnd,field.id(),max).map_err(|e|if e==Error::InvalidInput{FormFailure::Required(field)}else{FormFailure::Native(e)})?;
    if !field.accepts(&value){return Err(FormFailure::Required(field))}
    Ok(value)
}
fn show_required(hwnd:Hwnd,field:RequiredField){
    let hint=unsafe{GetDlgItem(hwnd,REQUIRED_HINT.into())};let edit=unsafe{GetDlgItem(hwnd,field.id().into())};
    let message:Vec<u16>=field.hint().encode_utf16().chain([0]).collect();
    unsafe{
        if hint!=0{SetWindowTextW(hint,message.as_ptr());NotifyWinEvent(0x800c,hint,-4,0);}
        if field==RequiredField::Code{
            let index=CODE_IDS.iter().position(|id|GetWindowTextLengthW(GetDlgItem(hwnd,*id as i32))!=1).unwrap_or(0);focus_code(hwnd,index);
        }else if edit!=0{SetFocus(edit);}
    }
}
fn clear_inputs(hwnd: Hwnd) {
    for id in [ACCOUNT,SECRET,106,107,108,109,110] {
        let edit = unsafe { GetDlgItem(hwnd, id.into()) };
        if edit != 0 {
            unsafe {
                SetWindowTextW(edit, [0u16].as_ptr());
                SendMessageW(edit, EM_EMPTYUNDOBUFFER, 0, 0);
            }
        }
    }
}
struct DialogContext {
    mode: Mode,
    scope: OperationScope,
    result: Option<Result<OwnerInput, Error>>,
    theme: presentation::Theme,
}
// Never keep a Rust reference to the dialog context across a Win32 call:
// SendMessage/SetWindowText can re-enter this dialog procedure synchronously.
unsafe fn finish(hwnd: Hwnd, ctx: *mut DialogContext, result: Result<OwnerInput, Error>) {
    if unsafe { (*ctx).result.is_some() } {
        return;
    }
    unsafe {
        (*ctx).result = Some(result);
    }
    clear_inputs(hwnd);
    unsafe {
        EndDialog(hwnd, 1);
    }
}
unsafe extern "system" fn dialog_proc(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize {
    // No async callbacks retain the stack context beyond the synchronous modal.
    if msg == WM_INITDIALOG {
        let ctx = l as *mut DialogContext;
        if ctx.is_null() {
            return 0;
        }
        let mode = unsafe { (*ctx).mode };
        unsafe {
            SetWindowLongPtrW(hwnd, DWLP_USER, l);
        }
        let login = mode == Mode::AppleAccount;
        if (login && (!configure(hwnd, ACCOUNT, ACCOUNT_MAX)||!configure(hwnd,SECRET,SECRET_MAX)))
            || (!login && !configure_code(hwnd))
        {
            unsafe {
                finish(hwnd, ctx, Err(Error::NativeFailure));
            }
            return 1;
        }
        // Initialize a local value: SetWindowFont/SendMessage may re-enter
        // the modal procedure, which must not alias an outstanding mutable reference.
        let mut theme=presentation::Theme::new(unsafe{(*ctx).theme.dark()});
        unsafe { theme.initialize(hwnd); (*ctx).theme=theme; (*ctx).theme.apply_controls(hwnd); }
        return 1;
    }
    let p = unsafe { GetWindowLongPtrW(hwnd, DWLP_USER) } as *mut DialogContext;
    if !p.is_null() {
        if msg==0x02e0 && unsafe{(*p).mode==Mode::VerificationCode}{
            // Let dialog manager handle DPI first. Re-layout own six native
            // controls afterward with actual HWND font metrics/new DPI.
            unsafe{PostMessageW(hwnd,0x8065,0,0);}return 0
        }
        if msg==0x8065 && unsafe{(*p).mode==Mode::VerificationCode}{
            unsafe{presentation::layout_digits(hwnd);presentation::invalidate(hwnd);}return 1
        }
        if matches!(msg,0x133|0x136|0x138){return unsafe { (*p).theme.color(msg,w as isize,l) };}
        if msg==0x14 && unsafe{(*p).theme.erase_background(hwnd,w as isize)} {return 1;}
        if msg==0x2b && unsafe{(*p).theme.draw_button(hwnd,l,(*p).mode==Mode::AppleAccount)} {return 1;}
    }
    if msg==0x0201 && !p.is_null() && unsafe{(*p).mode==Mode::VerificationCode}{
        let x=(l as u16 as i16)as i32;let y=((l>>16)as u16 as i16)as i32;
        if let Some(index)=unsafe{presentation::digit_at(hwnd,x,y)}{
            unsafe{focus_code(hwnd,index);}return 1
        }
    }
    if msg==WM_COMMAND && (w>>16)&0xffff==0x300 && !p.is_null() && unsafe{(*p).mode==Mode::VerificationCode}{
        let edit=unsafe{GetDlgItem(hwnd,(w as u16)as i32)};
        if edit!=0{unsafe{presentation::invalidate(edit);}}
    }
    if msg==WM_COMMAND && matches!((w>>16)&0xffff,0x100|0x200) {
        // Focus accent changes on the native edit border only; no text access.
        unsafe{presentation::invalidate(hwnd);}
    }
    let cancelled = msg == WM_CLOSE || (msg == WM_COMMAND && (w as u16) == CANCEL);
    let accepted = msg == WM_COMMAND && (w as u16) == OK;
    if !cancelled && !accepted {
        return 0;
    }
    let ctx = unsafe { GetWindowLongPtrW(hwnd, DWLP_USER) } as *mut DialogContext;
    if ctx.is_null() {
        return 0;
    }
    if cancelled {
        unsafe {
            finish(hwnd, ctx, Err(Error::Cancelled));
        }
        return 1;
    }
    let mode = unsafe { (*ctx).mode };
    let result = (|| {
        let login = mode == Mode::AppleAccount;
        let account = if login {Some(form_field(hwnd,RequiredField::Account,ACCOUNT_MAX)?)}else{None};
        let secret = if login{form_field(hwnd,RequiredField::Password,SECRET_MAX)?}else{read_code(hwnd)?};
        OwnerInput::checked(unsafe { (*ctx).scope }, mode, account, secret).map_err(FormFailure::Native)
    })();
    match result{
        // The temporary SecretBuffers have already been dropped/zeroized.
        // Existing native edit content stays in the modal until valid submit or cancel.
        Err(FormFailure::Required(field))=>show_required(hwnd,field),
        Err(FormFailure::Native(e))=>unsafe{finish(hwnd,ctx,Err(e))},
        Ok(input)=>unsafe{finish(hwnd,ctx,Ok(input))},
    }
    1
}
/// Actual native modal, deliberately not wired to any application command.
/// Must run synchronously on verified owner UI thread. Tests never invoke it.
pub fn prompt(permit: OwnerPermit) -> Result<OwnerInput, Error> { prompt_themed(permit,true) }
/// Cosmetic choice only; same native owner and credential boundary.
pub fn prompt_themed(permit: OwnerPermit,dark:bool) -> Result<OwnerInput, Error> {
    if !native_owner(permit.owner) {
        return Err(Error::WrongOwner);
    }
    let mut ctx = DialogContext {
        mode: permit.mode,
        scope: permit.scope,
        result: None,
        theme:presentation::Theme::new(dark),
    };
    let layout = template(permit.mode);
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    if instance == 0 {
        return Err(Error::NativeFailure);
    }
    let result = unsafe {
        DialogBoxIndirectParamW(
            instance,
            layout.as_ptr().cast(),
            permit.owner,
            dialog_proc,
            (&mut ctx as *mut DialogContext) as isize,
        )
    };
    if result != 1 {
        return Err(Error::NativeFailure);
    }
    ctx.result.take().unwrap_or(Err(Error::NativeFailure))
}

/// Strict owner-confirmed UTC minute. No local-zone guess, offset conversion,
/// EXIF fallback or filesystem time. Matches the worker Grant time range.
pub fn parse_reference_utc_minute(value:&str)->Result<u64,Error>{
    let b=value.as_bytes();
    if b.len()!=16||b[4]!=b'-'||b[7]!=b'-'||b[10]!=b' '||b[13]!=b':'||b.iter().enumerate().any(|(i,x)|!matches!(i,4|7|10|13)&&!x.is_ascii_digit()){return Err(Error::InvalidInput)}
    let year=value[..4].parse::<u64>().map_err(|_|Error::InvalidInput)?;
    let month=value[5..7].parse::<usize>().map_err(|_|Error::InvalidInput)?;
    let day=value[8..10].parse::<u64>().map_err(|_|Error::InvalidInput)?;
    let hour=value[11..13].parse::<u64>().map_err(|_|Error::InvalidInput)?;
    let minute=value[14..16].parse::<u64>().map_err(|_|Error::InvalidInput)?;
    if !(2000..=2099).contains(&year)||!(1..=12).contains(&month)||hour>23||minute>59{return Err(Error::InvalidInput)}
    let leap=|y:u64|y%4==0&&(y%100!=0||y%400==0);
    let mut months=[31u64,28,31,30,31,30,31,31,30,31,30,31];
    if leap(year){months[1]+=1}
    if day==0||day>months[month-1]{return Err(Error::InvalidInput)}
    let days=(1970..year).map(|y|if leap(y){366}else{365}).sum::<u64>()+months[..month-1].iter().sum::<u64>()+day-1;
    Ok(((days*24+hour)*60+minute)*60000)
}
fn reference_template()->Vec<u32>{
    let mut b=Vec::new();
    dword(&mut b,0x80c80000|0x00000080|0x00000040|0x00000800);
    dword(&mut b,0);word(&mut b,4);
    b.extend([0,0,270,128]);word(&mut b,0);word(&mut b,0);
    text(&mut b,"iPixly — Проверка одного оригинала iCloud");
    word(&mut b,9);text(&mut b,"Segoe UI");
    item(&mut b,0,0xffff,0x82,[10,8,250,57],"Подтвердите известную дату и время съёмки скачанного неизменённого оригинала в UTC (не местное время). Формат: ГГГГ-ММ-ДД ЧЧ:ММ. Проверка сравнит единственный оригинал; ничего не добавит в архив.");
    item(&mut b,WS_TABSTOP|WS_BORDER|ES_AUTOHSCROLL,ACCOUNT,0x81,[10,68,250,16],"");
    item(&mut b,WS_TABSTOP|1,OK,0x80,[125,101,75,17],"Проверить");
    item(&mut b,WS_TABSTOP,CANCEL,0x80,[205,101,55,17],"Отмена");
    align(&mut b);b.chunks_exact(2).map(|x|u32::from(x[0])|(u32::from(x[1])<<16)).collect()
}
struct ReferenceContext{result:Option<Result<u64,Error>>}
unsafe extern "system" fn reference_proc(hwnd:Hwnd,msg:u32,w:usize,l:isize)->isize{
    if msg==WM_INITDIALOG{
        if l==0{return 0}
        unsafe{SetWindowLongPtrW(hwnd,DWLP_USER,l);}
        if !configure(hwnd,ACCOUNT,16){unsafe{(*(l as *mut ReferenceContext)).result=Some(Err(Error::NativeFailure));EndDialog(hwnd,1);}}
        return 1
    }
    let cancelled=msg==WM_CLOSE||(msg==WM_COMMAND&&(w as u16)==CANCEL);
    let accepted=msg==WM_COMMAND&&(w as u16)==OK;
    if !cancelled&&!accepted{return 0}
    let ctx=unsafe{GetWindowLongPtrW(hwnd,DWLP_USER)} as *mut ReferenceContext;
    if ctx.is_null()||unsafe{(*ctx).result.is_some()}{return 0}
    let result=if cancelled{Err(Error::Cancelled)}else{
        read(hwnd,ACCOUNT,16).and_then(|v|String::from_utf16(v.units()).map_err(|_|Error::InvalidInput)).and_then(|v|parse_reference_utc_minute(&v))
    };
    unsafe{(*ctx).result=Some(result)}
    clear_inputs(hwnd);
    unsafe{EndDialog(hwnd,1);}
    1
}
/// Native, explicit owner action only. No date, path or credentials from JS.
/// # Safety
/// Call on the actual foreground owner UI thread after verifying the current
/// binding and the user's one-file native selection. No background launch.
pub unsafe fn prompt_reference_utc_minute(owner:isize)->Result<u64,Error>{
    if !native_owner(owner){return Err(Error::WrongOwner)}
    let instance=unsafe{GetModuleHandleW(ptr::null())};if instance==0{return Err(Error::NativeFailure)}
    let layout=reference_template();let mut ctx=ReferenceContext{result:None};
    let result=unsafe{DialogBoxIndirectParamW(instance,layout.as_ptr().cast(),owner,reference_proc,(&mut ctx as *mut ReferenceContext) as isize)};
    if result!=1{return Err(Error::NativeFailure)}
    ctx.result.take().unwrap_or(Err(Error::NativeFailure))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_utc_minute_exact_and_no_implicit_zone(){
        assert_eq!(parse_reference_utc_minute("2000-01-01 00:00"),Ok(946684800000));
        assert_eq!(parse_reference_utc_minute("2099-12-31 23:59"),Ok(4102444740000));
        assert_eq!(parse_reference_utc_minute("2024-02-29 00:00"),Ok(1709164800000));
        for v in ["2023-02-29 00:00","2024-02-30 00:00","2024-04-31 00:00","2024-02-29 24:00","2024-02-29 23:60","1999-12-31 23:59","2100-01-01 00:00","2024-01-01T00:00","2024-01-01 00:00+03:00","2024-01-01 00:00Z","２０２４-01-01 00:00"]{assert!(parse_reference_utc_minute(v).is_err(),"{v}")}
    }
    fn scope() -> OperationScope {
        OperationScope::new([1; 32], 1).unwrap()
    }
    fn fixture(s: &str, max: usize) -> SecretBuffer {
        SecretBuffer::fixture(&s.encode_utf16().collect::<Vec<_>>(), max).unwrap()
    }
    fn layout_words(mode: Mode) -> Vec<u16> {
        template(mode)
            .iter()
            .flat_map(|x| [*x as u16, (*x >> 16) as u16])
            .collect()
    }
    fn skip_text(words: &[u16], mut p: usize) -> usize {
        while words[p] != 0 {
            p += 1
        }
        p + 1
    }
    fn controls(mode: Mode) -> Vec<(u16, u32, u16)> {
        let w = layout_words(mode);
        let count = w[4];
        let mut p = skip_text(&w, 11);
        p += 1;
        p = skip_text(&w, p);
        let mut out = Vec::new();
        for _ in 0..count {
            if p % 2 != 0 {
                p += 1
            }
            let style = u32::from(w[p]) | (u32::from(w[p + 1]) << 16);
            let id = w[p + 8];
            assert_eq!(w[p + 9], 0xffff);
            let class = w[p + 10];
            p = skip_text(&w, p + 11);
            assert_eq!(w[p], 0);
            p += 1;
            out.push((id, style, class));
        }
        out
    }
    #[test]
    #[ignore="isolated hidden native GDI fixture only; set IPIXY_DIALOG_FIXTURE_DIR"]
    fn hidden_native_dialog_visual_fixture(){
        #[repr(C)]
        struct Rect{l:i32,t:i32,r:i32,b:i32}
        #[repr(C)]
        struct BitmapInfo{size:u32,width:i32,height:i32,planes:u16,bits:u16,compression:u32,image_size:u32,xppm:i32,yppm:i32,used:u32,important:u32}
        #[link(name="user32")]
        unsafe extern "system"{
            fn CreateDialogIndirectParamW(instance:isize,template:*const c_void,parent:Hwnd,proc:unsafe extern "system" fn(Hwnd,u32,usize,isize)->isize,param:isize)->Hwnd;
            fn DestroyWindow(hwnd:Hwnd)->i32;
            fn IsWindowVisible(hwnd:Hwnd)->i32;
            fn GetClientRect(hwnd:Hwnd,rect:*mut Rect)->i32;
            fn GetWindowRect(hwnd:Hwnd,rect:*mut Rect)->i32;
            fn MapWindowPoints(from:Hwnd,to:Hwnd,point:*mut c_void,count:u32)->i32;
        }
        #[link(name="gdi32")]
        unsafe extern "system"{
            fn CreateCompatibleDC(dc:isize)->isize;
            fn DeleteDC(dc:isize)->i32;
            fn CreateDIBSection(dc:isize,info:*const BitmapInfo,usage:u32,bits:*mut *mut c_void,section:isize,offset:u32)->isize;
            fn SelectObject(dc:isize,obj:isize)->isize;
            fn DeleteObject(obj:isize)->i32;
            fn SaveDC(dc:isize)->i32;
            fn RestoreDC(dc:isize,saved:i32)->i32;
            fn SetViewportOrgEx(dc:isize,x:i32,y:i32,old:*mut c_void)->i32;
            fn IntersectClipRect(dc:isize,l:i32,t:i32,r:i32,b:i32)->i32;
        }
        let dir=std::path::PathBuf::from(std::env::var_os("IPIXY_DIALOG_FIXTURE_DIR").expect("explicit fixture directory"));
        assert!(dir.is_absolute()&&dir.is_dir());
        for (mode,name) in [(Mode::AppleAccount,"login"),(Mode::VerificationCode,"code")]{
            for dark in [true,false]{
                let mut ctx=DialogContext{mode,scope:scope(),result:None,theme:presentation::Theme::new(dark)};
                let layout=template(mode);
                unsafe{
                    let hwnd=CreateDialogIndirectParamW(GetModuleHandleW(ptr::null()),layout.as_ptr().cast(),0,dialog_proc,(&mut ctx as *mut DialogContext)as isize);
                    assert_ne!(hwnd,0);assert_eq!(IsWindowVisible(hwnd),0);assert!(ctx.result.is_none());
                    if mode==Mode::AppleAccount{
                        let dummy:Vec<u16>="synthetic@example.invalid".encode_utf16().chain([0]).collect();
                        SetWindowTextW(GetDlgItem(hwnd,ACCOUNT as i32),dummy.as_ptr());
                        let dummy:Vec<u16>="synthetic-only".encode_utf16().chain([0]).collect();
                        SetWindowTextW(GetDlgItem(hwnd,SECRET as i32),dummy.as_ptr());
                        assert!(form_field(hwnd,RequiredField::Account,ACCOUNT_MAX).is_ok());
                        assert!(form_field(hwnd,RequiredField::Password,SECRET_MAX).is_ok());
                    }else{
                        for (i,id) in CODE_IDS.iter().enumerate(){SendMessageW(GetDlgItem(hwnd,*id as i32),0x102,49+i,0);}
                        assert!(read_code(hwnd).is_ok_and(|x|x.units()==[49,50,51,52,53,54]));
                    }
                    let mut rect=Rect{l:0,t:0,r:0,b:0};assert_ne!(GetClientRect(hwnd,&mut rect),0);
                    let width=rect.r-rect.l;let height=rect.b-rect.t;
                    assert!((250..=1600).contains(&width)&&(200..=1600).contains(&height));
                    let dc=CreateCompatibleDC(0);assert_ne!(dc,0);
                    let size=(width*height*4)as usize;
                    let info=BitmapInfo{size:40,width,height:-height,planes:1,bits:32,compression:0,image_size:size as u32,xppm:0,yppm:0,used:0,important:0};
                    let mut bits=ptr::null_mut();
                    let bmp=CreateDIBSection(dc,&info,0,&mut bits,0,0);assert_ne!(bmp,0);assert!(!bits.is_null());
                    let old=SelectObject(dc,bmp);
                    // Print exactly the private hidden fixture HWND. No screen or
                    // desktop read, no activation or foreground input.
                    SendMessageW(hwnd,0x317,dc as usize,0x1e);
                    let mut centers=Vec::new();
                    if mode==Mode::VerificationCode{
                        // Hidden dialog WM_PRINT does not necessarily paint
                        // child EDIT text. Print each actual native masked EDIT
                        // into its own private aligned viewport; no fake glyph,
                        // no screenshot or desktop read.
                        for id in CODE_IDS{
                            let edit=GetDlgItem(hwnd,id as i32);
                            let mut r=Rect{l:0,t:0,r:0,b:0};assert_ne!(GetWindowRect(edit,&mut r),0);
                            MapWindowPoints(0,hwnd,(&mut r as *mut Rect).cast(),2);
                            centers.push(((r.l+r.r)/2,(r.t+r.b)/2,r.r-r.l,r.b-r.t));
                            let saved=SaveDC(dc);assert_ne!(saved,0);
                            SetViewportOrgEx(dc,r.l,r.t,ptr::null_mut());
                            IntersectClipRect(dc,0,0,r.r-r.l,r.b-r.t);
                            SendMessageW(edit,0x318,dc as usize,0x0c);
                            RestoreDC(dc,saved);
                        }
                    }
                    let data=std::slice::from_raw_parts(bits.cast::<u8>(),size);
                    if mode==Mode::VerificationCode && ctx.theme.active(){
                        assert_eq!(centers.len(),6);
                        let mut mask_count=None;
                        for (cx,cy,w,h) in centers{
                            let mut bounds=(i32::MAX,i32::MAX,i32::MIN,i32::MIN);let mut count=0;
                            for yy in cy-h/3..=cy+h/3{
                                for xx in cx-w/3..=cx+w/3{
                                    let offset=((yy*width+xx)*4)as usize;
                                    let rgb=&data[offset..offset+3];
                                    let is_mask=if dark{rgb.iter().all(|c|*c>230)}else{rgb.iter().all(|c|*c<40)};
                                    if is_mask{bounds.0=bounds.0.min(xx);bounds.1=bounds.1.min(yy);bounds.2=bounds.2.max(xx);bounds.3=bounds.3.max(yy);count+=1;}
                                }
                            }
                            assert!(count>0,"actual native mask must be visible");
                            assert_eq!(bounds.2-bounds.0,bounds.3-bounds.1);
                            assert!((bounds.0+bounds.2-2*cx).abs()<=2);
                            assert!((bounds.1+bounds.3-2*cy).abs()<=2);
                            if let Some(expected)=mask_count{assert_eq!(count,expected)}else{mask_count=Some(count);}
                        }
                    }
                    let mut bytes=Vec::with_capacity(size+54);
                    bytes.extend(b"BM");bytes.extend(((size+54)as u32).to_le_bytes());bytes.extend([0;4]);bytes.extend(54u32.to_le_bytes());
                    bytes.extend(40u32.to_le_bytes());bytes.extend(width.to_le_bytes());bytes.extend((-height).to_le_bytes());bytes.extend(1u16.to_le_bytes());bytes.extend(32u16.to_le_bytes());bytes.extend(0u32.to_le_bytes());bytes.extend((size as u32).to_le_bytes());bytes.extend([0;16]);bytes.extend(data);
                    let path=dir.join(format!("{name}-{}.bmp",if dark{"dark"}else{"light"}));
                    std::fs::write(path,bytes).unwrap();
                    SelectObject(dc,old);DeleteObject(bmp);DeleteDC(dc);
                    // Exercise the real modal submit handler with synthetic
                    // inputs after visual capture (modeless hidden test only).
                    SendMessageW(hwnd,WM_COMMAND,OK as usize,0);
                    let input=ctx.result.take().expect("native form result").expect("synthetic form accepted");
                    if mode==Mode::AppleAccount{
                        assert!(input.consume_login(scope(),false,|a,p|a.len()>0&&p.len()==14).unwrap());
                    }else{
                        assert!(input.consume_code(scope(),false,|c|c==[49,50,51,52,53,54]).unwrap());
                    }
                    if IsWindow(hwnd)!=0{clear_inputs(hwnd);DestroyWindow(hwnd);}
                }
            }
        }
    }
    #[test]
    fn actual_dialog_templates_have_native_masked_controls_and_no_hidden_password_default() {
        for mode in [Mode::AppleAccount, Mode::VerificationCode] {
            let c = controls(mode);
            let secret = c.iter().find(|x| x.0 == SECRET).unwrap();
            assert_eq!(secret.2, 0x81);
            assert_ne!(secret.1 & ES_PASSWORD, 0);
            assert_ne!(secret.1 & WS_TABSTOP, 0);
            assert_eq!(c.iter().any(|x| x.0 == ACCOUNT), mode == Mode::AppleAccount);
            assert!(c.iter().any(|x| x.0 == OK));
            assert!(c.iter().any(|x| x.0 == CANCEL));
        }
        let code=controls(Mode::VerificationCode);
        assert_eq!(code.iter().filter(|x|CODE_IDS.contains(&x.0)).count(),6);
        for id in CODE_IDS{let row=code.iter().find(|x|x.0==id).unwrap();assert_ne!(row.1&ES_PASSWORD,0);assert_ne!(row.1&ES_NUMBER,0);}
        assert!(exact_paste(&[49,50,51,52,53,54,0]));
        assert!(!exact_paste(&[49,50,51,52,53,54,55]));
        assert!(!exact_paste(&[49,50,51,52,53,32,0]));
        assert_eq!(code_index(110),Some(5));assert_eq!(code_index(101),None);
        assert_ne!(
            controls(Mode::VerificationCode)
                .iter()
                .find(|x| x.0 == SECRET)
                .unwrap()
                .1
                & ES_NUMBER,
            0
        );
    }
    #[test]
    fn form_validation_matches_provider_and_focuses_specific_required_field(){
        for valid in ["fixture@example.invalid","a+b@sub.example.org","O'Name@example.co"]{assert!(RequiredField::Account.accepts(&fixture(valid,ACCOUNT_MAX)));}
        for invalid in ["", "a", "a@b", "a@b.c", "a@@example.com", "a b@example.org", "@example.org", "a@.org", "a@x.12", "тест@example.org"]{assert!(!RequiredField::Account.accepts(&fixture(invalid,ACCOUNT_MAX)));}
        assert!(!RequiredField::Password.accepts(&fixture("",SECRET_MAX)));assert!(RequiredField::Password.accepts(&fixture("x",SECRET_MAX)));assert!(RequiredField::Password.accepts(&fixture("  ",SECRET_MAX)));
        assert!(RequiredField::Code.accepts(&fixture("001234",CODE_MAX)));for invalid in ["", "12345", "12345a", "１２３４５６"]{assert!(!RequiredField::Code.accepts(&fixture(invalid,CODE_MAX)));}
        assert_eq!(RequiredField::Account.id(),ACCOUNT);assert_eq!(RequiredField::Password.id(),SECRET);assert_eq!(RequiredField::Code.id(),SECRET);
        for mode in [Mode::AppleAccount,Mode::VerificationCode]{let hint=controls(mode).into_iter().find(|x|x.0==REQUIRED_HINT).unwrap();assert_eq!(hint.2,0x82);assert_eq!(hint.1&WS_TABSTOP,0);}
    }
    #[test]
    fn synthetic_login_and_code_one_shot_native_consumption() {
        let login = OwnerInput::checked(
            scope(),
            Mode::AppleAccount,
            Some(fixture("fixture@example.invalid", ACCOUNT_MAX)),
            fixture(" synthetic fixture ", SECRET_MAX),
        )
        .unwrap();
        assert!(
            login
                .consume_login(scope(), false, |a, p| a.len() > 0
                    && p.first() == Some(&32)
                    && p.last() == Some(&32))
                .unwrap()
        );
        let code = OwnerInput::checked(
            scope(),
            Mode::VerificationCode,
            None,
            fixture("001234", CODE_MAX),
        )
        .unwrap();
        assert!(
            code.consume_code(scope(), false, |c| c == [48, 48, 49, 50, 51, 52])
                .unwrap()
        );
        let code = OwnerInput::checked(
            scope(),
            Mode::VerificationCode,
            None,
            fixture("123456", CODE_MAX),
        )
        .unwrap();
        assert!(
            code.consume_login(scope(), false, |_, _| panic!("wrong mode"))
                .is_err()
        );
    }
    #[test]
    fn invalid_empty_control_oversize_code_and_scope_never_handoff() {
        assert!(
            OwnerInput::checked(
                scope(),
                Mode::AppleAccount,
                Some(fixture("fixture", ACCOUNT_MAX)),
                fixture("", SECRET_MAX)
            )
            .is_err()
        );
        assert!(
            OwnerInput::checked(
                scope(),
                Mode::AppleAccount,
                Some(fixture(" fixture", ACCOUNT_MAX)),
                fixture("test", SECRET_MAX)
            )
            .is_err()
        );
        assert!(
            OwnerInput::checked(
                scope(),
                Mode::AppleAccount,
                Some(fixture("fixture", ACCOUNT_MAX)),
                fixture("a\0b", SECRET_MAX)
            )
            .is_err()
        );
        assert!(
            OwnerInput::checked(
                scope(),
                Mode::VerificationCode,
                None,
                fixture("12345", CODE_MAX)
            )
            .is_err()
        );
        assert!(
            OwnerInput::checked(
                scope(),
                Mode::VerificationCode,
                None,
                fixture("12345x", CODE_MAX)
            )
            .is_err()
        );
        assert!(SecretBuffer::fixture(&[1; CODE_MAX + 1], CODE_MAX).is_err());
        assert!(
            unsafe { OwnerPermit::from_reviewed_owner_action(0, Mode::AppleAccount, scope()) }
                .is_err()
        );
    }
    #[test]
    fn cancelled_or_stale_native_operation_never_calls_receiver() {
        let input = OwnerInput::checked(
            scope(),
            Mode::VerificationCode,
            None,
            fixture("123456", CODE_MAX),
        )
        .unwrap();
        assert_eq!(
            input.consume_code(scope(), true, |_| panic!("cancelled")),
            Err(Error::Cancelled)
        );
        let input = OwnerInput::checked(
            scope(),
            Mode::VerificationCode,
            None,
            fixture("123456", CODE_MAX),
        )
        .unwrap();
        let next = OperationScope::new([1; 32], 2).unwrap();
        assert_eq!(
            input.consume_code(next, false, |_| panic!("stale epoch")),
            Err(Error::StaleOperation)
        );
        let input = OwnerInput::checked(
            scope(),
            Mode::AppleAccount,
            Some(fixture("fixture", ACCOUNT_MAX)),
            fixture("synthetic", SECRET_MAX),
        )
        .unwrap();
        let other = OperationScope::new([2; 32], 1).unwrap();
        assert_eq!(
            input.consume_login(other, false, |_, _| panic!("other operation")),
            Err(Error::StaleOperation)
        );
    }
}
