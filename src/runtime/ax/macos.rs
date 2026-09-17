//! Real macOS Accessibility reads. Start from the bound application pid,
//! never from the system-wide focused element.

use std::ffi::{CString, c_char, c_void};
use std::ptr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    AX_CALL_TIMEOUT_SEC, AxNode, AxRole, AxTarget, BoundAcquireError, TRAVERSAL_BUDGET_NS,
};
use crate::runtime::adapter::Candidate;

#[link(name = "ApplicationServices", kind = "framework")]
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
    fn AXUIElementGetTypeID() -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFEqual(a: *const c_void, b: *const c_void) -> bool;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> *mut c_void;
    fn CFStringGetBytes(
        string: *const c_void,
        range: CFRange,
        encoding: u32,
        loss_byte: u8,
        is_external: bool,
        buffer: *mut u8,
        max_buf: isize,
        used: *mut isize,
    ) -> isize;
    fn CFStringGetLength(string: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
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

#[repr(C)]
struct CFRange {
    location: isize,
    length: isize,
}

const UTF8: u32 = 0x0800_0100;
const AX_OK: i32 = 0;
const AX_CANNOT_COMPLETE: i32 = -25204;
const AX_ATTR_UNSUPPORTED: i32 = -25205;
const AX_API_DISABLED: i32 = -25211;
const AX_NO_VALUE: i32 = -25212;
const PATH_CAP: usize = 4096;

struct Cf(*const c_void);

impl Cf {
    fn from_owned(ptr: *const c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn as_ptr(&self) -> *const c_void {
        self.0
    }

    fn retain(ptr: *const c_void) -> Self {
        // SAFETY: callers supply a live borrowed Core Foundation object.
        Self(unsafe { CFRetain(ptr) })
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

struct Budget {
    deadline: Instant,
    visited: usize,
    utf8: usize,
}

impl Budget {
    fn start() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_nanos(TRAVERSAL_BUDGET_NS),
            visited: 0,
            utf8: 0,
        }
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn remaining_text(&self) -> usize {
        super::MAX_APPROVED_UTF8.saturating_sub(self.utf8)
    }
}

pub fn process_trusted() -> bool {
    // SAFETY: AXIsProcessTrusted is a boolean preflight and does not prompt.
    unsafe { AXIsProcessTrusted() }
}

pub fn process_start_ns(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: proc_pidinfo writes proc_bsdinfo for this pid or fails.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: proc_pidinfo filled the whole proc_bsdinfo.
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid as u32 || info.pbi_start_tvsec == 0 {
        return None;
    }
    Some(
        info.pbi_start_tvsec
            .saturating_mul(1_000_000_000)
            .saturating_add(info.pbi_start_tvusec.saturating_mul(1_000)),
    )
}

fn verify_process_bind(pid: i32, start_ns: u64) -> Result<(), BoundAcquireError> {
    match process_start_ns(pid) {
        Some(actual) if actual == start_ns => Ok(()),
        _ => Err(BoundAcquireError::UncertainAttribution),
    }
}

pub(crate) struct NewWindowEnrollment {
    pid: i32,
    start_ns: u64,
    baseline: Vec<Cf>,
}

impl NewWindowEnrollment {
    pub(crate) fn begin(pid: i32, start_ns: u64) -> Result<Self, BoundAcquireError> {
        let baseline = with_windows(
            pid,
            start_ns,
            super::FIRST_SUPPORTED_BUNDLE,
            |windows, _| {
                Ok(windows
                    .iter()
                    .map(|(_, window)| Cf::retain(*window))
                    .collect())
            },
        )?;
        Ok(Self {
            pid,
            start_ns,
            baseline,
        })
    }

    pub(crate) fn poll(&self) -> Result<Option<(AxTarget, super::LiveAx)>, BoundAcquireError> {
        let selected = with_windows(
            self.pid,
            self.start_ns,
            super::FIRST_SUPPORTED_BUNDLE,
            |windows, budget| {
                let current = standard_windows(&windows, budget)?;
                let baseline: Vec<_> = self
                    .baseline
                    .iter()
                    .map(|window| window.as_ptr() as *mut c_void)
                    .collect();
                Ok(
                    super::selection::new_window(&baseline, &current, same_element)?
                        .map(|window| Cf::retain(window)),
                )
            },
        )?;
        let Some(element) = selected else {
            return Ok(None);
        };
        let mut nonce = [0u8; 16];
        // SAFETY: getentropy initializes the entire writable buffer or fails.
        if unsafe { libc::getentropy(nonce.as_mut_ptr().cast(), nonce.len()) } != 0 {
            return Err(BoundAcquireError::UncertainAttribution);
        }
        let token = format!("ax-session-{:032x}", u128::from_be_bytes(nonce));
        let target = AxTarget {
            bundle_id: super::FIRST_SUPPORTED_BUNDLE.into(),
            process_instance_id: super::format_process_bind(self.pid, self.start_ns),
            window_token: token,
        };
        let window = BoundWindow {
            target: target.clone(),
            element,
        };
        window.validate(&target)?;
        Ok(Some((target, super::LiveAx::bound(window))))
    }
}

pub(super) struct BoundWindow {
    target: AxTarget,
    element: Cf,
}

impl BoundWindow {
    pub(super) fn validate(&self, target: &AxTarget) -> Result<(), BoundAcquireError> {
        self.with_window(target, |_, _, _, _| Ok(()))
    }

    pub(super) fn snapshot(
        &self,
        target: &AxTarget,
        now_ns: u64,
    ) -> Result<Candidate, BoundAcquireError> {
        let window = self.with_window(target, |window, pid, bundle, budget| {
            copy_window(window, pid, bundle, target, budget)
        })?;
        self.validate(target)?;
        super::snapshot(&window, target, now_ns)
    }

    fn with_window<T>(
        &self,
        target: &AxTarget,
        read: impl FnOnce(*mut c_void, i32, &str, &mut Budget) -> Result<T, BoundAcquireError>,
    ) -> Result<T, BoundAcquireError> {
        if target != &self.target {
            return Err(BoundAcquireError::UncertainAttribution);
        }
        let bind = super::parse_process_bind(&target.process_instance_id)
            .ok_or(BoundAcquireError::UncertainAttribution)?;
        with_windows(
            bind.pid,
            bind.start_ns,
            &target.bundle_id,
            |windows, budget| {
                let current = standard_windows(&windows, budget)?;
                let selected = self.element.as_ptr() as *mut c_void;
                super::selection::retained_window(selected, &current, same_element)?;
                read(selected, bind.pid, &target.bundle_id, budget)
            },
        )
    }
}

fn same_element(a: *mut c_void, b: *mut c_void) -> bool {
    // SAFETY: elements are kept alive by their AXWindows array or an owned retain.
    unsafe { CFEqual(a, b) }
}

fn standard_windows(
    windows: &[(Option<String>, *mut c_void)],
    budget: &Budget,
) -> Result<Vec<(*mut c_void, bool)>, BoundAcquireError> {
    windows
        .iter()
        .map(|(_, window)| {
            let role = string_attr(*window, "AXRole", super::MAX_ATTR_UTF8, budget)?;
            let subrole = string_attr(*window, "AXSubrole", super::MAX_ATTR_UTF8, budget)?;
            Ok((
                *window,
                role.as_deref() == Some("AXWindow")
                    && subrole.as_deref() == Some("AXStandardWindow"),
            ))
        })
        .collect()
}

pub fn snapshot(target: &AxTarget, now_ns: u64) -> Result<Candidate, BoundAcquireError> {
    let window = with_bound_window(target, |window, pid, bundle, budget| {
        copy_window(window, pid, bundle, target, budget)
    })?;
    super::snapshot(&window, target, now_ns)
}

fn copy_window(
    window: *mut c_void,
    pid: i32,
    bundle: &str,
    target: &AxTarget,
    budget: &mut Budget,
) -> Result<AxNode, BoundAcquireError> {
    let mut node = copy_element(window, pid, bundle, &target.window_token, 0, budget)?;
    let bind = super::parse_process_bind(&target.process_instance_id)
        .ok_or(BoundAcquireError::UncertainAttribution)?;
    verify_process_bind(pid, bind.start_ns)?;
    node.role = AxRole::Window;
    node.pid = pid;
    node.start_ns = bind.start_ns;
    node.bundle_id = bundle.into();
    node.window_token = target.window_token.clone();
    Ok(node)
}

pub fn validate_target(target: &AxTarget) -> Result<(), BoundAcquireError> {
    with_bound_window(target, |_, _, _, _| Ok(()))
}

fn with_bound_window<T>(
    target: &AxTarget,
    read: impl FnOnce(*mut c_void, i32, &str, &mut Budget) -> Result<T, BoundAcquireError>,
) -> Result<T, BoundAcquireError> {
    if target.window_token.is_empty() || target.bundle_id.is_empty() {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    let bind = super::parse_process_bind(&target.process_instance_id)
        .ok_or(BoundAcquireError::UncertainAttribution)?;
    with_windows(
        bind.pid,
        bind.start_ns,
        &target.bundle_id,
        |windows, budget| {
            let matches: Vec<_> = windows
                .iter()
                .filter(|(token, _)| token.as_deref() == Some(target.window_token.as_str()))
                .map(|(_, window)| *window)
                .collect();
            let window = match matches.as_slice() {
                [window] => *window,
                [] => return Err(BoundAcquireError::TargetMissing),
                _ => return Err(BoundAcquireError::UncertainAttribution),
            };
            read(window, bind.pid, &target.bundle_id, budget)
        },
    )
}

pub fn discover_textedit(pid: i32) -> Result<Value, BoundAcquireError> {
    let start_ns = process_start_ns(pid).ok_or(BoundAcquireError::UncertainAttribution)?;
    with_windows(
        pid,
        start_ns,
        super::FIRST_SUPPORTED_BUNDLE,
        |windows, _| {
            if windows.len() > 32 {
                return Err(BoundAcquireError::Busy);
            }
            let mut counts = std::collections::BTreeMap::new();
            for (token, _) in &windows {
                if let Some(token) = token {
                    *counts.entry(token.clone()).or_insert(0usize) += 1;
                }
            }
            let missing = windows.iter().filter(|(token, _)| token.is_none()).count();
            let duplicate = counts.values().filter(|count| **count > 1).count();
            let unique: Vec<_> = counts
                .into_iter()
                .filter_map(|(token, count)| (count == 1).then_some(token))
                .collect();
            Ok(json!({"pid":pid, "process_start_ns":start_ns.to_string(),
            "window_count":windows.len(), "missing_identifier_count":missing,
            "duplicate_identifier_count":duplicate, "unique_identifiers":unique}))
        },
    )
}

fn with_windows<T>(
    pid: i32,
    start_ns: u64,
    expected_bundle: &str,
    read: impl FnOnce(Vec<(Option<String>, *mut c_void)>, &mut Budget) -> Result<T, BoundAcquireError>,
) -> Result<T, BoundAcquireError> {
    if !process_trusted() {
        return Err(BoundAcquireError::Untrusted);
    }
    verify_process_bind(pid, start_ns)?;
    let bundle = bundle_id_for_pid(pid).ok_or(BoundAcquireError::UncertainAttribution)?;
    if bundle != expected_bundle {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    // SAFETY: AXUIElementCreateApplication returns a +1 AXUIElement or null.
    let app = Cf::from_owned(unsafe { AXUIElementCreateApplication(pid) } as *const c_void)
        .ok_or(BoundAcquireError::TargetMissing)?;
    set_timeout(app.as_ptr() as *mut c_void);
    let mut budget = Budget::start();
    let windows = ax_copy(app.as_ptr() as *mut c_void, "AXWindows", &budget)?
        .ok_or(BoundAcquireError::TargetMissing)?;
    if cf_type(windows.as_ptr()) != array_type() {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    // SAFETY: windows is a CFArray produced by AXWindows.
    let count = unsafe { CFArrayGetCount(windows.as_ptr()) };
    if count < 0 || count > super::MAX_VISITED_NODES as isize {
        return Err(BoundAcquireError::Busy);
    }
    let mut bindings = Vec::new();
    for index in 0..count {
        if budget.expired() {
            return Err(BoundAcquireError::Timeout);
        }
        // SAFETY: index is in range for this AXWindows array.
        let window_ptr = unsafe { CFArrayGetValueAtIndex(windows.as_ptr(), index) as *mut c_void };
        if window_ptr.is_null() {
            continue;
        }
        // SAFETY: AXUIElementGetTypeID returns the constant AX element type id.
        if cf_type(window_ptr) != unsafe { AXUIElementGetTypeID() } {
            return Err(BoundAcquireError::UncertainAttribution);
        }
        set_timeout(window_ptr);
        let mut window_pid = 0i32;
        // SAFETY: pid out-parameter for this element.
        let pid_status = unsafe { AXUIElementGetPid(window_ptr, &mut window_pid) };
        if pid_status == AX_CANNOT_COMPLETE {
            return Err(BoundAcquireError::Timeout);
        }
        if pid_status != AX_OK || window_pid != pid {
            return Err(BoundAcquireError::UncertainAttribution);
        }
        bindings.push((stable_window_token(window_ptr, &budget)?, window_ptr));
    }
    verify_process_bind(pid, start_ns)?;
    if budget.expired() {
        return Err(BoundAcquireError::Timeout);
    }
    let result = read(bindings, &mut budget)?;
    verify_process_bind(pid, start_ns)?;
    if !process_trusted() {
        return Err(BoundAcquireError::Untrusted);
    }
    if budget.expired() {
        return Err(BoundAcquireError::Timeout);
    }
    Ok(result)
}

fn stable_window_token(
    window: *mut c_void,
    budget: &Budget,
) -> Result<Option<String>, BoundAcquireError> {
    match string_attr(window, "AXIdentifier", super::MAX_ATTR_UTF8, budget)? {
        Some(token) if !token.is_empty() => Ok(Some(token)),
        Some(_) | None => Ok(None),
    }
}

fn copy_element(
    element: *mut c_void,
    pid: i32,
    bundle: &str,
    token: &str,
    depth: usize,
    budget: &mut Budget,
) -> Result<AxNode, BoundAcquireError> {
    if budget.expired() {
        return Err(BoundAcquireError::Timeout);
    }
    if budget.visited >= super::MAX_VISITED_NODES {
        return Ok(stub(AxRole::Other, pid, bundle, token, true));
    }
    budget.visited += 1;
    set_timeout(element);
    if depth > super::MAX_DEPTH {
        return Ok(stub(AxRole::Other, pid, bundle, token, false));
    }
    let role_name =
        string_attr(element, "AXRole", super::MAX_ATTR_UTF8, budget)?.unwrap_or_default();
    let role = match role_name.as_str() {
        "AXWindow" => AxRole::Window,
        "AXTextArea" => AxRole::TextArea,
        "AXTextField" => AxRole::TextField,
        "AXStaticText" => AxRole::StaticText,
        "AXSecureTextField" => AxRole::SecureTextField,
        "AXApplication" => AxRole::Application,
        _ => AxRole::Other,
    };
    let subrole = string_attr(element, "AXSubrole", super::MAX_ATTR_UTF8, budget)?;
    let access = super::classify_field_access(role, subrole.as_deref());
    let secure = role == AxRole::SecureTextField || access == super::FieldAccess::Secure;
    let suppress = access == super::FieldAccess::Suppress;
    let mut limit = None;
    let text = if access == super::FieldAccess::Read
        && matches!(
            role,
            AxRole::TextArea | AxRole::TextField | AxRole::StaticText
        ) {
        match string_value(element, "AXValue", budget.remaining_text(), budget)? {
            Converted::Text(value) => {
                budget.utf8 = budget.utf8.saturating_add(value.len());
                Some(value)
            }
            Converted::OverBudget => {
                limit = Some("text_bytes");
                None
            }
            Converted::None => None,
        }
    } else {
        None
    };
    let mut children = Vec::new();
    if !secure
        && !suppress
        && let Some(array) = ax_copy(element, "AXChildren", budget)?
        && cf_type(array.as_ptr()) == array_type()
    {
        // SAFETY: array is a CFArray from AXChildren.
        let count = unsafe { CFArrayGetCount(array.as_ptr()) };
        for index in 0..count {
            if budget.expired() {
                return Err(BoundAcquireError::Timeout);
            }
            if budget.visited >= super::MAX_VISITED_NODES {
                children.push(stub(AxRole::Other, pid, bundle, token, true));
                break;
            }
            // SAFETY: child pointer is borrowed from the AXChildren array.
            let child = unsafe { CFArrayGetValueAtIndex(array.as_ptr(), index) as *mut c_void };
            if child.is_null() {
                continue;
            }
            children.push(copy_element(child, pid, bundle, token, depth + 1, budget)?);
        }
    }
    Ok(AxNode {
        role,
        pid,
        start_ns: 0,
        bundle_id: bundle.into(),
        window_token: token.into(),
        focused: false,
        secure,
        suppress,
        limit,
        text,
        visit_cost_ns: 0,
        children,
    })
}

fn stub(role: AxRole, pid: i32, bundle: &str, token: &str, truncated: bool) -> AxNode {
    AxNode {
        role,
        pid,
        start_ns: 0,
        bundle_id: bundle.into(),
        window_token: token.into(),
        focused: false,
        secure: false,
        suppress: false,
        limit: truncated.then_some("node_count"),
        text: None,
        visit_cost_ns: 0,
        children: Vec::new(),
    }
}

fn set_timeout(element: *mut c_void) {
    // SAFETY: timeout applies to this element before any later AX call.
    unsafe {
        AXUIElementSetMessagingTimeout(element, AX_CALL_TIMEOUT_SEC);
    }
}

fn ax_copy(
    element: *mut c_void,
    name: &str,
    budget: &Budget,
) -> Result<Option<Cf>, BoundAcquireError> {
    if budget.expired() {
        return Err(BoundAcquireError::Timeout);
    }
    set_timeout(element);
    let key = cfstring(name).ok_or(BoundAcquireError::UncertainAttribution)?;
    let mut value = ptr::null();
    // SAFETY: CopyAttributeValue writes a +1 object or leaves value null.
    let status = unsafe { AXUIElementCopyAttributeValue(element, key.as_ptr(), &mut value) };
    copy_result(status, Cf::from_owned(value), budget)
}

fn copy_result(
    status: i32,
    value: Option<Cf>,
    budget: &Budget,
) -> Result<Option<Cf>, BoundAcquireError> {
    if budget.expired() {
        return Err(BoundAcquireError::Timeout);
    }
    match status {
        AX_OK => Ok(value),
        AX_NO_VALUE | AX_ATTR_UNSUPPORTED => Ok(None),
        AX_CANNOT_COMPLETE => Err(BoundAcquireError::Timeout),
        AX_API_DISABLED => Err(BoundAcquireError::Untrusted),
        _ => Err(BoundAcquireError::UncertainAttribution),
    }
}

enum Converted {
    None,
    Text(String),
    OverBudget,
}

fn string_attr(
    element: *mut c_void,
    name: &str,
    remaining: usize,
    budget: &Budget,
) -> Result<Option<String>, BoundAcquireError> {
    match string_value(element, name, remaining, budget)? {
        Converted::Text(text) => Ok(Some(text)),
        Converted::None | Converted::OverBudget => Ok(None),
    }
}

fn string_value(
    element: *mut c_void,
    name: &str,
    remaining: usize,
    budget: &Budget,
) -> Result<Converted, BoundAcquireError> {
    match ax_copy(element, name, budget)? {
        Some(value) => Ok(cfstring_owned(value.as_ptr(), remaining)),
        None => Ok(Converted::None),
    }
}

fn cfstring(name: &str) -> Option<Cf> {
    let c = CString::new(name).ok()?;
    // SAFETY: UTF-8 CString lives for the call; Create returns +1 or null.
    Cf::from_owned(
        unsafe { CFStringCreateWithCString(ptr::null(), c.as_ptr(), UTF8) } as *const c_void,
    )
}

fn cfstring_owned(ptr: *const c_void, remaining: usize) -> Converted {
    if ptr.is_null() || cf_type(ptr) != string_type() {
        return Converted::None;
    }
    // SAFETY: ptr is a live CFString.
    let chars = unsafe { CFStringGetLength(ptr) };
    if chars < 0 {
        return Converted::None;
    }
    if chars == 0 {
        return Converted::Text(String::new());
    }
    // SAFETY: length is the CFString character count.
    let cap = unsafe { CFStringGetMaximumSizeForEncoding(chars, UTF8) };
    if cap <= 0 {
        return Converted::None;
    }
    let Some(n) = super::convert_buffer_len(chars as usize, cap as usize, remaining) else {
        return Converted::OverBudget;
    };
    let mut buf = vec![0u8; n];
    let mut used = 0isize;
    // SAFETY: buffer is a writable UTF-8 destination for this CFString range.
    let converted = unsafe {
        CFStringGetBytes(
            ptr,
            CFRange {
                location: 0,
                length: chars,
            },
            UTF8,
            0,
            false,
            buf.as_mut_ptr(),
            buf.len() as isize,
            &mut used,
        )
    };
    if converted != chars || used < 0 {
        return Converted::None;
    }
    let used = used as usize;
    if used > remaining {
        return Converted::OverBudget;
    }
    match std::str::from_utf8(&buf[..used]) {
        Ok(text) => Converted::Text(text.to_owned()),
        Err(_) => Converted::None,
    }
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
    match cfstring_owned(ident, super::MAX_ATTR_UTF8) {
        Converted::Text(id) => Some(id),
        Converted::None | Converted::OverBudget => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayCreateMutable(
            allocator: *const c_void,
            capacity: isize,
            callbacks: *const c_void,
        ) -> *const c_void;
        fn CFGetRetainCount(value: *const c_void) -> isize;
    }

    #[test]
    fn copied_values_release_on_post_call_timeout_and_error() {
        // A mutable array is a heap object, unlike possibly tagged CF strings.
        // SAFETY: null allocator/callbacks create an owned empty CF array.
        let original =
            Cf::from_owned(unsafe { CFArrayCreateMutable(ptr::null(), 0, ptr::null()) }).unwrap();
        // SAFETY: original remains live throughout this ownership-only test.
        let retain_count = || unsafe { CFGetRetainCount(original.as_ptr()) };
        let baseline = retain_count();
        for (status, expired, expected) in [
            (AX_OK, true, BoundAcquireError::Timeout),
            (AX_CANNOT_COMPLETE, false, BoundAcquireError::Timeout),
            (AX_API_DISABLED, false, BoundAcquireError::Untrusted),
        ] {
            let copied = Cf::retain(original.as_ptr());
            assert_eq!(retain_count(), baseline + 1);
            let mut budget = Budget::start();
            if expired {
                budget.deadline = Instant::now();
            }
            assert_eq!(
                copy_result(status, Some(copied), &budget).err(),
                Some(expected)
            );
            assert_eq!(retain_count(), baseline);
        }
        let result =
            copy_result(AX_OK, Some(Cf::retain(original.as_ptr())), &Budget::start()).unwrap();
        assert_eq!(retain_count(), baseline + 1);
        drop(result);
        assert_eq!(retain_count(), baseline);
    }

    #[test]
    fn ax_equal_compares_elements_and_retains_survive_original_wrapper() {
        let pid = std::process::id() as i32;
        // SAFETY: creating application references does not read any app attributes or text.
        let first = Cf::from_owned(unsafe { AXUIElementCreateApplication(pid) }).unwrap();
        // SAFETY: the same local process supplies an independent AX wrapper.
        let alias = Cf::from_owned(unsafe { AXUIElementCreateApplication(pid) }).unwrap();
        // SAFETY: this creates only an application reference, without messaging that process.
        let other = Cf::from_owned(unsafe { AXUIElementCreateApplication(1) }).unwrap();
        let retained = Cf::retain(first.as_ptr());
        drop(first);
        assert!(same_element(
            retained.as_ptr() as *mut _,
            alias.as_ptr() as *mut _
        ));
        assert!(!same_element(
            retained.as_ptr() as *mut _,
            other.as_ptr() as *mut _
        ));
    }
}
