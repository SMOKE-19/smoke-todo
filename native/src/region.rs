//! A short-lived Win32 window presents the frozen desktop at physical pixel size.
use crate::capture::Area;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
        Gdi::*,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{SetCapture, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let frame = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HDC;
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let r = paint.rcPaint;
                if !frame.is_null() {
                    BitBlt(
                        dc,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        frame,
                        r.left,
                        r.top,
                        SRCCOPY,
                    );
                }
                EndPaint(hwnd, &paint);
                0
            }
            WM_KILLFOCUS | WM_CANCELMODE | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_CLOSE => {
                PostMessageW(hwnd, WM_APP, 0, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

// Keep the original capture read-only. Only the completed frame reaches the window.
struct Frame {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Frame {
    unsafe fn new(source: HDC, screen: Area) -> Result<Self, String> {
        unsafe {
            let dc = CreateCompatibleDC(source);
            if dc.is_null() {
                return Err("영역 선택 화면 버퍼를 만들 수 없습니다.".into());
            }
            let bitmap = CreateCompatibleBitmap(source, screen.width, screen.height);
            let previous = if bitmap.is_null() {
                null_mut()
            } else {
                SelectObject(dc, bitmap)
            };
            if previous.is_null() {
                DeleteDC(dc);
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                return Err("영역 선택 비트맵을 만들 수 없습니다.".into());
            }
            SetStretchBltMode(dc, COLORONCOLOR);
            SetBkColor(dc, 0x002b3805);
            SetTextColor(dc, 0x00ffffff);
            Ok(Self {
                dc,
                bitmap,
                previous,
            })
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

const RADIUS: i32 = 7;
const ZOOM: i32 = 12;
const SIDE: i32 = (2 * RADIUS + 1) * ZOOM;
const PAD: i32 = 5;
const LENS_W: i32 = SIDE + PAD * 2;
const LENS_H: i32 = LENS_W + 24;

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

struct Cursor {
    x: i32,
    y: i32,
    monitor: RECT,
    lens: RECT,
}

impl Cursor {
    fn at(screen: Area, x: i32, y: i32) -> Self {
        let x = x.clamp(0, screen.width - 1);
        let y = y.clamp(0, screen.height - 1);
        let point = POINT {
            x: screen.left + x,
            y: screen.top + y,
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut monitor = rect(0, 0, screen.width, screen.height);
        unsafe {
            if GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &mut info) != 0 {
                monitor = info.rcMonitor;
                OffsetRect(&mut monitor, -screen.left, -screen.top);
            }
        }
        let left = if x + 22 + LENS_W <= monitor.right {
            x + 22
        } else {
            x - 22 - LENS_W
        };
        let top = if y - 22 - LENS_H >= monitor.top {
            y - 22 - LENS_H
        } else {
            y + 22
        };
        let lens = rect(
            left.clamp(monitor.left, (monitor.right - LENS_W).max(monitor.left)),
            top.clamp(monitor.top, (monitor.bottom - LENS_H).max(monitor.top)),
            LENS_W,
            LENS_H,
        );
        Self {
            x,
            y,
            monitor,
            lens,
        }
    }

    unsafe fn draw(&self, dc: HDC, source: HDC, screen: Area) {
        let (left, top) = (self.lens.left + PAD, self.lens.top + PAD);
        let (x, y) = (self.x, self.y);
        // Clip the source, not the zoom centre, at virtual desktop edges.
        let (sx, sy) = ((x - RADIUS).max(0), (y - RADIUS).max(0));
        let sw = (x + RADIUS + 1).min(screen.width) - sx;
        let sh = (y + RADIUS + 1).min(screen.height) - sy;
        unsafe {
            let brush = GetStockObject(DC_BRUSH);
            SetDCBrushColor(dc, 0x002b3805);
            FillRect(dc, &self.lens, brush);
            StretchBlt(
                dc,
                left + (sx - x + RADIUS) * ZOOM,
                top + (sy - y + RADIUS) * ZOOM,
                sw * ZOOM,
                sh * ZOOM,
                source,
                sx,
                sy,
                sw,
                sh,
                SRCCOPY,
            );
            SetDCBrushColor(dc, 0x00403a32);
            for i in 1..=2 * RADIUS {
                FillRect(dc, &rect(left + i * ZOOM, top, 1, SIDE), brush);
                FillRect(dc, &rect(left, top + i * ZOOM, SIDE, 1), brush);
            }
            let (cx, cy) = (left + RADIUS * ZOOM, top + RADIUS * ZOOM);
            for (extra, color) in [(2, 0), (1, 0x00b9f275), (0, 0x00b9f275), (-1, 0)] {
                SetDCBrushColor(dc, color);
                let side = ZOOM + extra * 2;
                FrameRect(dc, &rect(cx - extra, cy - extra, side, side), brush);
            }
            let color = GetPixel(source, x, y);
            let rgb = u32::from_be_bytes([0, color as u8, (color >> 8) as u8, (color >> 16) as u8]);
            let label = format!(" {}, {}   #{rgb:06X}", screen.left + x, screen.top + y);
            text(dc, left, top + SIDE + 6, &label);
            SetDCBrushColor(dc, 0x00b9f275);
            FrameRect(dc, &self.lens, brush);
        }
    }
}

unsafe fn text(dc: HDC, x: i32, y: i32, label: &str) {
    let text = label.encode_utf16().collect::<Vec<_>>();
    unsafe {
        TextOutW(dc, x, y, text.as_ptr(), text.len() as i32);
    }
}

unsafe fn compose(
    dc: HDC,
    source: HDC,
    screen: Area,
    dirty: RECT,
    cursor: &Cursor,
    selection: Option<RECT>,
) {
    let (x, y, w, h) = (
        dirty.left,
        dirty.top,
        dirty.right - dirty.left,
        dirty.bottom - dirty.top,
    );
    unsafe {
        PatBlt(dc, x, y, w, h, BLACKNESS);
        if GdiAlphaBlend(
            dc,
            x,
            y,
            w,
            h,
            source,
            x,
            y,
            w,
            h,
            BLENDFUNCTION {
                SourceConstantAlpha: 155,
                ..Default::default()
            },
        ) == 0
        {
            BitBlt(dc, x, y, w, h, source, x, y, SRCCOPY);
        }
        if let Some(r) = selection {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            BitBlt(dc, r.left, r.top, w, h, source, r.left, r.top, SRCCOPY);
            SetDCBrushColor(dc, 0x00b9f275);
            FrameRect(dc, &r, GetStockObject(DC_BRUSH));
            text(
                dc,
                r.left.min((screen.width - 190).max(0)),
                (r.top - 24).max(0),
                &format!("  {w} × {h} px  "),
            );
        } else {
            text(
                dc,
                cursor.monitor.left + 20,
                cursor.monitor.top + 20,
                "  Smoke Todo  ·  드래그하여 영역 지정  ·  Esc 또는 우클릭으로 취소  ",
            );
        }
        cursor.draw(dc, source, screen);
    }
}

pub fn select(source: HDC, screen: Area) -> Result<Option<Area>, String> {
    // WM_MOUSEMOVE / button messages encode signed 16-bit client coordinates.
    if screen.width > i16::MAX.into() || screen.height > i16::MAX.into() {
        return Err("영역 선택 화면이 너무 큽니다.".into());
    }
    // The capture thread owns this class and its message queue for one selection.
    unsafe {
        let frame = Frame::new(source, screen)?;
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
            let result = interact(hwnd, source, screen, frame.dc);
            DestroyWindow(hwnd);
            result
        };
        UnregisterClassW(name, instance);
        result
    }
}

unsafe fn interact(
    hwnd: HWND,
    source: HDC,
    screen: Area,
    frame: HDC,
) -> Result<Option<Area>, String> {
    let (width, height) = (screen.width, screen.height);
    let mut anchor = None;
    let mut selection = None;
    let mut msg = MSG::default();
    unsafe {
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        let mut cursor = Cursor::at(screen, point.x - screen.left, point.y - screen.top);
        compose(
            frame,
            source,
            screen,
            rect(0, 0, width, height),
            &cursor,
            None,
        );
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, frame as isize);
        let disable = 1i32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&raw const disable).cast(),
            size_of::<i32>() as u32,
        );
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, null(), 0);
        UpdateWindow(hwnd);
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
                WM_MOUSEMOVE if anchor.is_none() => {
                    let next = Cursor::at(screen, x, y);
                    if cursor.monitor.left != next.monitor.left
                        || cursor.monitor.top != next.monitor.top
                    {
                        InvalidateRect(hwnd, null(), 0);
                    } else {
                        InvalidateRect(hwnd, &cursor.lens, 0);
                        InvalidateRect(hwnd, &next.lens, 0);
                    }
                    cursor = next;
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
                    cursor = Cursor::at(screen, x, y);
                    selection = Some(r);
                    InvalidateRect(hwnd, null(), 0);
                }
                WM_PAINT if msg.hwnd == hwnd => {
                    let mut dirty = RECT::default();
                    if GetUpdateRect(hwnd, &mut dirty, 0) != 0 {
                        compose(frame, source, screen, dirty, &cursor, selection);
                    }
                    DispatchMessageW(&msg);
                }
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}
