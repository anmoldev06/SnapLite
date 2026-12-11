//! Lightweight Win32 tray icon and global hotkey listener.
//! Runs on a dedicated thread blocked in `GetMessageW` (0.00% idle CPU) and
//! wakes the main `winit` event loop via `EventLoopProxy<AppCommand>`.

use std::path::PathBuf;
use std::sync::OnceLock;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_SNAPSHOT,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, LoadIconW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, HICON, IDI_APPLICATION, MF_SEPARATOR,
    MF_STRING, MSG, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use winit::event_loop::EventLoopProxy;

#[derive(Debug, Clone)]
pub enum CaptureMode {
    Region,
    Fullscreen,
    ActiveWindow,
}

#[derive(Debug, Clone)]
pub enum AppCommand {
    StartCapture(CaptureMode),
    StartDelayedCapture(u32),
    ToggleTheme,
    OpenSaveFolder,
    SaveCompleted(Result<PathBuf, String>),
    Exit,
}

const WM_TRAY_ICON: u32 = WM_APP + 1;

const HK_REGION: i32 = 1;
const HK_FULLSCREEN: i32 = 2;
const HK_WINDOW: i32 = 3;
const HK_DELAYED: i32 = 4;

const CMD_REGION: usize = 1001;
const CMD_FULLSCREEN: usize = 1002;
const CMD_WINDOW: usize = 1003;
const CMD_DELAYED: usize = 1004;
const CMD_THEME: usize = 1005;
const CMD_OPEN_FOLDER: usize = 1006;
const CMD_EXIT: usize = 1007;

static PROXY: OnceLock<EventLoopProxy<AppCommand>> = OnceLock::new();
static DELAY_SECS: OnceLock<u32> = OnceLock::new();

pub fn start_tray_and_hotkeys(proxy: EventLoopProxy<AppCommand>, delay_seconds: u32) {
    let _ = PROXY.set(proxy);
    let _ = DELAY_SECS.set(delay_seconds);

    std::thread::Builder::new()
        .name("snaplite-hotkey-tray".into())
        .spawn(|| unsafe {
            run_win32_tray_loop();
        })
        .expect("Failed to spawn tray/hotkey thread");
}

pub fn open_folder_in_explorer(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        ShellExecuteW(
            HWND::default(),
            windows::core::PCWSTR(op.as_ptr()),
            windows::core::PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

unsafe fn run_win32_tray_loop() {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let class_name: Vec<u16> = "SnapLiteTrayClass\0".encode_utf16().collect();

    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinst.into(),
        hbrBackground: HBRUSH::default(),
        lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        windows::core::PCWSTR(class_name.as_ptr()),
        windows::core::PCWSTR(class_name.as_ptr()),
        WS_POPUP,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        0,
        0,
        HWND::default(),
        None,
        hinst,
        None,
    )
    .unwrap_or_default();

    if hwnd.is_invalid() {
        return;
    }

    // Register global hotkeys.
    let _ = RegisterHotKey(hwnd, HK_REGION, MOD_NOREPEAT, VK_SNAPSHOT.0 as u32);
    let _ = RegisterHotKey(
        hwnd,
        HK_FULLSCREEN,
        HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_NOREPEAT.0),
        VK_SNAPSHOT.0 as u32,
    );
    let _ = RegisterHotKey(
        hwnd,
        HK_WINDOW,
        HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
        VK_SNAPSHOT.0 as u32,
    );
    let _ = RegisterHotKey(
        hwnd,
        HK_DELAYED,
        HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        VK_SNAPSHOT.0 as u32,
    );

    // Add system tray icon (load embedded SnapLite icon resource ID 1, fallback to default).
    let app_icon = LoadIconW(hinst, windows::core::PCWSTR(1 as *const u16))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or(HICON::default());

    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: app_icon,
        ..Default::default()
    };
    let tip: Vec<u16> = "SnapLite — Press PrintScreen to capture"
        .encode_utf16()
        .collect();
    let tip_len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..tip_len].copy_from_slice(&tip[..tip_len]);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    let _ = UnregisterHotKey(hwnd, HK_REGION);
    let _ = UnregisterHotKey(hwnd, HK_FULLSCREEN);
    let _ = UnregisterHotKey(hwnd, HK_WINDOW);
    let _ = UnregisterHotKey(hwnd, HK_DELAYED);
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            if let Some(proxy) = PROXY.get() {
                match wparam.0 as i32 {
                    HK_REGION => {
                        let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::Region));
                    }
                    HK_FULLSCREEN => {
                        let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::Fullscreen));
                    }
                    HK_WINDOW => {
                        let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::ActiveWindow));
                    }
                    HK_DELAYED => {
                        let d = *DELAY_SECS.get().unwrap_or(&3);
                        let _ = proxy.send_event(AppCommand::StartDelayedCapture(d));
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONDBLCLK {
                if let Some(proxy) = PROXY.get() {
                    let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::Region));
                }
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            if let Some(proxy) = PROXY.get() {
                match cmd {
                    CMD_REGION => {
                        let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::Region));
                    }
                    CMD_FULLSCREEN => {
                        let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::Fullscreen));
                    }
                    CMD_WINDOW => {
                        let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::ActiveWindow));
                    }
                    CMD_DELAYED => {
                        let d = *DELAY_SECS.get().unwrap_or(&3);
                        let _ = proxy.send_event(AppCommand::StartDelayedCapture(d));
                    }
                    CMD_THEME => {
                        let _ = proxy.send_event(AppCommand::ToggleTheme);
                    }
                    CMD_OPEN_FOLDER => {
                        let _ = proxy.send_event(AppCommand::OpenSaveFolder);
                    }
                    CMD_EXIT => {
                        let _ = proxy.send_event(AppCommand::Exit);
                        PostQuitMessage(0);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let add = |id: usize, label: &str| {
        let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = AppendMenuW(menu, MF_STRING, id, windows::core::PCWSTR(wide.as_ptr()));
    };

    add(CMD_REGION, "Capture Region\tPrintScreen");
    add(CMD_FULLSCREEN, "Capture Fullscreen\tCtrl+PrintScreen");
    add(CMD_WINDOW, "Capture Active Window\tAlt+PrintScreen");
    add(CMD_DELAYED, "Delayed Capture (3s)\tCtrl+Shift+PrintScreen");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    add(CMD_THEME, "Toggle Dark / Light Theme");
    add(CMD_OPEN_FOLDER, "Open Auto-Save Folder");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    add(CMD_EXIT, "Exit SnapLite");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
}
