//! Cross-platform discovery and geometry queries for desktop windows that the
//! overlay can attach to.
//!
//! All coordinates returned by this module use a top-left-origin desktop
//! coordinate system (logical points on macOS, physical pixels on Windows) so
//! callers outside the platform layer never deal with OS-specific window
//! handles or dictionary layouts. Each snapshot also reports the target
//! window's effective DPI (`96` for logical-point platforms) so callers can
//! normalize offsets and scaling across mixed-DPI monitors and DPR changes.

/// Axis-aligned rectangle of a tracked desktop window in top-left-origin
/// desktop coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackedWindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Platform-neutral snapshot of one desktop window that the overlay can track.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackedWindowInfo {
    pub window_id: u64,
    pub owner_name: String,
    pub title: String,
    pub bounds: TrackedWindowBounds,
    /// Native window z-order level (`kCGWindowLayer` / `NSWindowLevel` on
    /// macOS; `1` for topmost and `0` for normal on Windows).
    pub window_level: i32,
    /// Effective DPI of the window's coordinate space (`96` on macOS where
    /// CoreGraphics reports logical points; `GetDpiForWindow` on Windows where
    /// bounds are physical pixels).
    pub dpi: u32,
    pub is_minimized: bool,
    pub is_visible: bool,
}

impl TrackedWindowInfo {
    /// Scale factor mapping logical pixels (96 DPI) to this window's native
    /// coordinate units (`1.0` on macOS, `dpi / 96.0` on Windows).
    pub fn dpi_scale(&self) -> f64 {
        if self.dpi == 0 {
            1.0
        } else {
            f64::from(self.dpi) / 96.0
        }
    }
}

/// Minimum window width or height (in desktop units) required for a window to
/// be offered in the user-facing picker, filtering out invisible 1x1 helper
/// windows and menu-bar status items.
const MINIMUM_PICKABLE_WINDOW_EXTENT: u32 = 64;

/// Enumerate currently open normal application windows suitable for tracking.
///
/// BongoCat's own process windows, non-normal window layers, and tiny helper
/// windows are excluded.
pub fn list_trackable_windows() -> Vec<TrackedWindowInfo> {
    #[cfg(target_os = "macos")]
    {
        macos::list_trackable_windows()
    }
    #[cfg(target_os = "windows")]
    {
        windows::list_trackable_windows()
    }
}

/// Query the live geometry and visibility of a tracked window.
///
/// When `window_id` is provided, the platform adapter performs an O(1) direct
/// lookup first. If that window no longer exists and `owner_name` is provided,
/// it falls back to matching by owner name and optional window title so
/// tracking survives window reopens and application restarts.
pub fn query_tracked_window(
    window_id: Option<u64>,
    owner_name: Option<&str>,
    window_title: Option<&str>,
) -> Option<TrackedWindowInfo> {
    #[cfg(target_os = "macos")]
    {
        macos::query_tracked_window(window_id, owner_name, window_title)
    }
    #[cfg(target_os = "windows")]
    {
        windows::query_tracked_window(window_id, owner_name, window_title)
    }
}

/// Choose the best matching window from a candidate list given an owner name
/// and optional window title.
pub(crate) fn select_best_window_match(
    candidates: Vec<TrackedWindowInfo>,
    owner_name: &str,
    window_title: Option<&str>,
) -> Option<TrackedWindowInfo> {
    let target_owner = owner_name.trim();
    if target_owner.is_empty() {
        return None;
    }
    let target_title = window_title
        .map(str::trim)
        .filter(|title| !title.is_empty());

    let mut matching_owner: Vec<TrackedWindowInfo> = candidates
        .into_iter()
        .filter(|window| window.owner_name.eq_ignore_ascii_case(target_owner))
        .collect();

    if matching_owner.is_empty() {
        return None;
    }

    // Prefer normal-sized windows over tiny helper/popover windows (for example
    // 1x1 or 64x64 layer-0 utility windows) whenever at least one normal-sized
    // candidate exists for this owner.
    if matching_owner.iter().any(is_pickable_size) {
        matching_owner.retain(is_pickable_size);
    }

    if let Some(title) = target_title {
        if let Some(window) = best_by_area(&mut matching_owner, |window| {
            window.title.eq_ignore_ascii_case(title) && window.is_visible
        }) {
            return Some(window);
        }
        if let Some(window) = best_by_area(&mut matching_owner, |window| {
            window.title.eq_ignore_ascii_case(title)
        }) {
            return Some(window);
        }
        let lower_target = title.to_lowercase();
        if let Some(window) = best_by_area(&mut matching_owner, |window| {
            window.is_visible && window.title.to_lowercase().contains(&lower_target)
        }) {
            return Some(window);
        }
        if let Some(window) = best_by_area(&mut matching_owner, |window| {
            window.title.to_lowercase().contains(&lower_target)
        }) {
            return Some(window);
        }
    }

    if let Some(window) = best_by_area(&mut matching_owner, |window| window.is_visible) {
        return Some(window);
    }
    best_by_area(&mut matching_owner, |_| true)
}

