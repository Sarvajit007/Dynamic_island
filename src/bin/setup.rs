#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use selabar_lib::backend::installer::{self, InstallOptions};
use selabar_lib::ui::d2d::{Color, D2dEngine, Rect, TextStyle};
use selabar_lib::ui::icons::IconId;
use std::ffi::c_void;
use std::path::PathBuf;
use std::process::Command;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, EndPaint, InvalidateRect, SelectObject, SetBkColor, SetTextColor,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, FF_DONTCARE, FW_NORMAL, HBITMAP, HBRUSH, HDC, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetCursor,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, CW_USEDEFAULT,
    EN_KILLFOCUS, EN_SETFOCUS, ES_AUTOHSCROLL, GWLP_USERDATA, HICON, HMENU, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDC_HAND, IMAGE_ICON, LR_DEFAULTCOLOR, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_SETICON, WNDCLASSW,
    WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo.png");
const CLIENT_W_DIP: f32 = 540.0;
const CLIENT_H_DIP: f32 = 456.0;

const ID_EDIT_DIR: isize = 101;
const WM_APP_INSTALL_DONE: u32 = WM_APP + 17;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn load_payload() -> Result<Vec<u8>, String> {
    #[cfg(feature = "setup-payload")]
    {
        use flate2::read::GzDecoder;
        use std::io::Read;

        const GZ_BYTES: &[u8] = include_bytes!("../../target/release/SelaBar.exe.gz");
        let mut decoder = GzDecoder::new(GZ_BYTES);
        let mut out = Vec::with_capacity(15 * 1024 * 1024);
        decoder
            .read_to_end(&mut out)
            .map_err(|e| format!("Gagal mengekstrak payload SelaBar.exe: {}", e))?;
        return Ok(out);
    }

    #[cfg(not(feature = "setup-payload"))]
    {
        let sibling = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("SelaBar.exe")));
        if let Some(p) = sibling {
            if p.is_file() {
                return std::fs::read(&p)
                    .map_err(|e| format!("Gagal membaca '{}': {}", p.display(), e));
            }
        }
        Err(
            "Setup ini dibuat tanpa payload tersemat (build dengan --features setup-payload atau taruh SelaBar.exe di sebelah Setup)."
                .to_string(),
        )
    }
}

/// Applies Windows 11/10 dark titlebar, obsidian caption color, and subtle border via dynamic dwmapi.dll.
fn apply_dark_titlebar(hwnd: HWND) {
    type DwmSetAttrFn = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
    unsafe {
        let dll = to_wide("dwmapi.dll");
        let Ok(hmod) = LoadLibraryW(PCWSTR(dll.as_ptr())) else {
            return;
        };
        let Some(proc) = GetProcAddress(hmod, PCSTR(b"DwmSetWindowAttribute\0".as_ptr())) else {
            return;
        };
        let dwm_set: DwmSetAttrFn = std::mem::transmute(proc);
        let dark: u32 = 1;
        // DWMWA_USE_IMMERSIVE_DARK_MODE (20 on Win10 2004+/Win11, 19 on older Win10)
        let _ = dwm_set(hwnd, 20, (&dark as *const u32).cast(), 4);
        let _ = dwm_set(hwnd, 19, (&dark as *const u32).cast(), 4);
        // DWMWA_CAPTION_COLOR (35): COLORREF 0x00BBGGRR for #0B0C10
        let caption_col: u32 = 0x0010_0C0B;
        let _ = dwm_set(hwnd, 35, (&caption_col as *const u32).cast(), 4);
        // DWMWA_TEXT_COLOR (36): #E2E8F0
        let text_col: u32 = 0x00F0_E8E2;
        let _ = dwm_set(hwnd, 36, (&text_col as *const u32).cast(), 4);
        // DWMWA_BORDER_COLOR (34): #262936
        let border_col: u32 = 0x0036_2926;
        let _ = dwm_set(hwnd, 34, (&border_col as *const u32).cast(), 4);
    }
}

