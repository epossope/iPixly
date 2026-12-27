//! Native presentation only. No credential text, message hooks on input,
//! WebView, account state or networking. All GDI handles scoped to the modal.
use std::{ffi::c_void, ptr};
type Handle = isize;
const fn rgb(hex: u32) -> u32 {
    ((hex >> 16) & 255) | (hex & 0xff00) | ((hex & 255) << 16)
}
#[derive(Clone, Copy)]
struct Palette {
    surface: u32,
    field: u32,
    text: u32,
    muted: u32,
    error: u32,
    border: u32,
    accent: u32,
    pressed: u32,
    hover: u32,
}
const DARK: Palette = Palette {
    surface: rgb(0x24262b),
    field: rgb(0x303238),
    text: rgb(0xf6f7fa),
    muted: rgb(0xbac2cf),
    error: rgb(0xffaaa2),
    border: rgb(0x45484f),
    accent: rgb(0x2878d9),
    pressed: rgb(0x1d66c2),
    hover: rgb(0x3a3d44),
};
const LIGHT: Palette = Palette {
    surface: rgb(0xf8f9fb),
    field: rgb(0xffffff),
    text: rgb(0x191c24),
    muted: rgb(0x515b69),
    error: rgb(0xa02e35),
    border: rgb(0xcbd3df),
    accent: rgb(0x0b6dcc),
    pressed: rgb(0x075bb0),
    hover: rgb(0xe1e8f3),
};
#[repr(C)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[repr(C)]
struct TextMetric {
    height:i32,ascent:i32,descent:i32,internal_leading:i32,external_leading:i32,ave_width:i32,max_width:i32,weight:i32,overhang:i32,digitized_x:i32,digitized_y:i32,
    first:u16,last:u16,default_char:u16,break_char:u16,italic:u8,underlined:u8,struck:u8,pitch:u8,charset:u8,
}
#[repr(C)]
struct Point{x:i32,y:i32}
#[repr(C)]
struct Hc {
    size: u32,
    flags: u32,
    scheme: *mut u16,
}
#[repr(C)]
struct DrawItem {
    control_type: u32,
    control_id: u32,
    item_id: u32,
    action: u32,
    state: u32,
    hwnd: Handle,
    dc: Handle,
    rect: Rect,
    data: usize,
}
#[link(name = "user32")]
unsafe extern "system" {
    fn SystemParametersInfoW(action: u32, param: u32, data: *mut c_void, flags: u32) -> i32;
    fn GetDlgItem(hwnd: Handle, id: i32) -> Handle;
    fn GetDlgCtrlID(hwnd: Handle) -> i32;
    fn SendMessageW(hwnd: Handle, msg: u32, w: usize, l: isize) -> isize;
    fn GetFocus() -> Handle;
    fn GetWindowTextLengthW(hwnd:Handle)->i32;
    fn GetWindowLongPtrW(hwnd: Handle, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Handle, index: i32, value: isize) -> isize;
    fn SetWindowPos(hwnd: Handle, after: Handle, x: i32, y: i32, w: i32, h: i32, flags: u32)
    -> i32;
    fn GetWindowRect(hwnd: Handle, rect: *mut Rect) -> i32;
    fn GetClientRect(hwnd: Handle, rect: *mut Rect) -> i32;
    fn GetDC(hwnd:Handle)->Handle;
    fn ReleaseDC(hwnd:Handle,dc:Handle)->i32;
    fn MapWindowPoints(from: Handle, to: Handle, point: *mut c_void, count: u32) -> i32;
    fn InvalidateRect(hwnd: Handle, rect: *const Rect, erase: i32) -> i32;
    fn GetDpiForWindow(hwnd: Handle) -> u32;
    fn DrawTextW(dc: Handle, text: *const u16, len: i32, rect: *mut Rect, flags: u32) -> i32;
    fn DrawFocusRect(dc: Handle, rect: *const Rect) -> i32;
    fn FillRect(dc: Handle, rect: *const Rect, brush: Handle) -> i32;
}
#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(
        hwnd: Handle,
        proc: unsafe extern "system" fn(Handle, u32, usize, isize, usize, usize) -> isize,
        id: usize,
        data: usize,
    ) -> i32;
    fn RemoveWindowSubclass(
        hwnd: Handle,
        proc: unsafe extern "system" fn(Handle, u32, usize, isize, usize, usize) -> isize,
        id: usize,
    ) -> i32;
    fn DefSubclassProc(hwnd: Handle, msg: u32, w: usize, l: isize) -> isize;
}
pub(super) unsafe fn invalidate(hwnd:Handle){unsafe{InvalidateRect(hwnd,ptr::null(),1);}}
const DRAW_BUTTON_ID: usize = 0x495058;
const BS_OWNERDRAW: usize = 0xb;
const BM_SETSTYLE: u32 = 0xf4;
const WM_GETDLGCODE: u32 = 0x87;
fn native_dialog_code(code: isize, default: bool) -> isize {
    (code & !0x30) | 0x2000 | if default { 0x10 } else { 0x20 }
}
fn owner_draw_style(request: usize) -> usize {
    (request & !0xf) | BS_OWNERDRAW
}

