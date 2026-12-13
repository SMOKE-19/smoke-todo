//! Windows CF_HTML transport, integrated into the Rust host.
//! Based on SMOKE-19's MIT-licensed excel-html-clipboard; see THIRD_PARTY_NOTICES.
use anyhow::{Context, Result, ensure};
use std::{
    ptr::{copy_nonoverlapping, null_mut},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
    },
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow},
};

static ACCESS: Mutex<()> = Mutex::new(());
struct Guard(HWND);
impl Guard {
    fn open() -> Result<Self> {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        ensure!(!window.is_null(), "Cannot create clipboard owner");
        for _ in 0..10 {
            if unsafe { OpenClipboard(window) } != 0 {
                return Ok(Self(window));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        unsafe {
            DestroyWindow(window);
        }
        anyhow::bail!("클립보드가 사용 중입니다. 다시 시도하세요")
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
            DestroyWindow(self.0);
        }
    }
}
fn format() -> Result<u32> {
    let name: Vec<u16> = "HTML Format\0".encode_utf16().collect();
    let value = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    ensure!(value != 0, "Cannot register HTML Format");
    Ok(value)
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn read() -> Result<(String, u32)> {
    let _access = ACCESS
        .lock()
        .map_err(|_| anyhow::anyhow!("Clipboard lock unavailable"))?;
    let _guard = Guard::open()?;
    let format = format()?;
    ensure!(
        unsafe { IsClipboardFormatAvailable(format) } != 0,
        "Excel에서 표를 복사한 뒤 붙여넣으세요"
    );
    unsafe {
        let handle = GetClipboardData(format);
        ensure!(!handle.is_null(), "Cannot read HTML clipboard");
        let size = GlobalSize(handle);
        ensure!(
            size > 0 && size <= super::html::MAX_HTML,
            "클립보드 HTML 크기 한도 초과"
        );
        let ptr = GlobalLock(handle);
        ensure!(!ptr.is_null(), "Cannot lock HTML clipboard");
        let data = std::slice::from_raw_parts(ptr.cast::<u8>(), size);
        let end = data.iter().position(|b| *b == 0).unwrap_or(size);
        let result = std::str::from_utf8(&data[..end])
            .context("Excel HTML must be UTF-8")
            .map(str::to_owned);
        GlobalUnlock(handle);
        Ok((result?, sequence()))
    }
}
pub fn write(html: &str, text: &str) -> Result<()> {
    let data = super::html::cf_html(html)?;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let unicode = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
    let _access = ACCESS
        .lock()
        .map_err(|_| anyhow::anyhow!("Clipboard lock unavailable"))?;
    let _guard = Guard::open()?;
    let format = format()?;
    // Allocate both formats before EmptyClipboard so allocation failure keeps the
    // previous clipboard. Windows derives ANSI/OEM fallback from CF_UNICODETEXT.
    let mut html = Memory::new(&data)?;
    let mut plain = Memory::new(unicode)?;
    ensure!(unsafe { EmptyClipboard() } != 0, "Cannot clear clipboard");
    html.publish(format)?;
    plain.publish(13)?;
    Ok(())
}
struct Memory(windows_sys::Win32::Foundation::HGLOBAL);
impl Memory {
    fn new(bytes: &[u8]) -> Result<Self> {
        let memory = Self(unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) });
        ensure!(!memory.0.is_null(), "Cannot allocate clipboard memory");
        let ptr = unsafe { GlobalLock(memory.0) };
        ensure!(!ptr.is_null(), "Cannot lock clipboard memory");
        unsafe {
            copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            GlobalUnlock(memory.0);
        }
        Ok(memory)
    }
    fn publish(&mut self, format: u32) -> Result<()> {
        ensure!(
            !unsafe { SetClipboardData(format, self.0) }.is_null(),
            "Cannot publish clipboard format"
        );
        self.0 = null_mut();
        Ok(())
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                GlobalFree(self.0);
            }
        }
    }
}
