//! Native macOS Accessibility (`AXUIElement`) window control backend.
//!
//! Incorporates battle-tested macOS window management patterns used by Raycast & Rectangle:
//! - Accurate AppKit (`NSScreen::visibleFrame`) → Quartz/AX top-left coordinate conversion.
//! - Spatially sorted multi-display ordering (left-to-right, top-to-bottom).
//! - Fallback to `CGWindowListCopyWindowInfo` z-order when Shortcut itself is frontmost.
//! - Temporary `AXEnhancedUserInterface` toggle around move/resize for crisp Chrome/Electron snaps.
//! - `Size → Position → Size → Position` sequence to avoid cross-display clamping glitches.

use std::ffi::{CString, c_char, c_void};
use std::ptr;

use objc2::MainThreadMarker;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSScreen, NSWorkspace};
use shortcut_sdk::{PluginError, PluginResult};

use crate::layout::Rect;

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFNumberRef = *const c_void;
type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;
type AXError = i32;

const AX_ERROR_SUCCESS: AXError = 0;
const AX_VALUE_CGPOINT: u32 = 1;
const AX_VALUE_CGSIZE: u32 = 2;
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT32_TYPE: i32 = 3;
const CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGSize {
    width: f64,
    height: f64,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXValueCreate(value_type: u32, value_ptr: *const c_void) -> AXValueRef;
    fn AXValueGetValue(value: AXValueRef, value_type: u32, value_ptr: *mut c_void) -> bool;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFEqual(cf1: CFTypeRef, cf2: CFTypeRef) -> bool;
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFArrayGetCount(array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: isize) -> CFTypeRef;
    fn CFNumberGetValue(number: CFNumberRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
}

/// RAII wrapper ensuring every owned CoreFoundation / AXUIElement reference is released.
struct CfRef(CFTypeRef);

impl CfRef {
    fn new(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_str(s: &str) -> Option<CfRef> {
    let cstr = CString::new(s).ok()?;
    let ptr = unsafe { CFStringCreateWithCString(ptr::null(), cstr.as_ptr(), CF_STRING_ENCODING_UTF8) };
    CfRef::new(ptr)
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

pub fn prompt_accessibility_permission() -> bool {
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt as CFTypeRef];
        let values = [kCFBooleanTrue];
        let dict = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        let Some(dict_ref) = CfRef::new(dict) else {
            return AXIsProcessTrusted();
        };
        AXIsProcessTrustedWithOptions(dict_ref.as_ptr())
    }
}

/// Live snapshot of the target user window plus opaque handles to apply changes.
pub struct TargetWindow {
    pub key: String,
    pub rect: Rect,
    app: CfRef,
    window: CfRef,
}

impl TargetWindow {
    /// Applies `target` rect cleanly, guarding Chrome/Electron `AXEnhancedUserInterface`
    /// and running the multi-step `Position`/`Size` dance to avoid cross-display clamping.
    pub fn apply_rect(&self, target: Rect) -> PluginResult<()> {
        let enhanced_attr = cf_str("AXEnhancedUserInterface");
        let was_enhanced = enhanced_attr
            .as_ref()
            .is_some_and(|attr| get_ax_bool(&self.app, attr));

        if was_enhanced && let Some(attr) = &enhanced_attr {
            unsafe {
                AXUIElementSetAttributeValue(self.app.as_ptr(), attr.as_ptr(), kCFBooleanFalse);
            }
        }

        let shrinking = target.width < self.rect.width || target.height < self.rect.height;
        if shrinking {
            let _ = set_ax_size(&self.window, target.width, target.height);
        }
        set_ax_position(&self.window, target.x, target.y)?;
        set_ax_size(&self.window, target.width, target.height)?;
        // Second position pass ensures windows moving across mismatched displays land accurately.
        let _ = set_ax_position(&self.window, target.x, target.y);

        if was_enhanced && let Some(attr) = &enhanced_attr {
            unsafe {
                AXUIElementSetAttributeValue(self.app.as_ptr(), attr.as_ptr(), kCFBooleanTrue);
            }
        }

        Ok(())
    }
}

/// Returns visible frames of all connected macOS displays in AX (top-left) coordinates,
/// sorted spatially left-to-right, then top-to-bottom.
pub fn visible_displays() -> Vec<Rect> {
    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return Vec::new();
        };
        let screens = NSScreen::screens(mtm);
        if screens.is_empty() {
            return Vec::new();
        }
        // AppKit measures all screen coordinates relative to screens[0]'s bottom-left origin.
        let primary_height = screens.objectAtIndex(0).frame().size.height;

        let mut rects: Vec<Rect> = screens
            .iter()
            .map(|screen| {
                let vis = screen.visibleFrame();
                let ax_x = vis.origin.x;
                let ax_y = primary_height - (vis.origin.y + vis.size.height);
                Rect::new(ax_x, ax_y, vis.size.width, vis.size.height).rounded()
            })
            .collect();

        rects.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
        rects
    })
}