fn load_app_icon(hinst: HINSTANCE, size_px: i32) -> HICON {
    unsafe {
        LoadImageW(
            Some(hinst),
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            size_px,
            size_px,
            LR_DEFAULTCOLOR,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default()
    }
}

fn make_edit_font(height_px: i32) -> HFONT {
    let face = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            -height_px,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

fn get_hwnd_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 2];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn set_text(hwnd: HWND, txt: &str) {
    let w = to_wide(txt);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn pick_folder(owner: HWND, initial: &str) -> Option<String> {
    unsafe {
        let init_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<String> {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dlg.GetOptions().ok()?;
            dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .ok()?;
            let title = to_wide("Pilih Folder Instalasi SelaBar");
            let _ = dlg.SetTitle(PCWSTR(title.as_ptr()));
            if !initial.trim().is_empty() {
                let init_w = to_wide(initial.trim());
                if let Ok(folder_item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(init_w.as_ptr()), None)
                {
                    let _ = dlg.SetFolder(&folder_item);
                }
            }
            if dlg.Show(Some(owner)).is_err() {
                return None;
            }
            let item = dlg.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0.cast()));
            path
        })();
        if init_ok {
            CoUninitialize();
        }
        res
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitId {
    None,
    Browse,
    OptStartMenu,
    OptDesktop,
    OptStartup,
    OptLaunch,
    Install,
    Cancel,
    OpenFolder,
    Finish,
}

enum SetupPhase {
    Ready,
    Installing,
    Done {
        dest_exe: PathBuf,
        launched: bool,
    },
}

struct InstallOutcome {
    result: Result<PathBuf, String>,
    launched: bool,
}

struct BackBuffer {
    dc: HDC,
    bmp: HBITMAP,
    w: u32,
    h: u32,
}

impl BackBuffer {
    fn new() -> Self {
        Self {
            dc: HDC::default(),
            bmp: HBITMAP::default(),
            w: 0,
            h: 0,
        }
    }

    fn ensure(&mut self, w: u32, h: u32) -> Option<HDC> {
        let w = w.max(1);
        let h = h.max(1);
        if !self.dc.0.is_null() && self.w == w && self.h == h {
            return Some(self.dc);
        }
        self.release();
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.0.is_null() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let _ = SelectObject(dc, bmp.into());
            self.dc = dc;
            self.bmp = bmp;
            self.w = w;
            self.h = h;
            Some(dc)
        }
    }

    fn release(&mut self) {
        unsafe {
            if !self.bmp.0.is_null() {
                let _ = DeleteObject(self.bmp.into());
                self.bmp = HBITMAP::default();
            }
            if !self.dc.0.is_null() {
                let _ = DeleteDC(self.dc);
                self.dc = HDC::default();
            }
            self.w = 0;
            self.h = 0;
        }
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        self.release();
    }
}

struct SetupState {
    d2d: Option<D2dEngine>,
    backbuf: BackBuffer,
    edit_dir: HWND,
    edit_brush: HBRUSH,
    edit_font: HFONT,
    edit_focused: bool,
    dpi: f32,

    opts: InstallOptions,
    phase: SetupPhase,
    status_text: String,
    status_is_error: bool,

    hover: HitId,
    pressed: HitId,
    tracking_mouse: bool,
}

impl Drop for SetupState {
    fn drop(&mut self) {
        unsafe {
            if !self.edit_brush.0.is_null() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            if !self.edit_font.0.is_null() {
                let _ = DeleteObject(self.edit_font.into());
            }
        }
    }
}

// Layout geometry in logical DIPs (540 x 456)
const R_INPUT_BOX: Rect = Rect::new(24.0, 134.0, 392.0, 38.0);
const R_BTN_BROWSE: Rect = Rect::new(424.0, 134.0, 92.0, 38.0);
const R_OPTS_CARD: Rect = Rect::new(24.0, 202.0, 492.0, 156.0);
const R_BTN_CANCEL: Rect = Rect::new(294.0, 409.0, 88.0, 36.0);
const R_BTN_INSTALL: Rect = Rect::new(390.0, 409.0, 126.0, 36.0);
const R_BTN_OPEN_FOLDER: Rect = Rect::new(278.0, 409.0, 114.0, 36.0);
const R_BTN_FINISH: Rect = Rect::new(400.0, 409.0, 116.0, 36.0);

fn opt_row_rect(idx: usize) -> Rect {
    let row_h = R_OPTS_CARD.h / 4.0;
    Rect::new(
        R_OPTS_CARD.x,
        R_OPTS_CARD.y + idx as f32 * row_h,
        R_OPTS_CARD.w,
        row_h,
    )
}

impl SetupState {
    fn hit_test(&self, x: f32, y: f32) -> HitId {
        match self.phase {
            SetupPhase::Ready => {
                if R_BTN_BROWSE.contains(x, y) {
                    return HitId::Browse;
                }
                if R_BTN_INSTALL.contains(x, y) {
                    return HitId::Install;
                }
                if R_BTN_CANCEL.contains(x, y) {
                    return HitId::Cancel;
                }
                if opt_row_rect(0).contains(x, y) {
                    return HitId::OptStartMenu;
                }
                if opt_row_rect(1).contains(x, y) {
                    return HitId::OptDesktop;
                }
                if opt_row_rect(2).contains(x, y) {
                    return HitId::OptStartup;
                }
                if opt_row_rect(3).contains(x, y) {
                    return HitId::OptLaunch;
                }
                HitId::None
            }
            SetupPhase::Installing => HitId::None,
            SetupPhase::Done { .. } => {
                if R_BTN_OPEN_FOLDER.contains(x, y) {
                    return HitId::OpenFolder;
                }
                if R_BTN_FINISH.contains(x, y) {
                    return HitId::Finish;
                }
                HitId::None
            }
        }
    }

