use crate::capture::{Area, Display, Topology};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::POINT,
    Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub(super) fn snapshot() -> Topology {
    unsafe {
        let desktop = Area {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        };
        Topology::new(desktop, active_displays().unwrap_or_default())
    }
}

fn active_displays() -> Option<Vec<Display>> {
    unsafe {
        let (mut count, mut mode_count) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut count, &mut mode_count) != 0 {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            null_mut(),
        ) != 0
            || count as i32 != GetSystemMetrics(SM_CMONITORS)
        {
            return None;
        }
        paths[..count as usize]
            .iter()
            .map(|path| {
                let source = path.sourceInfo;
                // Without QDC_VIRTUAL_MODE_AWARE the union contains a full modeInfoIdx.
                let mode =
                    modes[..mode_count as usize].get(source.Anonymous.modeInfoIdx as usize)?;
                if mode.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                    || mode.id != source.id
                    || mode.adapterId.HighPart != source.adapterId.HighPart
                    || mode.adapterId.LowPart != source.adapterId.LowPart
                    || path.targetInfo.targetAvailable == 0
                {
                    return None;
                }
                display(mode.Anonymous.sourceMode, path.targetInfo)
            })
            .collect()
    }
}

fn display(
    source: DISPLAYCONFIG_SOURCE_MODE,
    target: DISPLAYCONFIG_PATH_TARGET_INFO,
) -> Option<Display> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        ..Default::default()
    };
    // Only the target interface path is persistent. Neither the enumeration index,
    // the GDI source name, nor HMONITOR identifies the screen across restarts.
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut name).cast()) } != 0 {
        return None;
    }
    let end = name.monitorDevicePath.iter().position(|&ch| ch == 0)?;
    let device_path = String::from_utf16(&name.monitorDevicePath[..end]).ok()?;
    let bounds = Area {
        left: source.position.x,
        top: source.position.y,
        width: source.width.try_into().ok()?,
        height: source.height.try_into().ok()?,
    };
    let rotation = match target.rotation {
        DISPLAYCONFIG_ROTATION_IDENTITY => 0,
        DISPLAYCONFIG_ROTATION_ROTATE90 => 90,
        DISPLAYCONFIG_ROTATION_ROTATE180 => 180,
        DISPLAYCONFIG_ROTATION_ROTATE270 => 270,
        _ => return None,
    };
    unsafe {
        let origin = POINT {
            x: bounds.left,
            y: bounds.top,
        };
        let monitor = MonitorFromPoint(origin, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let r = info.rcMonitor;
        if r.left != bounds.left
            || r.top != bounds.top
            || r.right != bounds.left.checked_add(bounds.width)?
            || r.bottom != bounds.top.checked_add(bounds.height)?
        {
            return None;
        }
        // GetDpiForMonitor can report process-wide DPI. Query a hidden per-monitor
        // aware window instead, and verify Windows placed it on this very display.
        let probe = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            windows_sys::w!("STATIC"),
            null(),
            WS_POPUP,
            origin.x,
            origin.y,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if probe.is_null() {
            return None;
        }
        let placed = MonitorFromWindow(probe, MONITOR_DEFAULTTONULL);
        let dpi = GetDpiForWindow(probe);
        DestroyWindow(probe);
        (placed == monitor).then_some(Display {
            device_path,
            bounds,
            dpi,
            rotation,
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        })
    }
}