// Keep the normal native BUTTON HWND and selection/click/default behavior.
// The dialog manager occasionally swaps default/push styles on focus changes;
// retain its default semantics while keeping owner-draw as the visual type.
unsafe extern "system" fn button_style(
    hwnd: Handle,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    default: usize,
) -> isize {
    unsafe {
        match msg {
            WM_GETDLGCODE => {
                let code = DefSubclassProc(hwnd, msg, w, l);
                native_dialog_code(code, default != 0)
            }
            BM_SETSTYLE if matches!(w & 0xf, 0 | 1) => {
                let _ = SetWindowSubclass(hwnd, button_style, id, usize::from(w & 0xf == 1));
                DefSubclassProc(hwnd, msg, owner_draw_style(w), l)
            }
            0x82 => {
                RemoveWindowSubclass(hwnd, button_style, id);
                DefSubclassProc(hwnd, msg, w, l)
            }
            _ => DefSubclassProc(hwnd, msg, w, l),
        }
    }
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> Handle;
    fn GetTextMetricsW(dc:Handle,metrics:*mut TextMetric)->i32;
    fn CreatePen(style: i32, width: i32, color: u32) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn SetTextColor(dc: Handle, color: u32) -> u32;
    fn SetBkColor(dc: Handle, color: u32) -> u32;
    fn SetBkMode(dc: Handle, mode: i32) -> i32;
    fn MoveToEx(dc:Handle,x:i32,y:i32,old:*mut c_void)->i32;
    fn PolyBezierTo(dc:Handle,points:*const Point,count:u32)->i32;
    fn Ellipse(dc:Handle,left:i32,top:i32,right:i32,bottom:i32)->i32;
    fn RoundRect(dc: Handle, left: i32, top: i32, right: i32, bottom: i32, w: i32, h: i32) -> i32;
    fn CreateFontW(
        height: i32,
        width: i32,
        esc: i32,
        orient: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        out: u32,
        clip: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> Handle;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: Handle, kind: u32, data: *const c_void, size: u32) -> i32;
}
const DIGIT_IDS:[i32;6]=[102,106,107,108,109,110];
fn scaled(v:i32,dpi:u32)->i32{((i64::from(v)*i64::from(dpi.clamp(96,384))+48)/96) as i32}
fn digit_layout(width:i32,center_y:i32,line_height:i32,dpi:u32)->[(Rect,Rect);6]{
    let gap=scaled(7,dpi);
    let side=scaled(44,dpi).min((width-5*gap-scaled(16,dpi))/6).max(18);
    let total=6*side+5*gap;
    let start=(width-total)/2;
    let content_width=(side-scaled(10,dpi)).max(8);
    let content_height=(line_height+scaled(4,dpi)).clamp(8,(side-scaled(6,dpi)).max(8));
    std::array::from_fn(|i|{
        let left=start+i as i32*(side+gap);
        let top=center_y-side/2;
        let outer=Rect{left,top,right:left+side,bottom:top+side};
        let x=left+(side-content_width)/2;
        let y=top+(side-content_height)/2;
        (outer,Rect{left:x,top:y,right:x+content_width,bottom:y+content_height})
    })
}
fn empty_rect()->Rect{Rect{left:0,top:0,right:0,bottom:0}}
unsafe fn edit_line_height(edit:Handle,dpi:u32)->i32{
    unsafe{
        let dc=GetDC(edit);
        if dc==0{return scaled(18,dpi)}
        let font=SendMessageW(edit,0x31,0,0);
        let old=if font!=0{SelectObject(dc,font)}else{0};
        let mut tm:TextMetric=std::mem::zeroed();
        let result=if GetTextMetricsW(dc,&mut tm)!=0{tm.height}else{scaled(18,dpi)};
        if old!=0{SelectObject(dc,old);}
        ReleaseDC(edit,dc);result
    }
}
unsafe fn current_digit_layout(hwnd:Handle)->Option<[(Rect,Rect);6]>{
    unsafe{
        // 106 exists only in the six-box verification dialog. Login's 102
        // password field is not included in this specialized geometry.
        if GetDlgItem(hwnd,106)==0{return None}
        let edit=GetDlgItem(hwnd,102);
        let mut bounds=empty_rect();let mut client=empty_rect();
        if edit==0||GetWindowRect(edit,&mut bounds)==0||GetClientRect(hwnd,&mut client)==0{return None}
        MapWindowPoints(0,hwnd,(&mut bounds as *mut Rect).cast(),2);
        let dpi=GetDpiForWindow(hwnd).clamp(96,384);
        Some(digit_layout(client.right-client.left,(bounds.top+bounds.bottom)/2,edit_line_height(edit,dpi),dpi))
    }
}
pub(super) unsafe fn layout_digits(hwnd:Handle){
    unsafe{
        if let Some(layout)=current_digit_layout(hwnd){
            for (i,id) in DIGIT_IDS.iter().enumerate(){
                let h=GetDlgItem(hwnd,*id);
                if h==0{continue}
                let inner=layout[i].1;
                // Actual EDIT remains native and masked, centered inside the
                // separate square GDI cell; don't fake entered glyphs.
                SetWindowPos(h,0,inner.left,inner.top,inner.right-inner.left,inner.bottom-inner.top,0x0014);
                SendMessageW(h,0xd3,3,0); // centered single digit, no horizontal margin
            }
        }
    }
}