    fn invalidate(&self, hwnd: HWND) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    fn render(&mut self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        if hdc.0.is_null() {
            return;
        }
        let mut cr = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut cr);
        }
        let phys_w = (cr.right - cr.left).max(1) as u32;
        let phys_h = (cr.bottom - cr.top).max(1) as u32;
        let scale = (self.dpi / 96.0).max(0.75);
        let cw = phys_w as f32 / scale;
        let ch = phys_h as f32 / scale;

        if let Some(mem_dc) = self.backbuf.ensure(phys_w, phys_h) {
            if let Some(d2d) = self.d2d.as_mut() {
                if d2d.begin_frame(mem_dc, phys_w, phys_h, scale) {
                    draw_setup_ui(
                        d2d,
                        cw,
                        ch,
                        &self.phase,
                        &self.opts,
                        self.edit_focused,
                        &self.status_text,
                        self.status_is_error,
                        self.hover,
                        self.pressed,
                    );
                    d2d.end_frame();
                }
            }
            unsafe {
                let _ = BitBlt(
                    hdc,
                    0,
                    0,
                    phys_w as i32,
                    phys_h as i32,
                    Some(mem_dc),
                    0,
                    0,
                    SRCCOPY,
                );
            }
        }
        unsafe {
            let _ = EndPaint(hwnd, &ps);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_setup_ui(
    d2d: &mut D2dEngine,
    cw: f32,
    ch: f32,
    phase: &SetupPhase,
    opts: &InstallOptions,
    edit_focused: bool,
    status_text: &str,
    status_is_error: bool,
    hover: HitId,
    pressed: HitId,
) {
    // 1. Deep Obsidian canvas
    d2d.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgb(11, 12, 16));

    // Subtle atmospheric top ambient glow matching SelaBar's signature Aurora palette
    let is_done = matches!(phase, SetupPhase::Done { .. });
    if is_done {
        d2d.fill_radial_glow(
            cw * 0.5,
            10.0,
            240.0,
            120.0,
            Color::rgba(52, 211, 153, 0.14),
            Color::rgba(52, 211, 153, 0.0),
        );
    } else {
        d2d.fill_radial_glow(
            110.0,
            0.0,
            220.0,
            115.0,
            Color::rgba(56, 189, 248, 0.13),
            Color::rgba(56, 189, 248, 0.0),
        );
        d2d.fill_radial_glow(
            cw - 90.0,
            8.0,
            200.0,
            100.0,
            Color::rgba(129, 140, 248, 0.11),
            Color::rgba(129, 140, 248, 0.0),
        );
    }

    // 2. Branded Header
    let logo_r = Rect::new(24.0, 22.0, 50.0, 50.0);
    d2d.fill_rounded_rect(logo_r, 13.0, Color::rgb(18, 20, 27));
    d2d.draw_image_bytes("selabar_setup_logo", LOGO_PNG, logo_r.inset(3.0, 3.0), 10.0, 1.0, true);
    d2d.stroke_rounded_rect(logo_r, 13.0, 1.0, Color::white(0.13));

    let heading = if is_done {
        "Instalasi Selesai"
    } else {
        "Install SelaBar"
    };
    let head_st = TextStyle::default()
        .size(20.5)
        .bold()
        .color(Color::rgb(248, 250, 252))
        .nowrap();
    let (head_w, _) = d2d.measure_text(heading, 340.0, &head_st);
    d2d.draw_text(heading, Rect::new(88.0, 23.0, head_w + 6.0, 26.0), &head_st);

    // Version pill badge right beside title
    let ver_txt = concat!("v", env!("CARGO_PKG_VERSION"));
    let ver_st = TextStyle::default()
        .size(10.5)
        .semibold()
        .color(if is_done {
            Color::rgb(110, 231, 183)
        } else {
            Color::rgb(125, 211, 252)
        })
        .center()
        .vcenter()
        .nowrap();
    let ver_pill = Rect::new(88.0 + head_w + 10.0, 26.5, 48.0, 20.0);
    d2d.fill_rounded_rect(
        ver_pill,
        10.0,
        if is_done {
            Color::rgba(16, 185, 129, 0.16)
        } else {
            Color::rgba(56, 189, 248, 0.14)
        },
    );
    d2d.stroke_rounded_rect(
        ver_pill,
        10.0,
        1.0,
        if is_done {
            Color::rgba(52, 211, 153, 0.35)
        } else {
            Color::rgba(56, 189, 248, 0.32)
        },
    );
    d2d.draw_text(ver_txt, ver_pill, &ver_st);

    // Clean subtitle (DirectWrite never interprets '&' as accelerator underline!)
    let subtitle = if is_done {
        "SelaBar telah terpasang dan siap menemani desktop Anda"
    } else {
        "Dynamic Notch & Desktop AI Companion untuk Windows"
    };
    d2d.draw_text(
        subtitle,
        Rect::new(88.0, 52.0, cw - 112.0, 20.0),
        &TextStyle::default()
            .size(12.2)
            .color(Color::rgb(148, 163, 184))
            .nowrap(),
    );

    // Header divider hairline
    d2d.draw_line(24.0, 92.0, cw - 24.0, 92.0, 1.0, Color::white(0.07));

    // 3. Body Content
    match phase {
        SetupPhase::Ready | SetupPhase::Installing => {
            let disabled = matches!(phase, SetupPhase::Installing);

            // Section 1: Install Path
            d2d.draw_text(
                "LOKASI INSTALASI",
                Rect::new(26.0, 108.0, 240.0, 18.0),
                &TextStyle::default()
                    .size(10.5)
                    .semibold()
                    .color(Color::rgb(148, 163, 184))
                    .nowrap(),
            );

            let input_bg = Color::rgb(20, 21, 29);
            let input_border = if edit_focused && !disabled {
                Color::rgba(56, 189, 248, 0.72)
            } else {
                Color::white(0.11)
            };
            d2d.fill_rounded_rect(R_INPUT_BOX, 10.0, input_bg);
            d2d.stroke_rounded_rect(R_INPUT_BOX, 10.0, if edit_focused { 1.3 } else { 1.0 }, input_border);

            draw_button(
                d2d,
                R_BTN_BROWSE,
                "Ubah...",
                Some(IconId::Folder),
                false,
                disabled,
                hover == HitId::Browse,
                pressed == HitId::Browse,
            );

            d2d.draw_text(
                "Tidak memerlukan hak Administrator — data tersimpan aman di folder pengguna.",
                Rect::new(26.0, 177.0, cw - 52.0, 16.0),
                &TextStyle::default()
                    .size(11.0)
                    .color(Color::rgb(100, 116, 139))
                    .nowrap(),
            );

            // Section 2: Options Card (4 clean custom-painted checkboxes)
            d2d.fill_rounded_rect(R_OPTS_CARD, 14.0, Color::rgb(18, 19, 27));
            d2d.stroke_rounded_rect(R_OPTS_CARD, 14.0, 1.0, Color::white(0.08));

            let rows: [(HitId, bool, &str); 4] = [
                (
                    HitId::OptStartMenu,
                    opts.start_menu_shortcut,
                    "Buat shortcut di Start Menu",
                ),
                (
                    HitId::OptDesktop,
                    opts.desktop_shortcut,
                    "Buat shortcut di Desktop",
                ),
                (
                    HitId::OptStartup,
                    opts.start_on_boot,
                    "Jalankan otomatis saat Windows menyala",
                ),
                (
                    HitId::OptLaunch,
                    opts.launch_after,
                    "Jalankan SelaBar setelah selesai",
                ),
            ];
            for (idx, (id, checked, label)) in rows.iter().enumerate() {
                let rr = opt_row_rect(idx);
                if !disabled && hover == *id {
                    let inset_r = rr.inset(4.0, 3.0);
                    d2d.fill_rounded_rect(inset_r, 9.0, Color::white(0.045));
                }
                if idx > 0 {
                    d2d.draw_line(
                        R_OPTS_CARD.x + 14.0,
                        rr.y,
                        R_OPTS_CARD.right() - 14.0,
                        rr.y,
                        1.0,
                        Color::white(0.055),
                    );
                }

                // Rounded 18x18 checkbox
                let cb = Rect::new(rr.x + 15.0, rr.center_y() - 9.0, 18.0, 18.0);
                let alpha = if disabled { 0.48 } else { 1.0 };
                if *checked {
                    d2d.fill_rounded_rect(cb, 5.5, Color::rgb(56, 189, 248).with_alpha(alpha));
                    d2d.draw_icon(
                        IconId::Check,
                        cb.inset(3.5, 3.5),
                        Color::rgb(10, 12, 18).with_alpha(alpha),
                        2.3,
                        1.0,
                    );
                } else {
                    d2d.fill_rounded_rect(cb, 5.5, Color::rgb(26, 28, 38).with_alpha(alpha));
                    d2d.stroke_rounded_rect(
                        cb,
                        5.5,
                        1.1,
                        Color::white(if hover == *id { 0.34 } else { 0.20 } * alpha),
                    );
                }

                d2d.draw_text(
                    label,
                    Rect::new(cb.right() + 12.0, rr.y, rr.w - 58.0, rr.h),
                    &TextStyle::default()
                        .size(13.0)
                        .color(Color::rgb(226, 232, 240).with_alpha(alpha))
                        .vcenter()
                        .nowrap(),
                );
            }

            // Full, unclipped uninstall info note
            d2d.fill_circle(30.0, 377.0, 2.5, Color::rgb(100, 116, 139));
            d2d.draw_text(
                "Terdaftar di Windows Settings › Apps untuk uninstall bersih kapan saja.",
                Rect::new(40.0, 368.0, cw - 64.0, 18.0),
                &TextStyle::default()
                    .size(11.3)
                    .color(Color::rgb(100, 116, 139))
                    .vcenter()
                    .nowrap(),
            );

            // Footer divider + status + actions
            d2d.draw_line(24.0, 396.0, cw - 24.0, 396.0, 1.0, Color::white(0.07));
            let dot_col = if status_is_error {
                Color::rgb(248, 113, 113)
            } else if disabled {
                Color::rgb(56, 189, 248)
            } else {
                Color::rgb(52, 211, 153)
            };
            d2d.fill_circle(30.0, 427.0, 3.2, dot_col);
            d2d.draw_text(
                status_text,
                Rect::new(41.0, 411.0, 244.0, 32.0),
                &TextStyle::default()
                    .size(11.8)
                    .color(if status_is_error {
                        Color::rgb(252, 165, 165)
                    } else if disabled {
                        Color::rgb(186, 230, 253)
                    } else {
                        Color::rgb(148, 163, 184)
                    })
                    .vcenter()
                    .ellipsis(),
            );

            draw_button(
                d2d,
                R_BTN_CANCEL,
                "Batal",
                None,
                false,
                disabled,
                hover == HitId::Cancel,
                pressed == HitId::Cancel,
            );
            draw_button(
                d2d,
                R_BTN_INSTALL,
                if disabled { "Memasang..." } else { "Install SelaBar" },
                None,
                true,
                disabled,
                hover == HitId::Install,
                pressed == HitId::Install,
            );
        }
        SetupPhase::Done { dest_exe, launched } => {
            // Centered glowing emerald success badge
            let cx = cw * 0.5;
            d2d.fill_radial_glow(
                cx,
                140.0,
                54.0,
                42.0,
                Color::rgba(16, 185, 129, 0.24),
                Color::rgba(16, 185, 129, 0.0),
            );
            d2d.fill_circle(cx, 140.0, 24.0, Color::rgba(16, 185, 129, 0.16));
            d2d.stroke_circle(cx, 140.0, 24.0, 1.3, Color::rgba(52, 211, 153, 0.55));
            d2d.draw_icon(
                IconId::Check,
                Rect::new(cx - 11.0, 140.0 - 11.0, 22.0, 22.0),
                Color::rgb(110, 231, 183),
                2.5,
                1.0,
            );

            d2d.draw_text(
                concat!("SelaBar v", env!("CARGO_PKG_VERSION"), " berhasil dipasang!"),
                Rect::new(24.0, 174.0, cw - 48.0, 26.0),
                &TextStyle::default()
                    .size(17.0)
                    .bold()
                    .color(Color::rgb(248, 250, 252))
                    .center(),
            );

            // Clean summary card (replaces separate white MessageBoxW!)
            let card = Rect::new(24.0, 214.0, cw - 48.0, 152.0);
            d2d.fill_rounded_rect(card, 14.0, Color::rgb(18, 19, 27));
            d2d.stroke_rounded_rect(card, 14.0, 1.0, Color::white(0.08));

            d2d.draw_text(
                "LOKASI TERPASANG",
                Rect::new(card.x + 16.0, card.y + 14.0, card.w - 32.0, 15.0),
                &TextStyle::default()
                    .size(10.0)
                    .semibold()
                    .color(Color::rgb(148, 163, 184))
                    .nowrap(),
            );
            let path_str = dest_exe.display().to_string();
            d2d.draw_text(
                &path_str,
                Rect::new(card.x + 16.0, card.y + 33.0, card.w - 32.0, 36.0),
                &TextStyle::default()
                    .size(11.8)
                    .mono()
                    .color(Color::rgb(226, 232, 240))
                    .line_height(16.5),
            );

            d2d.draw_line(
                card.x + 16.0,
                card.y + 78.0,
                card.right() - 16.0,
                card.y + 78.0,
                1.0,
                Color::white(0.06),
            );

            d2d.draw_text(
                "UNINSTALL",
                Rect::new(card.x + 16.0, card.y + 89.0, card.w - 32.0, 15.0),
                &TextStyle::default()
                    .size(10.0)
                    .semibold()
                    .color(Color::rgb(148, 163, 184))
                    .nowrap(),
            );
            d2d.draw_text(
                "Windows Settings › Apps › SelaBar",
                Rect::new(card.x + 16.0, card.y + 107.0, card.w - 32.0, 18.0),
                &TextStyle::default()
                    .size(12.2)
                    .color(Color::rgb(203, 213, 225))
                    .nowrap(),
            );

            if *launched {
                d2d.draw_text(
                    "✓ SelaBar sudah aktif di bagian atas layar Anda.",
                    Rect::new(card.x + 16.0, card.y + 129.0, card.w - 32.0, 16.0),
                    &TextStyle::default()
                        .size(11.2)
                        .medium()
                        .color(Color::rgb(110, 231, 183))
                        .nowrap(),
                );
            }

            // Footer bar
            d2d.draw_line(24.0, 396.0, cw - 24.0, 396.0, 1.0, Color::white(0.07));
            d2d.fill_circle(30.0, 427.0, 3.2, Color::rgb(52, 211, 153));
            d2d.draw_text(
                "Pemasangan berhasil",
                Rect::new(41.0, 411.0, 220.0, 32.0),
                &TextStyle::default()
                    .size(12.0)
                    .medium()
                    .color(Color::rgb(110, 231, 183))
                    .vcenter()
                    .nowrap(),
            );

            draw_button(
                d2d,
                R_BTN_OPEN_FOLDER,
                "Buka Folder",
                Some(IconId::Folder),
                false,
                false,
                hover == HitId::OpenFolder,
                pressed == HitId::OpenFolder,
            );
            draw_button(
                d2d,
                R_BTN_FINISH,
                "Selesai",
                None,
                true,
                false,
                hover == HitId::Finish,
                pressed == HitId::Finish,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    d2d: &mut D2dEngine,
    rect: Rect,
    label: &str,
    icon: Option<IconId>,
    primary: bool,
    disabled: bool,
    hovered: bool,
    pressed: bool,
) {
    let alpha = if disabled { 0.45 } else { 1.0 };
    let (bg, border, fg) = if primary {
        let b = if disabled {
            Color::rgb(203, 213, 225)
        } else if pressed {
            Color::rgb(203, 213, 225)
        } else if hovered {
            Color::rgb(226, 232, 240)
        } else {
            Color::rgb(248, 250, 252)
        };
        (b.with_alpha(alpha), Color::white(0.0), Color::rgb(11, 12, 16).with_alpha(alpha))
    } else {
        let b = if pressed && !disabled {
            Color::rgb(42, 46, 62)
        } else if hovered && !disabled {
            Color::rgb(35, 38, 52)
        } else {
            Color::rgb(25, 27, 37)
        };
        (
            b.with_alpha(alpha),
            Color::white(if hovered && !disabled { 0.18 } else { 0.10 } * alpha),
            Color::rgb(241, 245, 249).with_alpha(alpha),
        )
    };

    d2d.fill_rounded_rect(rect, 10.0, bg);
    if border.a > 0.001 {
        d2d.stroke_rounded_rect(rect, 10.0, 1.0, border);
    }

    let st = TextStyle::default()
        .size(12.6)
        .weight(if primary { 600 } else { 500 })
        .color(fg)
        .center()
        .vcenter()
        .nowrap();

    if let Some(ic) = icon {
        let (tw, _) = d2d.measure_text(label, rect.w, &st);
        let ic_sz = 13.5;
        let gap = 6.0;
        let total = ic_sz + gap + tw;
        let sx = rect.center_x() - total * 0.5;
        d2d.draw_icon(
            ic,
            Rect::new(sx, rect.center_y() - ic_sz * 0.5, ic_sz, ic_sz),
            fg,
            1.8,
            1.0,
        );
        let mut lst = st;
        lst.align = selabar_lib::ui::d2d::TextAlign::Left;
        d2d.draw_text(
            label,
            Rect::new(sx + ic_sz + gap, rect.y, tw + 4.0, rect.h),
            &lst,
        );
    } else {
        d2d.draw_text(label, rect, &st);
    }
}

fn start_install(hwnd: HWND, st: &mut SetupState) {
    if !matches!(st.phase, SetupPhase::Ready) {
        return;
    }
    let mut raw_dir = get_hwnd_text(st.edit_dir).trim().to_string();
    if raw_dir.is_empty() {
        raw_dir = installer::default_install_dir().to_string_lossy().into_owned();
        set_text(st.edit_dir, &raw_dir);
    }

    let opts = st.opts.clone();
    st.phase = SetupPhase::Installing;
    st.status_text = "Mengekstrak & memasang SelaBar.exe...".to_string();
    st.status_is_error = false;
    st.hover = HitId::None;
    st.pressed = HitId::None;
    unsafe {
        let _ = EnableWindow(st.edit_dir, false);
    }
    st.invalidate(hwnd);

    let hwnd_raw = hwnd.0 as usize;
    std::thread::spawn(move || {
        let result = load_payload().and_then(|bytes| {
            let mut target_dir = PathBuf::from(&raw_dir);
            let needs_subdir = target_dir
                .file_name()
                .and_then(|s| s.to_str())
                .is_none_or(|n| !n.eq_ignore_ascii_case("selabar"))
                && raw_dir != installer::default_install_dir().to_string_lossy();
            if needs_subdir && !target_dir.join("SelaBar.exe").exists() {
                target_dir = target_dir.join("SelaBar");
            }
            installer::install_payload(&bytes, &target_dir, &opts)
        });

        let mut launched = false;
        if let Ok(dest_exe) = &result {
            if opts.launch_after {
                let mut cmd = Command::new(dest_exe);
                if let Some(dir) = dest_exe.parent() {
                    cmd.current_dir(dir);
                }
                launched = cmd.spawn().is_ok();
            }
        }

        let boxed = Box::new(InstallOutcome { result, launched });
        let ptr = Box::into_raw(boxed) as isize;
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut c_void)),
                WM_APP_INSTALL_DONE,
                WPARAM(0),
                LPARAM(ptr),
            );
        }
    });
}