fn is_pickable_size(window: &TrackedWindowInfo) -> bool {
    window.bounds.width >= MINIMUM_PICKABLE_WINDOW_EXTENT
        && window.bounds.height >= MINIMUM_PICKABLE_WINDOW_EXTENT
}

fn best_by_area(
    candidates: &mut Vec<TrackedWindowInfo>,
    predicate: impl Fn(&TrackedWindowInfo) -> bool,
) -> Option<TrackedWindowInfo> {
    let best_index = candidates
        .iter()
        .enumerate()
        .filter(|(_, window)| predicate(window))
        .max_by_key(|(index, window)| {
            (
                u64::from(window.bounds.width) * u64::from(window.bounds.height),
                std::cmp::Reverse(*index),
            )
        })
        .map(|(index, _)| index)?;
    Some(candidates.swap_remove(best_index))
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use objc2_core_foundation::{
        CFArray, CFBoolean, CFDictionary, CFNumber, CFNumberType, CFRetained, CFString, CFType,
        CGRect,
    };
    use objc2_core_graphics::{
        CGWindowID, CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID,
        kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName, kCGWindowNumber,
        kCGWindowOwnerName, kCGWindowOwnerPID,
    };
    use std::ffi::c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGRectMakeWithDictionaryRepresentation(
            dict: *const CFDictionary,
            rect: *mut CGRect,
        ) -> bool;
    }

    pub(super) fn list_trackable_windows() -> Vec<TrackedWindowInfo> {
        let current_pid = std::process::id() as i64;
        let options =
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
            return Vec::new();
        };
        let mut windows = parse_window_array(&list, current_pid, true);
        // Stable, readable order: group by app name, then title.
        windows.sort_by(|a, b| {
            a.owner_name
                .to_lowercase()
                .cmp(&b.owner_name.to_lowercase())
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                .then_with(|| a.window_id.cmp(&b.window_id))
        });
        windows
    }

    pub(super) fn query_tracked_window(
        window_id: Option<u64>,
        owner_name: Option<&str>,
        window_title: Option<&str>,
    ) -> Option<TrackedWindowInfo> {
        let current_pid = std::process::id() as i64;
        if let Some(id) = window_id
            && let Ok(cg_id) = CGWindowID::try_from(id)
            && cg_id != kCGNullWindowID
            && let Some(list) =
                CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, cg_id)
        {
            let parsed = parse_window_array(&list, current_pid, false);
            if let Some(window) = parsed.into_iter().find(|item| item.window_id == id) {
                return Some(window);
            }
        }

        let owner_name = owner_name?;
        let options = CGWindowListOption::OptionAll | CGWindowListOption::ExcludeDesktopElements;
        let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID)?;
        let candidates = parse_window_array(&list, current_pid, false);
        select_best_window_match(candidates, owner_name, window_title)
    }

    fn parse_window_array(
        list: &CFRetained<CFArray>,
        current_pid: i64,
        require_pickable_size: bool,
    ) -> Vec<TrackedWindowInfo> {
        let count = list.count();
        let mut results = Vec::new();
        for index in 0..count {
            // SAFETY: `index < list.count()` and `CGWindowListCopyWindowInfo`
            // returns a CFArray whose elements are CFDictionary instances.
            let raw = unsafe { list.value_at_index(index) };
            if raw.is_null() {
                continue;
            }
            // SAFETY: every entry in the CGWindowList array is a CFDictionary.
            let dict = unsafe { &*(raw as *const CFDictionary) };
            if let Some(info) = parse_window_dict(dict, current_pid, require_pickable_size) {
                results.push(info);
            }
        }
        results
    }

    fn parse_window_dict(
        dict: &CFDictionary,
        current_pid: i64,
        require_pickable_size: bool,
    ) -> Option<TrackedWindowInfo> {
        // SAFETY: `kCGWindow*` are immutable CoreGraphics CFString constants.
        let (key_pid, key_layer, key_number, key_owner_name, key_name, key_bounds, key_onscreen) = unsafe {
            (
                kCGWindowOwnerPID,
                kCGWindowLayer,
                kCGWindowNumber,
                kCGWindowOwnerName,
                kCGWindowName,
                kCGWindowBounds,
                kCGWindowIsOnscreen,
            )
        };

        let pid = dict_i64(dict, key_pid)?;
        if pid == current_pid {
            return None;
        }
        let layer = dict_i64(dict, key_layer).unwrap_or(-1);
        if layer != 0 {
            return None;
        }
        let window_id = dict_i64(dict, key_number).and_then(|id| u64::try_from(id).ok())?;
        let owner_name = dict_string(dict, key_owner_name)?;
        if owner_name.trim().is_empty() {
            return None;
        }
        let title = dict_string(dict, key_name).unwrap_or_default();
        let bounds = dict_bounds(dict, key_bounds)?;

        if require_pickable_size
            && (bounds.width < MINIMUM_PICKABLE_WINDOW_EXTENT
                || bounds.height < MINIMUM_PICKABLE_WINDOW_EXTENT)
        {
            return None;
        }
        if bounds.width == 0 || bounds.height == 0 {
            return None;
        }

        let is_onscreen = dict_bool(dict, key_onscreen).unwrap_or(false);
        Some(TrackedWindowInfo {
            window_id,
            owner_name,
            title,
            bounds,
            window_level: layer as i32,
            dpi: 96,
            is_minimized: !is_onscreen,
            is_visible: is_onscreen,
        })
    }

    fn dict_value(dict: &CFDictionary, key: &CFString) -> Option<*const c_void> {
        let key_ptr: *const CFString = key;
        // SAFETY: `dict` and `key` are valid CoreFoundation references.
        let value = unsafe { dict.value(key_ptr.cast::<c_void>()) };
        (!value.is_null()).then_some(value)
    }

    fn dict_i64(dict: &CFDictionary, key: &CFString) -> Option<i64> {
        let raw = dict_value(dict, key)?;
        // SAFETY: Caller passes a key whose CoreGraphics schema value is a CFNumber.
        let cf_type = unsafe { &*(raw as *const CFType) };
        let number = cf_type.downcast_ref::<CFNumber>()?;
        let mut out: i64 = 0;
        // SAFETY: `out` is a valid aligned `i64` pointer matching `SInt64Type`.
        let ok = unsafe {
            number.value(
                CFNumberType::SInt64Type,
                (&mut out as *mut i64).cast::<c_void>(),
            )
        };
        ok.then_some(out)
    }

    fn dict_bool(dict: &CFDictionary, key: &CFString) -> Option<bool> {
        let raw = dict_value(dict, key)?;
        // SAFETY: Caller passes a key whose CoreGraphics schema value is a CFBoolean.
        let cf_type = unsafe { &*(raw as *const CFType) };
        let boolean = cf_type.downcast_ref::<CFBoolean>()?;
        Some(boolean.value())
    }

    fn dict_string(dict: &CFDictionary, key: &CFString) -> Option<String> {
        let raw = dict_value(dict, key)?;
        // SAFETY: Caller passes a key whose CoreGraphics schema value is a CFString.
        let cf_type = unsafe { &*(raw as *const CFType) };
        let string = cf_type.downcast_ref::<CFString>()?;
        Some(string.to_string())
    }

    fn dict_bounds(dict: &CFDictionary, key: &CFString) -> Option<TrackedWindowBounds> {
        let raw = dict_value(dict, key)?;
        // SAFETY: `kCGWindowBounds` maps to a CFDictionary encoding a CGRect.
        let cf_type = unsafe { &*(raw as *const CFType) };
        let bounds_dict = cf_type.downcast_ref::<CFDictionary>()?;
        let mut rect = CGRect::default();
        // SAFETY: `bounds_dict` is a valid CFDictionary and `rect` is writable stack storage.
        let ok = unsafe { CGRectMakeWithDictionaryRepresentation(bounds_dict, &mut rect) };
        if !ok
            || !rect.origin.x.is_finite()
            || !rect.origin.y.is_finite()
            || !rect.size.width.is_finite()
            || !rect.size.height.is_finite()
            || rect.size.width < 0.0
            || rect.size.height < 0.0
        {
            return None;
        }
        Some(TrackedWindowBounds {
            x: rect.origin.x.round() as i32,
            y: rect.origin.y.round() as i32,
            width: rect.size.width.round() as u32,
            height: rect.size.height.round() as u32,
        })
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use ::windows::{
        Win32::{
            Foundation::{CloseHandle, HWND, LPARAM, RECT},
            Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            System::Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            UI::HiDpi::GetDpiForWindow,
            UI::WindowsAndMessaging::{
                EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
                GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            },
        },
        core::{BOOL, PWSTR},
    };
    use std::path::Path;

    pub(super) fn list_trackable_windows() -> Vec<TrackedWindowInfo> {
        let mut windows = enumerate_windows(true);
        windows.sort_by(|a, b| {
            a.owner_name
                .to_lowercase()
                .cmp(&b.owner_name.to_lowercase())
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                .then_with(|| a.window_id.cmp(&b.window_id))
        });
        windows
    }

    pub(super) fn query_tracked_window(
        window_id: Option<u64>,
        owner_name: Option<&str>,
        window_title: Option<&str>,
    ) -> Option<TrackedWindowInfo> {
        let current_pid = std::process::id();
        if let Some(id) = window_id
            && id != 0
        {
            let hwnd = HWND(id as usize as *mut core::ffi::c_void);
            // SAFETY: `IsWindow` validates whether the numeric handle still refers
            // to a live top-level Win32 window before any further read.
            if unsafe { IsWindow(Some(hwnd)).as_bool() }
                && let Some(info) = inspect_hwnd(hwnd, current_pid, false)
            {
                return Some(info);
            }
        }

        let owner_name = owner_name?;
        let candidates = enumerate_windows(false);
        select_best_window_match(candidates, owner_name, window_title)
    }

    struct EnumContext {
        current_pid: u32,
        require_pickable: bool,
        windows: Vec<TrackedWindowInfo>,
    }

    fn enumerate_windows(require_pickable: bool) -> Vec<TrackedWindowInfo> {
        let mut context = EnumContext {
            current_pid: std::process::id(),
            require_pickable,
            windows: Vec::new(),
        };
        // SAFETY: `EnumWindows` invokes `enum_proc` synchronously on this thread
        // before returning, so `&mut context` remains live for the entire call.
        let _ = unsafe {
            EnumWindows(
                Some(enum_proc),
                LPARAM((&mut context as *mut EnumContext) as isize),
            )
        };
        context.windows
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` was constructed from `&mut EnumContext` in `enumerate_windows`.
        let context = unsafe { &mut *(lparam.0 as *mut EnumContext) };
        if let Some(info) = inspect_hwnd(hwnd, context.current_pid, context.require_pickable) {
            context.windows.push(info);
        }
        BOOL(1)
    }

    fn inspect_hwnd(
        hwnd: HWND,
        current_pid: u32,
        require_pickable: bool,
    ) -> Option<TrackedWindowInfo> {
        // SAFETY: read-only Win32 queries on a live HWND.
        unsafe {
            let mut pid = 0_u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == current_pid {
                return None;
            }
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return None;
            }
            let visible = IsWindowVisible(hwnd).as_bool();
            let minimized = IsIconic(hwnd).as_bool();
            let cloaked = window_is_cloaked(hwnd);
            if require_pickable && (!visible || minimized || cloaked) {
                return None;
            }

            let title = window_title(hwnd);
            if require_pickable && title.trim().is_empty() {
                return None;
            }
            let owner_name = process_name(pid).unwrap_or_else(|| title.clone());
            if owner_name.trim().is_empty() {
                return None;
            }

            let bounds = window_bounds(hwnd)?;
            if require_pickable
                && (bounds.width < MINIMUM_PICKABLE_WINDOW_EXTENT
                    || bounds.height < MINIMUM_PICKABLE_WINDOW_EXTENT)
            {
                return None;
            }

            Some(TrackedWindowInfo {
                window_id: hwnd.0 as usize as u64,
                owner_name,
                title,
                bounds,
                window_level: i32::from((ex_style & WS_EX_TOPMOST.0) != 0),
                dpi: window_dpi(hwnd),
                is_minimized: minimized || cloaked,
                is_visible: visible && !minimized && !cloaked,
            })
        }
    }

    unsafe fn window_dpi(hwnd: HWND) -> u32 {
        // SAFETY: read-only DPI query on a live HWND.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi != 0 { dpi } else { 96 }
    }

    unsafe fn window_is_cloaked(hwnd: HWND) -> bool {
        let mut cloaked = 0_u32;
        // SAFETY: `cloaked` is writable stack storage of exact size `u32`.
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        hr.is_ok() && cloaked != 0
    }

    unsafe fn window_bounds(hwnd: HWND) -> Option<TrackedWindowBounds> {
        let mut rect = RECT::default();
        // SAFETY: `rect` is writable stack storage of exact size `RECT`.
        let dwm_ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
        };
        if !dwm_ok {
            // SAFETY: `rect` is writable stack storage.
            unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
        }
        let width = rect.right.saturating_sub(rect.left);
        let height = rect.bottom.saturating_sub(rect.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(TrackedWindowBounds {
            x: rect.left,
            y: rect.top,
            width: width as u32,
            height: height as u32,
        })
    }

    unsafe fn window_title(hwnd: HWND) -> String {
        // SAFETY: read-only length query followed by bounded UTF-16 buffer fill.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buffer = vec![0_u16; (len as usize) + 1];
        let written = unsafe { GetWindowTextW(hwnd, &mut buffer) };
        if written <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..written as usize])
    }

    unsafe fn process_name(pid: u32) -> Option<String> {
        // SAFETY: `OpenProcess` handle is closed before returning.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
        let mut buffer = vec![0_u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut size,
            )
            .is_ok()
        };
        let _ = unsafe { CloseHandle(handle) };
        if !ok || size == 0 {
            return None;
        }
        let full_path = String::from_utf16_lossy(&buffer[..size as usize]);
        Path::new(&full_path)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(ToOwned::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: u64, owner: &str, title: &str, visible: bool) -> TrackedWindowInfo {
        TrackedWindowInfo {
            window_id: id,
            owner_name: owner.to_owned(),
            title: title.to_owned(),
            bounds: TrackedWindowBounds {
                x: 100,
                y: 100,
                width: 800,
                height: 600,
            },
            window_level: 0,
            dpi: 96,
            is_minimized: !visible,
            is_visible: visible,
        }
    }

    #[test]
    fn match_prefers_exact_visible_title_then_substring_then_visible_owner() {
        let candidates = vec![
            sample(1, "Code", "README.md - Visual Studio Code", true),
            sample(2, "Code", "main.rs - Visual Studio Code", true),
            sample(3, "Safari", "GitHub", true),
        ];

        let exact = select_best_window_match(
            candidates.clone(),
            "code",
            Some("main.rs - Visual Studio Code"),
        );
        assert_eq!(exact.map(|w| w.window_id), Some(2));

        let partial = select_best_window_match(candidates.clone(), "Code", Some("README"));
        assert_eq!(partial.map(|w| w.window_id), Some(1));

        let fallback = select_best_window_match(candidates, "Code", Some("other.rs"));
        assert_eq!(fallback.map(|w| w.window_id), Some(1));
    }

    #[test]
    fn match_returns_none_when_owner_absent() {
        let candidates = vec![sample(1, "Safari", "GitHub", true)];
        assert_eq!(select_best_window_match(candidates, "Firefox", None), None);
    }

    #[test]
    fn match_without_title_prefers_largest_visible_normal_window_over_helpers() {
        let mut tiny = sample(1, "Cindy", "", true);
        tiny.bounds = TrackedWindowBounds {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        };
        let mut popover = sample(2, "Cindy", "", true);
        popover.bounds = TrackedWindowBounds {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
        };
        let mut main = sample(3, "Cindy", "", true);
        main.bounds = TrackedWindowBounds {
            x: 27,
            y: 447,
            width: 1585,
            height: 850,
        };
        let picked = select_best_window_match(vec![tiny, popover, main], "Cindy", None);
        assert_eq!(picked.map(|w| w.window_id), Some(3));
    }
}