pub(super) unsafe fn digit_at(hwnd:Handle,x:i32,y:i32)->Option<usize>{
    unsafe{current_digit_layout(hwnd)}?.iter().position(|(r,_)|x>=r.left&&x<r.right&&y>=r.top&&y<r.bottom)
}
pub(super) struct Theme {
    dark: bool,
    p: Palette,
    background: Handle,
    field: Handle,
    heading: Handle,
    active: bool,
}
impl Theme {
    pub(super) fn new(dark: bool) -> Self {
        Self {
            dark,
            p: if dark { DARK } else { LIGHT },
            background: 0,
            field: 0,
            heading: 0,
            active: false,
        }
    }
    pub(super) fn dark(&self) -> bool {
        self.dark
    }
    pub(super) fn active(&self)->bool{self.active}
    pub(super) unsafe fn paint_digit(&self,edit:Handle,dc:Handle)->bool{
        unsafe{
            if !self.active||dc==0{return false}
            let mut r=empty_rect();if GetClientRect(edit,&mut r)==0{return false}
            FillRect(dc,&r,self.field);
            // Never fetch the digit. The real EDIT still owns masked input;
            // only its presence is painted as an original centered mask dot.
            if GetWindowTextLengthW(edit)==0{return true}
            let dpi=GetDpiForWindow(edit).clamp(96,384);
            let radius=scaled(3,dpi).max(2);
            let cx=(r.left+r.right)/2;let cy=(r.top+r.bottom)/2;
            let brush=CreateSolidBrush(self.p.text);let pen=CreatePen(0,1,self.p.text);
            if brush!=0&&pen!=0{
                let ob=SelectObject(dc,brush);let op=SelectObject(dc,pen);
                // Geometric center, independent of font baseline/leading.
                Ellipse(dc,cx-radius,cy-radius,cx+radius+1,cy+radius+1);
                SelectObject(dc,ob);SelectObject(dc,op);
            }
            if brush!=0{DeleteObject(brush);}
            if pen!=0{DeleteObject(pen);}
            true
        }
    }
    pub(super) unsafe fn initialize(&mut self, hwnd: Handle) {
        unsafe {
            let mut hc = Hc {
                size: size_of::<Hc>() as u32,
                flags: 0,
                scheme: ptr::null_mut(),
            };
            // Fail back to untouched OS high-contrast rendering if status is unknown.
            if SystemParametersInfoW(0x42, hc.size, (&mut hc as *mut Hc).cast(), 0) == 0
                || hc.flags & 1 != 0
            {
                return;
            }
            self.background = CreateSolidBrush(self.p.surface);
            self.field = CreateSolidBrush(self.p.field);
            if self.background == 0 || self.field == 0 {
                return;
            }
            self.active = true;
            let dark = i32::from(self.dark);
            let corner = 2u32;
            for (kind, value) in [
                (20, dark as u32),
                (33, corner),
                (34, self.p.border),
                (35, self.p.surface),
                (36, self.p.text),
            ] {
                let _ = DwmSetWindowAttribute(hwnd, kind, (&value as *const u32).cast(), 4);
            }
            let dpi = GetDpiForWindow(hwnd).clamp(96, 384);
            let face: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
            self.heading = CreateFontW(
                -((16 * dpi / 96) as i32),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                face.as_ptr(),
            );
            let title = GetDlgItem(hwnd, 103);
            if self.heading != 0 && title != 0 {
                SendMessageW(title, 0x30, self.heading as usize, 1);
            }
            for id in [101,102,106,107,108,109,110] {
                let edit = GetDlgItem(hwnd, id);
                if edit != 0 {
                    let margin = (6 * dpi / 96) as isize;
                    SendMessageW(edit, 0xd3, 3, margin | (margin << 16));
                }
            }
        }
    }
    pub(super) unsafe fn color(&self, msg: u32, dc: Handle, control: Handle) -> isize {
        unsafe {
            if !self.active {
                return 0;
            }
            match msg {
                0x133 => {
                    SetTextColor(dc, self.p.text);
                    SetBkColor(dc, self.p.field);
                    self.field
                }
                0x136 => self.background,
                0x138 => {
                    let id = GetDlgCtrlID(control);
                    SetTextColor(
                        dc,
                        if id == 104 || id == 112 {
                            self.p.muted
                        } else if id == 105 {
                            self.p.error
                        } else {
                            self.p.text
                        },
                    );
                    SetBkColor(dc, self.p.surface);
                    self.background
                }
                _ => 0,
            }
        }
    }
    // After initialization the context owns the palette. Win32 calls below
    // can re-enter the dialog, so the caller uses only shared access.
    pub(super) unsafe fn apply_controls(&self, hwnd: Handle) {
        unsafe {
            if !self.active {
                return;
            }
            for id in [1, 2] {
                let b = GetDlgItem(hwnd, id);
                if b != 0
                    && SetWindowSubclass(b, button_style, DRAW_BUTTON_ID, usize::from(id == 1)) != 0
                {
                    SendMessageW(b, BM_SETSTYLE, BS_OWNERDRAW, 1);
                }
            }
            SendMessageW(hwnd, 0x401, 1, 0); // DM_SETDEFID; Enter stays the native OK button.
            for id in [101,102,106,107,108,109,110] {
                let edit = GetDlgItem(hwnd, id);
                if edit != 0 {
                    let style = GetWindowLongPtrW(edit, -16) & !0x00800000;
                    let ex = GetWindowLongPtrW(edit, -20) & !0x00000200;
                    SetWindowLongPtrW(edit, -16, style);
                    SetWindowLongPtrW(edit, -20, ex);
                    SetWindowPos(edit, 0, 0, 0, 0, 0, 0x0237); // FRAMECHANGED, no move/size/z-order/activation.
                }
            }
            layout_digits(hwnd);
            InvalidateRect(hwnd, ptr::null(), 1);
        }
    }
    pub(super) unsafe fn erase_background(&self, hwnd: Handle, dc: Handle) -> bool {
        unsafe {
            if !self.active {
                return false;
            }
            let mut r = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetClientRect(hwnd, &mut r) == 0 {
                return false;
            }
            FillRect(dc, &r, self.background);
            let digit_cells=current_digit_layout(hwnd);
            // Draw a quiet flat edge just outside the ordinary native edit HWND,
            // so its caret, masked glyphs, text selection and focus remain native.
            for id in [101,102,106,107,108,109,110] {
                let edit = GetDlgItem(hwnd, id);
                if edit == 0 || GetWindowRect(edit, &mut r) == 0 {
                    continue;
                }
                MapWindowPoints(0, hwnd, (&mut r as *mut Rect).cast(), 2);
                let dpi=GetDpiForWindow(hwnd).clamp(96,384);
                let pad=(4*dpi/96) as i32;
                let cell=if let Some(layout)=digit_cells{
                    DIGIT_IDS.iter().position(|x|*x==id).map(|i|layout[i].0)
                }else{None};
                let frame=cell.unwrap_or(Rect{left:r.left-pad,top:r.top-pad,right:r.right+pad,bottom:r.bottom+pad});
                let pen = CreatePen(0, 1, if GetFocus()==edit{self.p.accent}else{self.p.border});
                if pen == 0 {
                    continue;
                }
                let ob = SelectObject(dc, self.field);
                let op = SelectObject(dc, pen);
                RoundRect(dc,frame.left,frame.top,frame.right,frame.bottom,scaled(10,dpi),scaled(10,dpi));
                SelectObject(dc, ob);
                SelectObject(dc, op);
                DeleteObject(pen);
            }
            true
        }
    }
    pub(super) unsafe fn draw_button(&self, dialog: Handle, l: isize, _login: bool) -> bool {
        unsafe {
            if !self.active || l == 0 {
                return false;
            }
            let d = &*(l as *const DrawItem);
            if d.control_type==5 && d.control_id==111 && GetDlgItem(dialog,111)==d.hwnd {
                FillRect(d.dc,&d.rect,self.background);
                let r=&d.rect;
                let side=(r.right-r.left).min(r.bottom-r.top);
                if side<12{return true}
                let x=r.left+(r.right-r.left-side)/2;let y=r.top+(r.bottom-r.top-side)/2;
                let point=|a:i32,b:i32|Point{x:x+a*side/32,y:y+b*side/32};
                let pen=CreatePen(0,(side/15).max(1),self.p.accent);
                if pen==0{return true}
                let old=SelectObject(d.dc,pen);
                let start=point(9,24);
                MoveToEx(d.dc,start.x,start.y,ptr::null_mut());
                // Original simple cloud contour; no Apple mark or external image.
                let points=[point(1,24),point(1,12),point(9,13),
                    point(9,3),point(24,3),point(24,14),
                    point(32,13),point(33,24),point(25,24),
                    point(20,24),point(14,24),point(9,24)];
                PolyBezierTo(d.dc,points.as_ptr(),points.len() as u32);
                SelectObject(d.dc,old);DeleteObject(pen);
                return true
            }
            if d.control_type != 4
                || !matches!(d.control_id, 1 | 2)
                || GetDlgItem(dialog, d.control_id as i32) != d.hwnd
            {
                return false;
            }
            let primary = d.control_id == 1;
            let pressed = d.state & 1 != 0;
            let hot = d.state & 0x40 != 0;
            let bg = if primary {
                if pressed || hot {
                    self.p.pressed
                } else {
                    self.p.accent
                }
            } else if pressed || hot {
                self.p.hover
            } else {
                self.p.field
            };
            let brush = CreateSolidBrush(bg);
            let pen = CreatePen(0, 1, if primary { bg } else { self.p.border });
            if brush == 0 || pen == 0 {
                if brush != 0 {
                    DeleteObject(brush);
                }
                if pen != 0 {
                    DeleteObject(pen);
                }
                return false;
            }
            FillRect(d.dc, &d.rect, self.background);
            let ob = SelectObject(d.dc, brush);
            let op = SelectObject(d.dc, pen);
            let r = &d.rect;
            let radius = (10 * GetDpiForWindow(d.hwnd).clamp(96, 384) / 96) as i32;
            RoundRect(d.dc, r.left, r.top, r.right, r.bottom, radius, radius);
            SelectObject(d.dc, ob);
            SelectObject(d.dc, op);
            DeleteObject(brush);
            DeleteObject(pen);
            SetBkMode(d.dc, 1);
            SetTextColor(d.dc, if primary { rgb(0xffffff) } else { self.p.text });
            let font = SendMessageW(d.hwnd, 0x31, 0, 0);
            let old_font = if font != 0 {
                SelectObject(d.dc, font)
            } else {
                0
            };
            let text = if primary {"Продолжить"} else {"Отмена"};
            let units: Vec<u16> = text.encode_utf16().collect();
            let mut rect = Rect {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            };
            DrawTextW(
                d.dc,
                units.as_ptr(),
                units.len() as i32,
                &mut rect,
                0x25 | 0x800,
            );
            if old_font != 0 {
                SelectObject(d.dc, old_font);
            }
            if GetFocus() == d.hwnd || d.state & 0x10 != 0 {
                let f = Rect {
                    left: r.left + 3,
                    top: r.top + 3,
                    right: r.right - 3,
                    bottom: r.bottom - 3,
                };
                DrawFocusRect(d.dc, &f);
            }
            true
        }
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        unsafe {
            for h in [self.background, self.field, self.heading] {
                if h != 0 {
                    DeleteObject(h);
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_button_default_semantics_and_x64_draw_abi() {
        assert_eq!(native_dialog_code(0x2020, true), 0x2010);
        assert_eq!(native_dialog_code(0x2010, false), 0x2020);
        assert_eq!(owner_draw_style(1), BS_OWNERDRAW);
        assert_eq!(owner_draw_style(0x100), 0x100 | BS_OWNERDRAW);
        assert_eq!(std::mem::offset_of!(DrawItem, hwnd), 24);
        assert_eq!(std::mem::offset_of!(DrawItem, dc), 32);
        assert_eq!(std::mem::offset_of!(DrawItem, rect), 40);
        assert_eq!(std::mem::size_of::<DrawItem>(), 64);
    }
    #[test]
    fn square_digit_cells_and_centered_native_edit_at_multiple_dpi(){
        for dpi in [96,120,144,192,288,384]{
            let width=scaled(371,dpi);let center=scaled(200,dpi);
            let cells=digit_layout(width,center,scaled(18,dpi),dpi);
            let side=cells[0].0.right-cells[0].0.left;
            for (i,(outer,inner)) in cells.iter().enumerate(){
                assert_eq!(outer.right-outer.left,side);assert_eq!(outer.bottom-outer.top,side);
                assert!((outer.left+outer.right-inner.left-inner.right).abs()<=1);
                assert!((outer.top+outer.bottom-inner.top-inner.bottom).abs()<=1);
                assert!(inner.left>outer.left&&inner.right<outer.right&&inner.top>outer.top&&inner.bottom<outer.bottom);
                if i>0{assert_eq!(outer.left-cells[i-1].0.right,scaled(7,dpi));}
            }
            assert!((cells[0].0.left-(width-cells[5].0.right)).abs()<=1);
        }
    }
    #[test]
    fn palette_matches_app_and_is_not_constant_dark() {
        assert_eq!(DARK.surface, rgb(0x24262b));
        assert_eq!(LIGHT.surface, rgb(0xf8f9fb));
        assert_ne!(DARK.text, LIGHT.text);
        assert_ne!(DARK.field, LIGHT.field);
        assert!(!Theme::new(true).active);
    }
}