fn handle_click(hwnd: HWND, st: &mut SetupState, hit: HitId) {
    match hit {
        HitId::Browse => {
            let cur = get_hwnd_text(st.edit_dir);
            if let Some(chosen) = pick_folder(hwnd, &cur) {
                let chosen_path = PathBuf::from(&chosen);
                let final_dir = if chosen_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("selabar"))
                {
                    chosen_path
                } else {
                    chosen_path.join("SelaBar")
                };
                set_text(st.edit_dir, &final_dir.to_string_lossy());
                st.status_is_error = false;
                st.status_text = "Siap memasang.".to_string();
                st.invalidate(hwnd);
            }
        }
        HitId::OptStartMenu => {
            st.opts.start_menu_shortcut = !st.opts.start_menu_shortcut;
            st.invalidate(hwnd);
        }
        HitId::OptDesktop => {
            st.opts.desktop_shortcut = !st.opts.desktop_shortcut;
            st.invalidate(hwnd);
        }
        HitId::OptStartup => {
            st.opts.start_on_boot = !st.opts.start_on_boot;
            st.invalidate(hwnd);
        }
        HitId::OptLaunch => {
            st.opts.launch_after = !st.opts.launch_after;
            st.invalidate(hwnd);
        }
        HitId::Install => start_install(hwnd, st),
        HitId::Cancel | HitId::Finish => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        HitId::OpenFolder => {
            if let SetupPhase::Done { dest_exe, .. } = &st.phase {
                if let Some(dir) = dest_exe.parent() {
                    let _ = Command::new("explorer.exe").arg(dir).spawn();
                }
            }
        }
        HitId::None => {}
    }
}

