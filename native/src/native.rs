use smoke_todo_core::image::DynamicImage;

use crate::capture::{Area, RESELECT, Shot};

mod displays;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    Monitor,
    Select,
    Repeat,
}

pub fn capture(mode: Capture, root: &std::path::Path) -> anyhow::Result<Option<Shot>> {
    use windows_sys::Win32::UI::HiDpi::*;
    // capture::take owns this thread for one shot. Set physical coordinates before
    // inspecting the desktop, opening the selector or acquiring the screen DC.
    anyhow::ensure!(
        !unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
            .is_null(),
        "{RESELECT}"
    );
    let topology = displays::snapshot();
    let grab = |area| capture_windows(area, mode == Capture::Select).map_err(anyhow::Error::msg);
    let result = if mode == Capture::Repeat {
        topology.repeat(root, grab, displays::snapshot)?
    } else {
        let area = if mode == Capture::Monitor {
            monitor()?
        } else {
            topology.desktop
        };
        let result = grab(area)?;
        if result.is_some() {
            anyhow::ensure!(topology == displays::snapshot(), "{RESELECT}");
        }
        result
    };
    Ok(result.map(|(image, area)| Shot {
        image,
        topology,
        area,
        region: mode != Capture::Monitor,
    }))
}

fn monitor() -> anyhow::Result<Area> {
    use windows_sys::Win32::{
        Foundation::POINT, Graphics::Gdi::*, UI::WindowsAndMessaging::GetCursorPos,
    };
    unsafe {
        let mut cursor = POINT::default();
        anyhow::ensure!(
            GetCursorPos(&mut cursor) != 0,
            "커서 위치를 확인할 수 없습니다."
        );
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        anyhow::ensure!(
            GetMonitorInfoW(monitor, &mut info) != 0,
            "모니터를 찾을 수 없습니다"
        );
        let r = info.rcMonitor;
        Ok(Area {
            left: r.left,
            top: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
        })
    }
}

fn capture_windows(rect: Area, select: bool) -> Result<Option<(DynamicImage, Area)>, String> {
    use std::{ffi::c_void, mem::size_of, ptr::null_mut};
    use windows_sys::Win32::Graphics::{Dwm::DwmFlush, Gdi::*};
    unsafe {
        DwmFlush();
        let (width, height) = (rect.width, rect.height);
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 32_000_000 {
            return Err("캡처 해상도 한도를 넘었습니다".into());
        }
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err("화면에 접근할 수 없습니다".into());
        }
        let memory = CreateCompatibleDC(screen);
        let result = (|| {
            if memory.is_null() {
                return Err("캡처 버퍼를 만들 수 없습니다".into());
            }
            let mut pixels: *mut c_void = null_mut();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let bitmap =
                CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() {
                return Err("캡처 비트맵을 만들 수 없습니다".into());
            }
            let previous = SelectObject(memory, bitmap);
            let copied = !previous.is_null()
                && BitBlt(
                    memory,
                    0,
                    0,
                    width,
                    height,
                    screen,
                    rect.left,
                    rect.top,
                    SRCCOPY | CAPTUREBLT,
                ) != 0;
            let flushed = GdiFlush() != 0;
            let image = (|| {
                if !copied || !flushed || pixels.is_null() {
                    return Err("Windows 화면 캡처에 실패했습니다".to_string());
                }
                let area = if select {
                    let Some(chosen) = crate::region::select(memory, rect)? else {
                        return Ok(None);
                    };
                    chosen
                } else {
                    rect
                };
                let byte_count = width as usize * height as usize * 4;
                let source = std::slice::from_raw_parts(pixels.cast::<u8>(), byte_count);
                let image = rect.read_bgra(source, area)?;
                Ok(Some((image, area)))
            })();
            if !previous.is_null() {
                SelectObject(memory, previous);
            }
            DeleteObject(bitmap);
            image
        })();
        if !memory.is_null() {
            DeleteDC(memory);
        }
        ReleaseDC(null_mut(), screen);
        result
    }
}

pub fn foreground() -> isize {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize }
}

pub fn restore_focus(window: isize) {
    #[cfg(windows)]
    if window != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(window as _);
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}
