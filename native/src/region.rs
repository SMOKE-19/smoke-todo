//! A short-lived Win32 window presents the frozen desktop at physical pixel size.
use crate::capture::Area;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{SetCapture, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_KILLFOCUS | WM_CANCELMODE | WM_DISPLAYCHANGE | WM_CLOSE => {
                PostMessageW(hwnd, WM_APP, 0, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

pub fn select(source: HDC, screen: Area) -> Result<Option<Area>, String> {
    // The capture thread owns this class and its message queue for one selection.
    unsafe {
        let instance = GetModuleHandleW(null());
        let name = windows_sys::w!("SmokeTodoRegion");
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            name,
            windows_sys::w!("Smoke Todo · 영역 지정"),
            WS_POPUP,
            screen.left,
            screen.top,
            screen.width,
            screen.height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        let result = if hwnd.is_null() {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            let result = interact(hwnd, source, screen);
            DestroyWindow(hwnd);
            result
        };
        UnregisterClassW(name, instance);
        result
    }
}

unsafe fn interact(hwnd: HWND, source: HDC, screen: Area) -> Result<Option<Area>, String> {
    let (width, height) = (screen.width, screen.height);
    let mut anchor = None;
    let mut selection = None;
    let mut msg = MSG::default();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, null(), 0);
        loop {
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                return Err("영역 선택 창이 종료됐습니다.".into());
            }
            let x = (msg.lParam as i16 as i32).clamp(0, width);
            let y = ((msg.lParam >> 16) as i16 as i32).clamp(0, height);
            match msg.message {
                WM_APP | WM_RBUTTONDOWN => return Ok(None),
                WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => return Ok(None),
                WM_LBUTTONDOWN => {
                    SetCapture(hwnd);
                    anchor = Some((x, y));
                }
                WM_MOUSEMOVE | WM_LBUTTONUP if anchor.is_some() => {
                    let (a, b) = anchor.unwrap();
                    let r = RECT {
                        left: x.min(a),
                        top: y.min(b),
                        right: x.max(a),
                        bottom: y.max(b),
                    };
                    if msg.message == WM_LBUTTONUP {
                        if r.right == r.left || r.bottom == r.top {
                            return Ok(None);
                        }
                        return screen
                            .crop(
                                r.left as u32,
                                r.top as u32,
                                (r.right - r.left) as u32,
                                (r.bottom - r.top) as u32,
                            )
                            .map(Some)
                            .map_err(|e| e.to_string());
                    }
                    selection = Some(r);
                    InvalidateRect(hwnd, null(), 0);
                }
                WM_PAINT if msg.hwnd == hwnd => {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut paint);
                    PatBlt(dc, 0, 0, width, height, BLACKNESS);
                    GdiAlphaBlend(
                        dc,
                        0,
                        0,
                        width,
                        height,
                        source,
                        0,
                        0,
                        width,
                        height,
                        BLENDFUNCTION {
                            SourceConstantAlpha: 155,
                            ..Default::default()
                        },
                    );
                    let (left, top, label) = if let Some(r) = selection {
                        let (w, h) = (r.right - r.left, r.bottom - r.top);
                        BitBlt(dc, r.left, r.top, w, h, source, r.left, r.top, SRCCOPY);
                        SetDCBrushColor(dc, 0x00b9f275);
                        FrameRect(dc, &r, GetStockObject(DC_BRUSH));
                        (
                            r.left.min((width - 190).max(0)),
                            (r.top - 24).max(0),
                            format!("  {w} × {h} px  "),
                        )
                    } else {
                        let mut p = windows_sys::Win32::Foundation::POINT::default();
                        GetCursorPos(&mut p);
                        let m = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
                        let mut info = MONITORINFO {
                            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                            ..Default::default()
                        };
                        GetMonitorInfoW(m, &mut info);
                        (
                            info.rcMonitor.left - screen.left + 20,
                            info.rcMonitor.top - screen.top + 20,
                            "  Smoke Todo  ·  드래그하여 영역 지정  ·  Esc 또는 우클릭으로 취소  "
                                .into(),
                        )
                    };
                    let text = label.encode_utf16().collect::<Vec<_>>();
                    SetBkColor(dc, 0x002b3805);
                    SetTextColor(dc, 0x00ffffff);
                    TextOutW(dc, left, top, text.as_ptr(), text.len() as i32);
                    EndPaint(hwnd, &paint);
                }
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}
