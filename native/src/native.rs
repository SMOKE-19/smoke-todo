use smoke_todo_core::image::DynamicImage;
#[cfg(windows)]
use smoke_todo_core::image::RgbaImage;

use crate::capture::{Area, Shot, last_area};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    Monitor,
    Select,
    Repeat,
}

pub fn capture(mode: Capture, root: &std::path::Path) -> anyhow::Result<Option<Shot>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let desktop = unsafe {
        Area {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    let area = match mode {
        Capture::Monitor => monitor()?,
        Capture::Select => desktop,
        Capture::Repeat => last_area(root, desktop)?,
    };
    let result = capture_windows(area, mode == Capture::Select).map_err(anyhow::Error::msg)?;
    Ok(result.map(|(image, area)| Shot {
        image,
        desktop,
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
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY);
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
            GdiFlush();
            let image = (|| {
                if !copied || pixels.is_null() {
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
                let stride = width as usize * 4;
                let offset = (area.left - rect.left) as usize * 4;
                let row_size = area.width as usize * 4;
                let mut rgba = Vec::with_capacity(row_size * area.height as usize);
                for row in source
                    .chunks_exact(stride)
                    .skip((area.top - rect.top) as usize)
                    .take(area.height as usize)
                {
                    rgba.extend_from_slice(&row[offset..offset + row_size]);
                }
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                    pixel[3] = 255;
                }
                let image = RgbaImage::from_raw(area.width as u32, area.height as u32, rgba)
                    .ok_or("Windows 화면 캡처에 실패했습니다")?;
                Ok(Some((DynamicImage::ImageRgba8(image), area)))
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

#[cfg(windows)]
pub enum Clipboard {
    Text(String),
    Image(DynamicImage),
}

#[cfg(windows)]
pub fn clipboard(kind: &str) -> Result<Clipboard, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    match kind {
        "text" => Ok(Clipboard::Text(
            clipboard.get_text().map_err(|e| e.to_string())?,
        )),
        "image" => {
            let data = clipboard.get_image().map_err(|e| e.to_string())?;
            if data.width.saturating_mul(data.height) > 32_000_000 {
                return Err("이미지 해상도 한도를 넘었습니다".into());
            }
            let rgba = RgbaImage::from_raw(
                data.width as u32,
                data.height as u32,
                data.bytes.into_owned(),
            )
            .ok_or("Invalid clipboard pixels")?;
            Ok(Clipboard::Image(DynamicImage::ImageRgba8(rgba)))
        }
        _ => Err("Unknown clipboard type".into()),
    }
}

#[cfg(windows)]
pub fn paste_excel(
    store: &smoke_todo_core::Store,
    request: smoke_todo_core::excel::Paste,
) -> Result<serde_json::Value, String> {
    use smoke_todo_core::excel::clipboard;
    let (html, sequence) = clipboard::read().map_err(|e| e.to_string())?;
    let image = match self::clipboard("image") {
        Ok(Clipboard::Image(image)) => Some(image),
        _ => None,
    };
    if clipboard::sequence() != sequence {
        return Err("복사된 표가 바뀌었습니다. 다시 붙여넣으세요".into());
    }
    store
        .save_excel(request, &html, image.as_ref())
        .map_err(|e| e.to_string())
}

pub fn foreground() -> isize {
    #[cfg(windows)]
    unsafe {
        return windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize;
    }
    #[cfg(not(windows))]
    0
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
