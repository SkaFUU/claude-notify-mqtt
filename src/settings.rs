//! Small Win32 settings window: broker, port, user, password, TLS,
//! topic base, Home Assistant discovery (on/off + prefix).

use crate::config::Config;
use crate::i18n;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::tray::ConnSettings as Saved;

static HWND_SETTINGS: AtomicIsize = AtomicIsize::new(0);
static FONT: AtomicIsize = AtomicIsize::new(0);

const ID_HOST: i32 = 101;
const ID_PORT: i32 = 102;
const ID_USER: i32 = 103;
const ID_PASS: i32 = 104;
const ID_TLS: i32 = 105;
const ID_INFO: i32 = 106;
const ID_TOPIC: i32 = 107;
const ID_DISC: i32 = 108;
const ID_PREFIX: i32 = 109;
const ID_DIRECT: i32 = 110;
const EM_SETCUEBANNER: u32 = 0x1501;

thread_local! {
    static ON_SAVE: std::cell::RefCell<Option<Box<dyn Fn(Saved)>>> = const { std::cell::RefCell::new(None) };
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn hwnd() -> HWND {
    HWND_SETTINGS.load(Ordering::SeqCst) as HWND
}

/// For the main loop: route keyboard (Tab/Enter/Esc) to the dialog.
pub fn is_dialog_message(msg: &MSG) -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsDialogMessageW(h, msg) } != 0
}

pub fn set_info(text: &str) {
    let h = hwnd();
    if !h.is_null() {
        unsafe {
            SetWindowTextW(GetDlgItem(h, ID_INFO), w(text).as_ptr());
        }
    }
}

pub fn open(cfg: &Config, info: &str, activate: bool, on_save: impl Fn(Saved) + 'static) {
    unsafe {
        let existing = hwnd();
        if !existing.is_null() {
            ShowWindow(existing, SW_SHOWNORMAL);
            SetForegroundWindow(existing);
            return;
        }
        ON_SAVE.with(|c| *c.borrow_mut() = Some(Box::new(on_save)));
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = w("ClaudeNotifyMqttSettings");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc); // fails harmlessly on 2nd call

        let dpi = GetDpiForSystem().max(96) as i32;
        let sc = |v: i32| v * dpi / 96;
        let (cw, ch) = (sc(420), sc(398));
        let style = WS_CAPTION | WS_SYSMENU;
        let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
        AdjustWindowRectExForDpi(&mut r, style, 0, WS_EX_CONTROLPARENT, dpi as u32);
        let (ww, wh) = (r.right - r.left, r.bottom - r.top);
        let mut wa = RECT { left: 0, top: 0, right: 1024, bottom: 768 };
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0);
        let x = wa.left + (wa.right - wa.left - ww) / 2;
        let y = wa.top + (wa.bottom - wa.top - wh) / 2;
        let h = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            w(i18n::d_title()).as_ptr(),
            style,
            x,
            y,
            ww,
            wh,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if h.is_null() {
            return;
        }
        HWND_SETTINGS.store(h as isize, Ordering::SeqCst);

        // font
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            &mut ncm as *mut _ as *mut _,
            0,
            dpi as u32,
        );
        let font = CreateFontIndirectW(&ncm.lfMessageFont);
        FONT.store(font as isize, Ordering::SeqCst);

        let ctl = |cls: &str, text: &str, st: u32, ex: u32, id: i32, x: i32, y: i32, cw: i32, chh: i32| {
            let c = CreateWindowExW(
                ex,
                w(cls).as_ptr(),
                w(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | st,
                sc(x),
                sc(y),
                sc(cw),
                sc(chh),
                h,
                id as isize as HMENU,
                hinst,
                std::ptr::null(),
            );
            SendMessageW(c, WM_SETFONT, font as WPARAM, 1);
            c
        };
        let es_autoh = 0x80u32; // ES_AUTOHSCROLL
        let es_number = 0x2000u32;
        let es_password = 0x20u32;
        let label = |t: &str, y: i32| {
            ctl("STATIC", t, 0, 0, -1, 14, y + 3, 126, 20);
        };
        let edit = |id: i32, t: &str, st: u32, y: i32, width: i32| {
            ctl("EDIT", t, WS_TABSTOP | es_autoh | st, WS_EX_CLIENTEDGE, id, 146, y, width, 24)
        };
        let cue = |c: HWND, t: &str| {
            let t = w(t);
            SendMessageW(c, EM_SETCUEBANNER, 1, t.as_ptr() as LPARAM);
        };
        let check = |id: i32, t: &str, on: bool, y: i32| {
            let c = ctl("BUTTON", t, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0, id, 146, y, 262, 22);
            SendMessageW(c, BM_SETCHECK, if on { 1 } else { 0 }, 0);
        };
        label(i18n::d_broker(), 16);
        let e_host = edit(ID_HOST, &cfg.host, 0, 16, 260);
        cue(e_host, "homeassistant.local");
        label(i18n::d_port(), 48);
        edit(ID_PORT, &cfg.port.to_string(), es_number, 48, 80);
        label(i18n::d_user(), 80);
        edit(ID_USER, &cfg.user, 0, 80, 260);
        label(i18n::d_password(), 112);
        let e_pass = edit(ID_PASS, "", es_password, 112, 260);
        if cfg.has_password() {
            cue(e_pass, i18n::d_pw_saved());
        }
        check(ID_TLS, i18n::d_tls(), cfg.tls, 144);
        label(i18n::d_topic(), 178);
        let e_topic = edit(ID_TOPIC, &cfg.topic_base, 0, 178, 260);
        cue(e_topic, &crate::mqtt::default_base(&crate::mqtt::this_node()));
        check(ID_DISC, i18n::d_discovery(), cfg.discovery, 210);
        label(i18n::d_disc_prefix(), 240);
        edit(ID_PREFIX, &cfg.discovery_prefix, 0, 240, 260);
        let d = ctl("BUTTON", i18n::d_direct(), WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0, ID_DIRECT, 14, 274, 394, 22);
        SendMessageW(d, BM_SETCHECK, if cfg.direct { 1 } else { 0 }, 0);
        ctl("STATIC", "", 0, 0, ID_INFO, 14, 308, 392, 40);
        ctl(
            "BUTTON",
            i18n::d_save(),
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            0,
            IDOK as i32,
            216,
            356,
            92,
            28,
        );
        ctl("BUTTON", i18n::d_cancel(), WS_TABSTOP | BS_PUSHBUTTON as u32, 0, IDCANCEL as i32, 316, 356, 92, 28);
        set_info(info);

        if !activate {
            ShowWindow(h, SW_SHOWNOACTIVATE);
            return;
        }
        ShowWindow(h, SW_SHOWNORMAL);
        SetForegroundWindow(h);
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(e_host);
    }
}