/// Resolves the frontmost non-Shortcut application's active window via macOS Accessibility.
pub fn frontmost_target_window() -> PluginResult<TargetWindow> {
    if !is_accessibility_trusted() {
        let _ = prompt_accessibility_permission();
        return Err(PluginError::Runtime(
            "Accessibility access needed — enable Shortcut in System Settings → Privacy & Security → Accessibility".into(),
        ));
    }

    let pid = resolve_target_app_pid()
        .ok_or_else(|| PluginError::NotFound("no active application window found".into()))?;

    let app = CfRef::new(unsafe { AXUIElementCreateApplication(pid) })
        .ok_or_else(|| PluginError::Runtime("failed to access application via Accessibility".into()))?;

    let window = copy_ax_element(&app, "AXFocusedWindow")
        .or_else(|| copy_ax_element(&app, "AXMainWindow"))
        .or_else(|| first_ax_window(&app))
        .ok_or_else(|| PluginError::NotFound("focused app has no resizable window".into()))?;

    let pos = get_ax_position(&window)
        .ok_or_else(|| PluginError::Runtime("unable to read window position".into()))?;
    let size = get_ax_size(&window)
        .ok_or_else(|| PluginError::Runtime("unable to read window size".into()))?;

    let title_key = copy_ax_string_hash(&window).unwrap_or(0);
    let key = format!("{pid}:{title_key:x}");

    Ok(TargetWindow {
        key,
        rect: Rect::new(pos.x, pos.y, size.width, size.height),
        app,
        window,
    })
}

fn resolve_target_app_pid() -> Option<i32> {
    let self_pid = std::process::id() as i32;

    // Fast path: Shortcut's floating panel is non-activating, so NSWorkspace's frontmost app
    // is normally the exact app behind the launcher.
    let ws_pid = autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map(|app| app.processIdentifier())
    });
    if let Some(pid) = ws_pid
        && pid != self_pid
    {
        return Some(pid);
    }

    // Fallback: if Shortcut itself was active (e.g. user clicked Settings first), walk the
    // on-screen window z-order list and grab the top normal-layer window of another app.
    let list_ptr = unsafe {
        CGWindowListCopyWindowInfo(
            CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        )
    };
    let list = CfRef::new(list_ptr)?;
    let layer_key = cf_str("kCGWindowLayer")?;
    let pid_key = cf_str("kCGWindowOwnerPID")?;

    let count = unsafe { CFArrayGetCount(list.as_ptr()) };
    for i in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(list.as_ptr(), i) };
        if dict.is_null() {
            continue;
        }
        let layer = dict_get_i32(dict, layer_key.as_ptr()).unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        if let Some(owner_pid) = dict_get_i32(dict, pid_key.as_ptr())
            && owner_pid != self_pid
        {
            return Some(owner_pid);
        }
    }

    None
}

fn dict_get_i32(dict: CFDictionaryRef, key: CFStringRef) -> Option<i32> {
    let val = unsafe { CFDictionaryGetValue(dict, key) };
    if val.is_null() {
        return None;
    }
    let mut out: i32 = 0;
    let ok = unsafe { CFNumberGetValue(val, CF_NUMBER_SINT32_TYPE, (&mut out as *mut i32).cast()) };
    ok.then_some(out)
}

fn copy_ax_element(parent: &CfRef, attr_name: &str) -> Option<CfRef> {
    let attr = cf_str(attr_name)?;
    let mut raw: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(parent.as_ptr(), attr.as_ptr(), &mut raw) };
    if err == AX_ERROR_SUCCESS {
        CfRef::new(raw)
    } else {
        None
    }
}