fn unpack_xy_dip(lparam: LPARAM, dpi: f32) -> (f32, f32) {
    let raw = lparam.0 as u32;
    let x = (raw & 0xFFFF) as i16 as f32;
    let y = ((raw >> 16) & 0xFFFF) as i16 as f32;
    let scale = (dpi / 96.0).max(0.75);
    (x / scale, y / scale)
}

static INITIAL_DIR_OVERRIDE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            apply_dark_titlebar(hwnd);

            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let sc = |dip: f32| -> i32 { (dip * (dpi / 96.0)).round() as i32 };
            let hinst = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);

            // Set real SelaBar icon in titlebar & taskbar
            let ico_big = load_app_icon(hinst, sc(32.0));
            let ico_small = load_app_icon(hinst, sc(16.0));
            if !ico_big.0.is_null() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(ico_big.0 as isize)),
                );
            }
            if !ico_small.0.is_null() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(ico_small.0 as isize)),
                );
            }

            let cls_edit = to_wide("EDIT");
            let def_dir = INITIAL_DIR_OVERRIDE
                .get()
                .cloned()
                .unwrap_or_else(|| installer::default_install_dir().to_string_lossy().into_owned());
            let dir_w = to_wide(&def_dir);

            // Borderless native EDIT nested inside Direct2D rounded dark box
            let edit_dir = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                PCWSTR(cls_edit.as_ptr()),
                PCWSTR(dir_w.as_ptr()),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                sc(R_INPUT_BOX.x + 11.0),
                sc(R_INPUT_BOX.y + 9.0),
                sc(R_INPUT_BOX.w - 22.0),
                sc(20.0),
                Some(hwnd),
                Some(HMENU(ID_EDIT_DIR as *mut c_void)),
                Some(hinst),
                None,
            )
            .unwrap_or_default();

            let edit_font = make_edit_font(sc(14.0));
            let _ = SendMessageW(
                edit_dir,
                WM_SETFONT,
                Some(WPARAM(edit_font.0 as usize)),
                Some(LPARAM(1)),
            );
            // #14151D in COLORREF (0x00BBGGRR)
            let edit_brush = CreateSolidBrush(COLORREF(0x001D_1514));

            let boxed = Box::new(SetupState {
                d2d: D2dEngine::new().ok(),
                backbuf: BackBuffer::new(),
                edit_dir,
                edit_brush,
                edit_font,
                edit_focused: false,
                dpi,
                opts: InstallOptions::default(),
                phase: SetupPhase::Ready,
                status_text: "Siap memasang.".to_string(),
                status_is_error: false,
                hover: HitId::None,
                pressed: HitId::None,
                tracking_mouse: false,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(boxed) as isize);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() {
                (*ptr).render(hwnd);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SetupState;
            let hdc = HDC(wparam.0 as *mut c_void);
            SetBkColor(hdc, COLORREF(0x001D_1514));
            SetTextColor(hdc, COLORREF(0x00F9_F5F1)); // #F1F5F9
            if !ptr.is_null() && !(*ptr).edit_brush.0.is_null() {
                return LRESULT((*ptr).edit_brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() {
                let st = &mut *ptr;
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    st.tracking_mouse = true;
                }
                let (x, y) = unpack_xy_dip(lparam, st.dpi);
                let next = st.hit_test(x, y);
                if next != st.hover {
                    st.hover = next;
                    st.invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() {
                let st = &mut *ptr;
                st.tracking_mouse = false;
                if st.hover != HitId::None || st.pressed != HitId::None {
                    st.hover = HitId::None;
                    st.pressed = HitId::None;
                    st.invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SetupState;
            if !ptr.is_null() && (lparam.0 & 0xFFFF) == 1 {
                let st = &*ptr;
                let cur = if st.hover != HitId::None {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                if let Ok(hcur) = LoadCursorW(None, cur) {
                    SetCursor(Some(hcur));
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() {
                let st = &mut *ptr;
                let (x, y) = unpack_xy_dip(lparam, st.dpi);
                st.pressed = st.hit_test(x, y);
                if st.pressed != HitId::None {
                    st.invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() {
                let st = &mut *ptr;
                let (x, y) = unpack_xy_dip(lparam, st.dpi);
                let released = st.hit_test(x, y);
                let was = st.pressed;
                st.pressed = HitId::None;
                if was != HitId::None && was == released {
                    handle_click(hwnd, st, released);
                } else {
                    st.invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() {
                let st = &mut *ptr;
                let vk = wparam.0 as u16;
                if vk == VK_RETURN.0 {
                    match st.phase {
                        SetupPhase::Ready => start_install(hwnd, st),
                        SetupPhase::Done { .. } => {
                            let _ = DestroyWindow(hwnd);
                        }
                        SetupPhase::Installing => {}
                    }
                } else if vk == VK_ESCAPE.0 && !matches!(st.phase, SetupPhase::Installing) {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !ptr.is_null() && id == ID_EDIT_DIR {
                let st = &mut *ptr;
                if code == EN_SETFOCUS {
                    st.edit_focused = true;
                    st.invalidate(hwnd);
                } else if code == EN_KILLFOCUS {
                    st.edit_focused = false;
                    st.invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_APP_INSTALL_DONE => {
            let outcome_ptr = lparam.0 as *mut InstallOutcome;
            let st_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupState;
            if !outcome_ptr.is_null() {
                let outcome = Box::from_raw(outcome_ptr);
                if !st_ptr.is_null() {
                    let st = &mut *st_ptr;
                    match outcome.result {
                        Ok(dest_exe) => {
                            let _ = ShowWindow(st.edit_dir, SW_HIDE);
                            st.phase = SetupPhase::Done {
                                dest_exe,
                                launched: outcome.launched,
                            };
                            st.status_text = "Pemasangan berhasil".to_string();
                            st.status_is_error = false;
                            st.invalidate(hwnd);
                        }
                        Err(err) => {
                            st.phase = SetupPhase::Ready;
                            st.status_text = format!("Gagal: {}", err);
                            st.status_is_error = true;
                            let _ = EnableWindow(st.edit_dir, true);
                            st.invalidate(hwnd);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SetupState;
            if !ptr.is_null() && matches!((*ptr).phase, SetupPhase::Installing) {
                return LRESULT(0);
            }
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut SetupState;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn parse_cli_silent_dir() -> (bool, Option<PathBuf>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--silent") || a.eq_ignore_ascii_case("/S"));
    let mut custom_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(val) = a.strip_prefix("--dir=") {
            if !val.trim().is_empty() {
                custom_dir = Some(PathBuf::from(val.trim()));
            }
        } else if a.eq_ignore_ascii_case("--dir") {
            if let Some(next) = args.get(i + 1) {
                if !next.trim().is_empty() {
                    custom_dir = Some(PathBuf::from(next.trim()));
                }
                i += 1;
            }
        }
        i += 1;
    }
    (silent, custom_dir)
}

fn main() {
    let (silent, custom_dir) = parse_cli_silent_dir();
    if silent {
        let target_dir = custom_dir.unwrap_or_else(installer::default_install_dir);
        let opts = InstallOptions::default();
        match load_payload().and_then(|b| installer::install_payload(&b, &target_dir, &opts)) {
            Ok(dest_exe) => {
                if opts.launch_after {
                    let mut cmd = Command::new(&dest_exe);
                    if let Some(dir) = dest_exe.parent() {
                        cmd.current_dir(dir);
                    }
                    let _ = cmd.spawn();
                }
                std::process::exit(0);
            }
            Err(_) => std::process::exit(1),
        }
    }

    if let Some(dir) = custom_dir {
        let _ = INITIAL_DIR_OVERRIDE.set(dir.to_string_lossy().into_owned());
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let cls_name = to_wide("SelaBarSetupWndV2");
        let bg = CreateSolidBrush(COLORREF(0x0010_0C0B));
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hIcon: load_app_icon(hinst, 32),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: bg,
            lpszClassName: PCWSTR(cls_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = to_wide(concat!("SelaBar v", env!("CARGO_PKG_VERSION"), " Setup"));
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(600);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CLIENT_W_DIP as i32,
            CLIENT_H_DIP as i32,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap_or_default();

        if !hwnd.0.is_null() {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0;
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: (CLIENT_W_DIP * scale).round() as i32,
                bottom: (CLIENT_H_DIP * scale).round() as i32,
            };
            let _ = AdjustWindowRectExForDpi(&mut wr, style, false, WINDOW_EX_STYLE::default(), dpi);
            let win_w = wr.right - wr.left;
            let win_h = wr.bottom - wr.top;
            let sx = ((screen_w - win_w) / 2).max(0);
            let sy = ((screen_h - win_h) / 2).max(0);
            let _ = SetWindowPos(hwnd, None, sx, sy, win_w, win_h, Default::default());

            let _ = ShowWindow(hwnd, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = DeleteObject(bg.into());
    }
}
