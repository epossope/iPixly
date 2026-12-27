//! Native owner focus validation for explicit iCloud sign-in only.
use windows::Win32::{
    Foundation::HWND,
    System::Threading::{GetCurrentProcessId,GetCurrentThreadId},
    UI::WindowsAndMessaging::{GetAncestor,GetForegroundWindow,GetWindowThreadProcessId,IsWindow,IsWindowVisible,IsIconic,SetForegroundWindow,GA_ROOT,GA_ROOTOWNER},
};
/// Must run on the actual owner UI thread. Tauri's logical focus flag is not
/// authoritative for a WebView/HTML dialog. Check the native top-level HWND
/// and its actual foreground root; explicit click may request activation once.
pub(super) fn owner_foreground(hwnd:HWND,activate:bool)->bool{
    unsafe{
        let mut pid=0;
        if hwnd.0.is_null()||!IsWindow(Some(hwnd)).as_bool()||!IsWindowVisible(hwnd).as_bool()||IsIconic(hwnd).as_bool()||GetAncestor(hwnd,GA_ROOT)!=hwnd
            ||GetWindowThreadProcessId(hwnd,Some(&mut pid))!=GetCurrentThreadId()||pid!=GetCurrentProcessId(){return false}
        let belongs=||{
            let foreground=GetForegroundWindow();
            let root=GetAncestor(foreground,GA_ROOT);
            if root==hwnd{return true}
            let mut root_pid=0;
            !root.0.is_null()&&GetAncestor(root,GA_ROOTOWNER)==hwnd&&GetWindowThreadProcessId(root,Some(&mut root_pid))!=0&&root_pid==pid
        };
        if belongs(){return true}
        if activate{let _=SetForegroundWindow(hwnd);}
        belongs()
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn no_null_owner_activation(){assert!(!owner_foreground(HWND::default(),true));}
}