unsafe fn text_of(h: HWND, id: i32) -> String {
    unsafe {
        let c = GetDlgItem(h, id);
        let n = GetWindowTextLengthW(c);
        let mut buf = vec![0u16; n as usize + 1];
        GetWindowTextW(c, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn bad_topic(s: &str) -> bool {
    s.contains('+') || s.contains('#')
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let warn = |t: &str| {
            MessageBoxW(h, w(t).as_ptr(), w("Claude Notify MQTT").as_ptr(), MB_ICONWARNING);
        };
        match msg {
            WM_COMMAND => {
                let id = (wp & 0xffff) as i32;
                if id == IDOK as i32 {
                    let port: u16 = text_of(h, ID_PORT).trim().parse().unwrap_or(0);
                    if port == 0 {
                        warn(i18n::d_bad_port());
                        return 0;
                    }
                    let topic = text_of(h, ID_TOPIC).trim().trim_end_matches('/').to_string();
                    let prefix = text_of(h, ID_PREFIX).trim().trim_end_matches('/').to_string();
                    let discovery = SendMessageW(GetDlgItem(h, ID_DISC), BM_GETCHECK, 0, 0) == 1;
                    if bad_topic(&topic) || bad_topic(&prefix) || (discovery && prefix.is_empty()) {
                        warn(i18n::d_bad_topic());
                        return 0;
                    }
                    let pw = text_of(h, ID_PASS);
                    let user = text_of(h, ID_USER).trim().to_string();
                    let saved = Saved {
                        host: text_of(h, ID_HOST).trim().to_string(),
                        port,
                        password: if user.is_empty() {
                            Some(String::new())
                        } else if pw.is_empty() {
                            None
                        } else {
                            Some(pw)
                        },
                        user,
                        tls: SendMessageW(GetDlgItem(h, ID_TLS), BM_GETCHECK, 0, 0) == 1,
                        topic_base: topic,
                        discovery,
                        discovery_prefix: if prefix.is_empty() { "homeassistant".into() } else { prefix },
                        direct: SendMessageW(GetDlgItem(h, ID_DIRECT), BM_GETCHECK, 0, 0) == 1,
                    };
                    ON_SAVE.with(|c| {
                        if let Some(f) = c.borrow().as_ref() {
                            f(saved);
                        }
                    });
                    DestroyWindow(h);
                    return 0;
                }
                if id == IDCANCEL as i32 {
                    DestroyWindow(h);
                    return 0;
                }
                DefWindowProcW(h, msg, wp, lp)
            }
            WM_CLOSE => {
                DestroyWindow(h);
                0
            }
            WM_DESTROY => {
                HWND_SETTINGS.store(0, Ordering::SeqCst);
                ON_SAVE.with(|c| *c.borrow_mut() = None);
                let f = FONT.swap(0, Ordering::SeqCst);
                if f != 0 {
                    DeleteObject(f as HGDIOBJ);
                }
                0
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}
