//! Real macOS Accessibility reads. Start from the bound application pid,
//! never from the system-wide focused element.

use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use super::{
    AX_CALL_TIMEOUT_SEC, AxNode, AxRole, AxTarget, BoundAcquireError, TRAVERSAL_BUDGET_NS,
};
use crate::runtime::adapter::Candidate;

#[link(name = "ApplicationServices", kind = "framework")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
    fn AXUIElementCopyAttributeValue(
        element: *mut c_void,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *mut c_void, timeout_in_seconds: f32) -> i32;
    fn AXUIElementGetPid(element: *mut c_void, pid: *mut i32) -> i32;
    fn CFRelease(cf: *const c_void);
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> *mut c_void;
    fn CFStringGetCString(
        string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFURLCreateFromFileSystemRepresentation(
        alloc: *const c_void,
        buffer: *const u8,
        length: isize,
        is_directory: bool,
    ) -> *mut c_void;
    fn CFBundleCreate(alloc: *const c_void, bundle_url: *const c_void) -> *mut c_void;
    fn CFBundleGetIdentifier(bundle: *const c_void) -> *const c_void;
}

const UTF8: u32 = 0x0800_0100;
const AX_OK: i32 = 0;
const PATH_CAP: usize = 4096;

struct Cf(*const c_void);

impl Cf {
    fn from_owned(ptr: *const c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn as_ptr(&self) -> *const c_void {
        self.0
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: owned CFType from Create/Copy.
            unsafe { CFRelease(self.0) }
        }
    }
}

pub fn process_trusted() -> bool {
    // SAFETY: AXIsProcessTrusted is a boolean preflight and does not prompt.
    unsafe { AXIsProcessTrusted() }
}

pub fn snapshot(target: &AxTarget, now_ns: u64) -> Result<Candidate, BoundAcquireError> {
    let window = copy_bound_window(target, now_ns)?;
    super::snapshot(&window, target, now_ns)
}

