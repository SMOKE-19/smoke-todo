use smoke_todo_core::image::DynamicImage;
#[cfg(windows)]
use smoke_todo_core::image::RgbaImage;

pub fn capture() -> Result<DynamicImage, String> {
    #[cfg(windows)]
    {
        capture_windows()
    }
    #[cfg(not(windows))]
    {
        Err("화면 캡처는 Windows에서 지원합니다".into())
    }
}

#[cfg(windows)]
fn capture_windows() -> Result<DynamicImage, String> {
    use std::{ffi::c_void, mem::size_of, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::{Dwm::DwmFlush, Gdi::*},
        UI::WindowsAndMessaging::GetCursorPos,
    };
    unsafe {
        DwmFlush();
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err("모니터를 찾을 수 없습니다".into());
        }
        let rect = info.rcMonitor;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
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
            let image = if copied && !pixels.is_null() {
                let byte_count = width as usize * height as usize * 4;
                let mut rgba = std::slice::from_raw_parts(pixels.cast::<u8>(), byte_count).to_vec();
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                    pixel[3] = 255;
                }
                RgbaImage::from_raw(width as u32, height as u32, rgba).map(DynamicImage::ImageRgba8)
            } else {
                None
            };
            if !previous.is_null() {
                SelectObject(memory, previous);
            }
            DeleteObject(bitmap);
            image.ok_or_else(|| "Windows 화면 캡처에 실패했습니다".into())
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