fn first_ax_window(app: &CfRef) -> Option<CfRef> {
    let attr = cf_str("AXWindows")?;
    let mut raw: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(app.as_ptr(), attr.as_ptr(), &mut raw) };
    if err != AX_ERROR_SUCCESS {
        return None;
    }
    let array = CfRef::new(raw)?;
    if unsafe { CFArrayGetCount(array.as_ptr()) } <= 0 {
        return None;
    }
    let elem = unsafe { CFArrayGetValueAtIndex(array.as_ptr(), 0) };
    if elem.is_null() {
        return None;
    }
    // Retain because CFArrayGetValueAtIndex follows the Get rule (borrowed reference).
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    }
    CfRef::new(unsafe { CFRetain(elem) })
}

fn copy_ax_string_hash(window: &CfRef) -> Option<u64> {
    let attr = cf_str("AXTitle")?;
    let mut raw: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(window.as_ptr(), attr.as_ptr(), &mut raw) };
    if err != AX_ERROR_SUCCESS {
        return None;
    }
    let title = CfRef::new(raw)?;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFHash(cf: CFTypeRef) -> usize;
    }
    Some(unsafe { CFHash(title.as_ptr()) as u64 })
}

fn get_ax_bool(element: &CfRef, attr: &CfRef) -> bool {
    let mut raw: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(element.as_ptr(), attr.as_ptr(), &mut raw) };
    if err != AX_ERROR_SUCCESS {
        return false;
    }
    let Some(val) = CfRef::new(raw) else {
        return false;
    };
    unsafe { CFEqual(val.as_ptr(), kCFBooleanTrue) }
}

fn get_ax_position(window: &CfRef) -> Option<CGPoint> {
    let attr = cf_str("AXPosition")?;
    let mut raw: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(window.as_ptr(), attr.as_ptr(), &mut raw) };
    if err != AX_ERROR_SUCCESS {
        return None;
    }
    let val = CfRef::new(raw)?;
    let mut pt = CGPoint { x: 0.0, y: 0.0 };
    let ok = unsafe { AXValueGetValue(val.as_ptr(), AX_VALUE_CGPOINT, (&mut pt as *mut CGPoint).cast()) };
    ok.then_some(pt)
}

fn get_ax_size(window: &CfRef) -> Option<CGSize> {
    let attr = cf_str("AXSize")?;
    let mut raw: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(window.as_ptr(), attr.as_ptr(), &mut raw) };
    if err != AX_ERROR_SUCCESS {
        return None;
    }
    let val = CfRef::new(raw)?;
    let mut sz = CGSize {
        width: 0.0,
        height: 0.0,
    };
    let ok = unsafe { AXValueGetValue(val.as_ptr(), AX_VALUE_CGSIZE, (&mut sz as *mut CGSize).cast()) };
    ok.then_some(sz)
}

fn set_ax_position(window: &CfRef, x: f64, y: f64) -> PluginResult<()> {
    let attr = cf_str("AXPosition")
        .ok_or_else(|| PluginError::Runtime("failed to build AXPosition key".into()))?;
    let pt = CGPoint { x, y };
    let val = CfRef::new(unsafe { AXValueCreate(AX_VALUE_CGPOINT, (&pt as *const CGPoint).cast()) })
        .ok_or_else(|| PluginError::Runtime("failed to allocate AXPoint".into()))?;
    let err = unsafe { AXUIElementSetAttributeValue(window.as_ptr(), attr.as_ptr(), val.as_ptr()) };
    if err == AX_ERROR_SUCCESS {
        Ok(())
    } else {
        Err(PluginError::Runtime(format!(
            "window refused position update (AXError {err})"
        )))
    }
}

fn set_ax_size(window: &CfRef, width: f64, height: f64) -> PluginResult<()> {
    let attr = cf_str("AXSize")
        .ok_or_else(|| PluginError::Runtime("failed to build AXSize key".into()))?;
    let sz = CGSize { width, height };
    let val = CfRef::new(unsafe { AXValueCreate(AX_VALUE_CGSIZE, (&sz as *const CGSize).cast()) })
        .ok_or_else(|| PluginError::Runtime("failed to allocate AXSize".into()))?;
    let err = unsafe { AXUIElementSetAttributeValue(window.as_ptr(), attr.as_ptr(), val.as_ptr()) };
    if err == AX_ERROR_SUCCESS {
        Ok(())
    } else {
        Err(PluginError::Runtime(format!(
            "window refused size update (AXError {err})"
        )))
    }
}