fn copy_bound_window(target: &AxTarget, now_ns: u64) -> Result<AxNode, BoundAcquireError> {
    if !process_trusted() {
        return Err(BoundAcquireError::Untrusted);
    }
    let pid = target
        .process_instance_id
        .parse::<i32>()
        .map_err(|_| BoundAcquireError::UncertainAttribution)?;
    let bundle = bundle_id_for_pid(pid).ok_or(BoundAcquireError::UncertainAttribution)?;
    if bundle != target.bundle_id {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    // SAFETY: AXUIElementCreateApplication returns a +1 AXUIElement or null.
    let app = Cf::from_owned(unsafe { AXUIElementCreateApplication(pid) } as *const c_void)
        .ok_or(BoundAcquireError::TargetMissing)?;
    // SAFETY: messaging timeout is set on our application element only.
    unsafe {
        AXUIElementSetMessagingTimeout(app.as_ptr() as *mut c_void, AX_CALL_TIMEOUT_SEC);
    }
    let windows =
        attr(app.as_ptr() as *mut c_void, "AXWindows").ok_or(BoundAcquireError::TargetMissing)?;
    if cf_type(windows.as_ptr()) != array_type() {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    // SAFETY: windows is a CFArray produced by AXWindows.
    let count = unsafe { CFArrayGetCount(windows.as_ptr()) };
    let deadline = now_ns.saturating_add(TRAVERSAL_BUDGET_NS);
    let mut now = now_ns;
    for index in 0..count {
        now = now.saturating_add(1_000_000);
        if now >= deadline {
            return Err(BoundAcquireError::Timeout);
        }
        // SAFETY: index is in range for this AXWindows array.
        let window_ptr = unsafe { CFArrayGetValueAtIndex(windows.as_ptr(), index) as *mut c_void };
        if window_ptr.is_null() {
            continue;
        }
        let mut window_pid = 0i32;
        // SAFETY: pid out-parameter for this element.
        if unsafe { AXUIElementGetPid(window_ptr, &mut window_pid) } != AX_OK || window_pid != pid {
            return Err(BoundAcquireError::UncertainAttribution);
        }
        let identifier = string_attr(window_ptr, "AXIdentifier");
        let token = identifier.unwrap_or_else(|| format!("ax:{index}"));
        if token != target.window_token {
            continue;
        }
        let mut node = copy_element(window_ptr, pid, &bundle, &token, 0, &mut now, deadline)?;
        node.role = AxRole::Window;
        node.pid = pid;
        node.bundle_id = bundle;
        node.window_token = token;
        return Ok(node);
    }
    Err(BoundAcquireError::TargetMissing)
}

fn copy_element(
    element: *mut c_void,
    pid: i32,
    bundle: &str,
    token: &str,
    depth: usize,
    now: &mut u64,
    deadline: u64,
) -> Result<AxNode, BoundAcquireError> {
    *now = now.saturating_add(1_000_000);
    if *now >= deadline {
        return Err(BoundAcquireError::Timeout);
    }
    if depth > super::MAX_DEPTH {
        return Ok(stub(AxRole::Other, pid, bundle, token));
    }
    let role_name = string_attr(element, "AXRole").unwrap_or_default();
    let role = match role_name.as_str() {
        "AXWindow" => AxRole::Window,
        "AXTextArea" => AxRole::TextArea,
        "AXTextField" => AxRole::TextField,
        "AXStaticText" => AxRole::StaticText,
        "AXSecureTextField" => AxRole::SecureTextField,
        "AXApplication" => AxRole::Application,
        _ => AxRole::Other,
    };
    let secure = role == AxRole::SecureTextField
        || string_attr(element, "AXSubrole").as_deref() == Some("AXSecureTextField");
    let text = if secure {
        None
    } else if matches!(
        role,
        AxRole::TextArea | AxRole::TextField | AxRole::StaticText
    ) {
        string_attr(element, "AXValue")
    } else {
        None
    };
    let mut children = Vec::new();
    if !secure && let Some(array) = attr(element, "AXChildren") {
        if cf_type(array.as_ptr()) == array_type() {
            // SAFETY: array is a CFArray from AXChildren.
            let count = unsafe { CFArrayGetCount(array.as_ptr()) };
            for index in 0..count {
                if children.len() + 1 > super::MAX_VISITED_NODES {
                    break;
                }
                // SAFETY: child pointer is borrowed from the AXChildren array.
                let child = unsafe { CFArrayGetValueAtIndex(array.as_ptr(), index) as *mut c_void };
                if child.is_null() {
                    continue;
                }
                children.push(copy_element(
                    child,
                    pid,
                    bundle,
                    token,
                    depth + 1,
                    now,
                    deadline,
                )?);
            }
        }
    }
    Ok(AxNode {
        role,
        pid,
        bundle_id: bundle.into(),
        window_token: token.into(),
        focused: false,
        secure,
        text,
        visit_cost_ns: 1_000_000,
        children,
    })
}

fn stub(role: AxRole, pid: i32, bundle: &str, token: &str) -> AxNode {
    AxNode {
        role,
        pid,
        bundle_id: bundle.into(),
        window_token: token.into(),
        focused: false,
        secure: false,
        text: None,
        visit_cost_ns: 1,
        children: Vec::new(),
    }
}

fn attr(element: *mut c_void, name: &str) -> Option<Cf> {
    let key = cfstring(name)?;
    let mut value = ptr::null();
    // SAFETY: CopyAttributeValue writes a +1 object or leaves value null.
    let status = unsafe { AXUIElementCopyAttributeValue(element, key.as_ptr(), &mut value) };
    if status != AX_OK {
        return None;
    }
    Cf::from_owned(value)
}

fn string_attr(element: *mut c_void, name: &str) -> Option<String> {
    let value = attr(element, name)?;
    cfstring_lossy(value.as_ptr())
}

fn cfstring(name: &str) -> Option<Cf> {
    let c = CString::new(name).ok()?;
    // SAFETY: UTF-8 CString lives for the call; Create returns +1 or null.
    Cf::from_owned(
        unsafe { CFStringCreateWithCString(ptr::null(), c.as_ptr(), UTF8) } as *const c_void,
    )
}

fn cfstring_lossy(ptr: *const c_void) -> Option<String> {
    if ptr.is_null() || cf_type(ptr) != string_type() {
        return None;
    }
    let mut buf = [0u8; 4096];
    // SAFETY: buffer is a writable C string destination for this CFString.
    let ok = unsafe {
        CFStringGetCString(
            ptr,
            buf.as_mut_ptr() as *mut c_char,
            buf.len() as isize,
            UTF8,
        )
    };
    if !ok {
        return None;
    }
    CStr::from_bytes_until_nul(&buf)
        .ok()
        .and_then(|s| s.to_str().ok())
        .map(str::to_owned)
}

fn cf_type(ptr: *const c_void) -> usize {
    // SAFETY: ptr is a live CFType for this call.
    unsafe { CFGetTypeID(ptr) }
}

fn string_type() -> usize {
    // SAFETY: CFStringGetTypeID is a constant type lookup.
    unsafe { CFStringGetTypeID() }
}

fn array_type() -> usize {
    // SAFETY: CFArrayGetTypeID is a constant type lookup.
    unsafe { CFArrayGetTypeID() }
}

fn bundle_id_for_pid(pid: i32) -> Option<String> {
    let mut path = [0u8; PATH_CAP];
    // SAFETY: proc_pidpath writes at most PATH_CAP bytes into path.
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr() as *mut c_void, path.len() as u32) };
    if n <= 0 {
        return None;
    }
    let exe = std::str::from_utf8(&path[..n as usize]).ok()?;
    let end = exe.find(".app").map(|i| i + 4)?;
    let bundle_path = exe.get(..end)?;
    // SAFETY: path bytes are a directory filesystem representation for this .app.
    let url = Cf::from_owned(unsafe {
        CFURLCreateFromFileSystemRepresentation(
            ptr::null(),
            bundle_path.as_ptr(),
            bundle_path.len() as isize,
            true,
        )
    } as *const c_void)?;
    // SAFETY: url is a live file-system CFURL for the bound pid's bundle.
    let bundle =
        Cf::from_owned(unsafe { CFBundleCreate(ptr::null(), url.as_ptr()) } as *const c_void)?;
    // SAFETY: identifier is borrowed from the bundle; not released here.
    let ident = unsafe { CFBundleGetIdentifier(bundle.as_ptr()) };
    cfstring_lossy(ident)
}
