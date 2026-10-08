//! Bound native-text acquisition. Identity comes from the authorized
//! process/window. Frontmost is not a source of identity.

use serde_json::{Value, json};

use crate::policy::admission::DenyReason;
use crate::policy::document::native_bundle_deny;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::GapReason;
use crate::runtime::{CaptureOutcome, adapter::Candidate};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(test, target_os = "macos"))]
mod selection;
#[cfg(target_os = "macos")]
pub(crate) use macos::NewWindowEnrollment;

pub const FIRST_SUPPORTED_BUNDLE: &str = "com.apple.TextEdit";
pub const MAX_VISITED_NODES: usize = 2_000;
pub const MAX_DEPTH: usize = 24;
pub const MAX_APPROVED_UTF8: usize = 256 * 1024;
#[cfg(any(test, target_os = "macos"))]
pub const MAX_ATTR_UTF8: usize = 4 * 1024;
pub const TRAVERSAL_BUDGET_NS: u64 = 250_000_000;
pub const AX_CALL_TIMEOUT_SEC: f32 = 0.05;
const MAX_OUTSTANDING: u8 = 1;
const TIMEOUT_TRIPS: u8 = 3;
const BREAKER_COOLDOWN: u8 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AxRole {
    Application,
    Window,
    TextArea,
    TextField,
    StaticText,
    SecureTextField,
    Other,
}

#[derive(Clone, Debug)]
pub struct AxNode {
    pub role: AxRole,
    pub pid: i32,
    pub start_ns: u64,
    pub bundle_id: String,
    pub window_token: String,
    pub focused: bool,
    pub secure: bool,
    pub suppress: bool,
    pub limit: Option<&'static str>,
    pub text: Option<String>,
    pub visit_cost_ns: u64,
    pub children: Vec<AxNode>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AxTarget {
    pub bundle_id: String,
    pub process_instance_id: String,
    pub window_token: String,
}

impl AxTarget {
    pub fn from_identity(identity: &SourceIdentity) -> Option<Self> {
        match identity {
            SourceIdentity::Native {
                bundle_id,
                process_instance_id,
                window_token,
            } => Some(Self {
                bundle_id: bundle_id.clone(),
                process_instance_id: process_instance_id.clone(),
                window_token: window_token.clone(),
            }),
            SourceIdentity::Browser { .. }
            | SourceIdentity::Editor { .. }
            | SourceIdentity::Agent { .. } => None,
        }
    }

    pub fn identity(&self) -> SourceIdentity {
        SourceIdentity::Native {
            bundle_id: self.bundle_id.clone(),
            process_instance_id: self.process_instance_id.clone(),
            window_token: self.window_token.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, target_os = "macos"))]
pub(crate) enum FieldAccess {
    Read,
    Suppress,
    Secure,
}

/// AXTextField values are read only when AXSubrole is a non-secure string.
/// Missing or non-string subrole is uncertain and is not read.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn classify_field_access(role: AxRole, subrole: Option<&str>) -> FieldAccess {
    match role {
        AxRole::SecureTextField => FieldAccess::Secure,
        AxRole::TextField => match subrole {
            Some("AXSecureTextField") => FieldAccess::Secure,
            Some(_) => FieldAccess::Read,
            None => FieldAccess::Suppress,
        },
        AxRole::TextArea
        | AxRole::StaticText
        | AxRole::Other
        | AxRole::Window
        | AxRole::Application => match subrole {
            Some("AXSecureTextField") => FieldAccess::Secure,
            Some(_) | None => FieldAccess::Read,
        },
    }
}

/// Size a CFString convert buffer. Refuse when even 1-byte/char ASCII cannot
/// fit. If the UTF-8 worst-case ceiling exceeds remaining but `chars` fits,
/// allocate `remaining + 1` so valid ASCII is not dropped; GetBytes fails
/// closed when the actual encoding does not fit.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn convert_buffer_len(
    chars: usize,
    worst_utf8: usize,
    remaining: usize,
) -> Option<usize> {
    (chars <= remaining).then_some(worst_utf8.min(remaining).saturating_add(1))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProcessBind {
    pub pid: i32,
    pub start_ns: u64,
}

pub(crate) fn parse_process_bind(id: &str) -> Option<ProcessBind> {
    let (pid, start) = id.split_once(':')?;
    let pid = pid.parse().ok()?;
    let start_ns = start.parse().ok()?;
    (pid > 0 && start_ns > 0).then_some(ProcessBind { pid, start_ns })
}

pub(crate) fn format_process_bind(pid: i32, start_ns: u64) -> String {
    format!("{pid}:{start_ns}")
}

pub const TREE_PROCESS_START_NS: u64 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundAcquireError {
    Timeout,
    CircuitOpen,
    Busy,
    TargetMissing,
    UncertainAttribution,
    Untrusted,
    PlatformUnavailable,
    SecureOnly,
    Empty,
    Excluded(DenyReason),
}

impl BoundAcquireError {
    pub fn into_outcome(self) -> CaptureOutcome {
        match self {
            BoundAcquireError::Timeout | BoundAcquireError::CircuitOpen => {
                CaptureOutcome::Gap(GapReason::Timeout)
            }
            BoundAcquireError::Busy => CaptureOutcome::Gap(GapReason::QueueFull),
            BoundAcquireError::TargetMissing
            | BoundAcquireError::Untrusted
            | BoundAcquireError::PlatformUnavailable => {
                CaptureOutcome::Gap(GapReason::AdapterUnavailable)
            }
            BoundAcquireError::UncertainAttribution => {
                CaptureOutcome::Denied(DenyReason::InvalidIdentity)
            }
            BoundAcquireError::Excluded(reason) => CaptureOutcome::Denied(reason),
            BoundAcquireError::SecureOnly | BoundAcquireError::Empty => {
                CaptureOutcome::Gap(GapReason::SamplingGap)
            }
        }
    }
}

enum Source {
    Tree(AxNode),
    #[cfg(target_os = "macos")]
    Macos,
    #[cfg(target_os = "macos")]
    Bound(macos::BoundWindow),
}

pub struct LiveAx {
    source: Source,
    acquires: u64,
    outstanding: u8,
    timeouts: u8,
    breaker: bool,
}

impl LiveAx {
    pub fn tree(root: AxNode) -> Self {
        Self {
            source: Source::Tree(root),
            acquires: 0,
            outstanding: 0,
            timeouts: 0,
            breaker: false,
        }
    }

    #[cfg(target_os = "macos")]
    pub fn macos() -> Self {
        Self {
            source: Source::Macos,
            acquires: 0,
            outstanding: 0,
            timeouts: 0,
            breaker: false,
        }
    }

    #[cfg(target_os = "macos")]
    fn bound(window: macos::BoundWindow) -> Self {
        Self {
            source: Source::Bound(window),
            ..Self::macos()
        }
    }

    pub fn acquire_count(&self) -> u64 {
        self.acquires
    }

    pub fn is_macos(&self) -> bool {
        match self.source {
            Source::Tree(_) => false,
            #[cfg(target_os = "macos")]
            Source::Macos | Source::Bound(_) => true,
        }
    }

    pub fn validate_target(&self, target: &AxTarget) -> Result<(), BoundAcquireError> {
        match &self.source {
            Source::Tree(root) => bound_tree_window(root, target).map(|_| ()),
            #[cfg(target_os = "macos")]
            Source::Macos => macos::validate_target(target),
            #[cfg(target_os = "macos")]
            Source::Bound(window) => window.validate(target),
        }
    }

    pub fn acquire(
        &mut self,
        target: &AxTarget,
        now_ns: u64,
    ) -> Result<Candidate, BoundAcquireError> {
        if self.breaker {
            self.timeouts = self.timeouts.saturating_add(1);
            if self.timeouts < TIMEOUT_TRIPS.saturating_add(BREAKER_COOLDOWN) {
                return Err(BoundAcquireError::CircuitOpen);
            }
            self.breaker = false;
            self.timeouts = 0;
        }
        if self.outstanding >= MAX_OUTSTANDING {
            return Err(BoundAcquireError::Busy);
        }
        if let Some(reason) = native_bundle_deny(&target.bundle_id) {
            return Err(BoundAcquireError::Excluded(reason));
        }
        self.outstanding = 1;
        self.acquires += 1;
        let result = match &self.source {
            Source::Tree(root) => snapshot(root, target, now_ns),
            #[cfg(target_os = "macos")]
            Source::Macos => macos::snapshot(target, now_ns),
            #[cfg(target_os = "macos")]
            Source::Bound(window) => window.snapshot(target, now_ns),
        };
        self.outstanding = 0;
        if matches!(result, Err(BoundAcquireError::Timeout)) {
            self.timeouts = self.timeouts.saturating_add(1);
            if self.timeouts >= TIMEOUT_TRIPS {
                self.breaker = true;
            }
        } else {
            self.timeouts = 0;
            self.breaker = false;
        }
        result
    }

    pub fn edit_bound_text(&mut self, window_token: &str, text: &str) -> bool {
        match &mut self.source {
            Source::Tree(root) => edit_text(root, window_token, text),
            #[cfg(target_os = "macos")]
            Source::Macos | Source::Bound(_) => false,
        }
    }

    pub fn tree_root(&self) -> Option<AxNode> {
        match &self.source {
            Source::Tree(root) => Some(root.clone()),
            #[cfg(target_os = "macos")]
            Source::Macos | Source::Bound(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn replace_tree(&mut self, root: AxNode) {
        self.source = Source::Tree(root);
    }
}

pub fn live_macos_requested() -> bool {
    std::env::var("FATFISH_LIVE_AX").ok().as_deref() == Some("1")
}

#[cfg(target_os = "macos")]
pub fn macos_process_start_ns(pid: i32) -> Option<u64> {
    macos::process_start_ns(pid)
}

/// Explicit metadata discovery for a TextEdit rehearsal. No AXValue/title reads.
pub fn discover_textedit(pid: i32) -> Result<Value, BoundAcquireError> {
    #[cfg(target_os = "macos")]
    {
        macos::discover_textedit(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        Err(BoundAcquireError::PlatformUnavailable)
    }
}

pub fn live_macos_ready() -> bool {
    #[cfg(target_os = "macos")]
    {
        live_macos_requested() && macos::process_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

pub fn macos_ax_status() -> Value {
    #[cfg(target_os = "macos")]
    {
        let trusted = macos::process_trusted();
        json!({
            "macos_ax": if trusted { "trusted" } else { "NOT_RUN" },
            "reason": if trusted { Value::Null } else { json!("accessibility_untrusted") },
            "api": "AXUIElement",
            "first_supported_app": FIRST_SUPPORTED_BUNDLE,
            "operator_gate": live_macos_requested()
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        json!({
            "macos_ax": "NOT_RUN",
            "reason": "host_not_macos",
            "api": "AXUIElement",
            "cfg": "macos",
            "first_supported_app": FIRST_SUPPORTED_BUNDLE,
            "operator_gate": false
        })
    }
}

fn bound_tree_window<'a>(
    root: &'a AxNode,
    target: &AxTarget,
) -> Result<&'a AxNode, BoundAcquireError> {
    if target.window_token.is_empty() || target.bundle_id.is_empty() {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    let bind = parse_process_bind(&target.process_instance_id)
        .ok_or(BoundAcquireError::UncertainAttribution)?;
    let mut matches = Vec::new();
    find_windows(root, bind, &target.window_token, &mut matches);
    let window = match matches.as_slice() {
        [window] => *window,
        [] => return Err(BoundAcquireError::TargetMissing),
        _ => return Err(BoundAcquireError::UncertainAttribution),
    };
    if window.pid != bind.pid
        || window.start_ns != bind.start_ns
        || window.bundle_id != target.bundle_id
        || window.window_token != target.window_token
        || window.bundle_id.is_empty()
        || window.window_token.is_empty()
        || window.start_ns == 0
    {
        return Err(BoundAcquireError::UncertainAttribution);
    }
    Ok(window)
}

fn snapshot(root: &AxNode, target: &AxTarget, now_ns: u64) -> Result<Candidate, BoundAcquireError> {
    let window = bound_tree_window(root, target)?;
    let mut walk = Walk {
        now_ns,
        deadline_ns: now_ns.saturating_add(TRAVERSAL_BUDGET_NS),
        visited: 0,
        utf8: 0,
        limit: None,
        blocks: Vec::new(),
        saw_secure: false,
    };
    walk.visit(window, 0);
    if walk.blocks.is_empty() {
        return Err(if walk.limit == Some("time") {
            BoundAcquireError::Timeout
        } else if walk.saw_secure {
            BoundAcquireError::SecureOnly
        } else {
            BoundAcquireError::Empty
        });
    }
    let limits: &'static [&'static str] = match walk.limit {
        Some("time") => &["time"],
        Some("node_count") => &["node_count"],
        Some("depth") => &["depth"],
        Some("text_bytes") => &["text_bytes"],
        Some(_) => &[],
        None => &[],
    };
    let identity = SourceIdentity::Native {
        bundle_id: window.bundle_id.clone(),
        process_instance_id: format_process_bind(window.pid, window.start_ns),
        window_token: window.window_token.clone(),
    };
    Ok(Candidate::ax_text(identity, payload(&walk.blocks), limits))
}

fn find_windows<'a>(node: &'a AxNode, bind: ProcessBind, token: &str, out: &mut Vec<&'a AxNode>) {
    if node.role == AxRole::Window && node.pid == bind.pid && node.window_token == token {
        out.push(node);
    }
    for child in &node.children {
        find_windows(child, bind, token, out);
    }
}

fn edit_text(node: &mut AxNode, token: &str, text: &str) -> bool {
    if node.role == AxRole::Window && node.window_token == token {
        return set_first_text(node, text);
    }
    node.children
        .iter_mut()
        .any(|child| edit_text(child, token, text))
}

fn set_first_text(node: &mut AxNode, text: &str) -> bool {
    if matches!(
        node.role,
        AxRole::TextArea | AxRole::TextField | AxRole::StaticText
    ) && !node.secure
    {
        node.text = Some(text.to_owned());
        return true;
    }
    node.children
        .iter_mut()
        .any(|child| set_first_text(child, text))
}

struct Walk {
    now_ns: u64,
    deadline_ns: u64,
    visited: usize,
    utf8: usize,
    limit: Option<&'static str>,
    blocks: Vec<(&'static str, String)>,
    saw_secure: bool,
}

impl Walk {
    fn visit(&mut self, node: &AxNode, depth: usize) {
        if self.limit.is_some() {
            return;
        }
        self.now_ns = self.now_ns.saturating_add(node.visit_cost_ns.max(1));
        if self.now_ns >= self.deadline_ns {
            self.limit = Some("time");
            return;
        }
        self.visited += 1;
        if self.visited > MAX_VISITED_NODES {
            self.limit = Some("node_count");
            return;
        }
        if depth > MAX_DEPTH {
            self.limit = Some("depth");
            return;
        }
        if let Some(limit) = node.limit {
            self.limit = Some(limit);
            return;
        }
        if node.suppress {
            return;
        }
        if node.secure || node.role == AxRole::SecureTextField {
            self.saw_secure = true;
            return;
        }
        if let Some(text) = node.text.as_deref().filter(|text| !text.is_empty())
            && matches!(
                node.role,
                AxRole::TextArea | AxRole::TextField | AxRole::StaticText
            )
        {
            let next = self.utf8.saturating_add(text.len());
            if next > MAX_APPROVED_UTF8 {
                self.limit = Some("text_bytes");
                return;
            }
            self.utf8 = next;
            self.blocks.push((role_label(node.role), text.to_owned()));
        }
        for child in &node.children {
            self.visit(child, depth.saturating_add(1));
        }
    }
}

fn role_label(role: AxRole) -> &'static str {
    match role {
        AxRole::TextArea | AxRole::TextField => "draft",
        AxRole::Application
        | AxRole::Window
        | AxRole::StaticText
        | AxRole::SecureTextField
        | AxRole::Other => "unknown",
    }
}

fn payload(blocks: &[(&'static str, String)]) -> Vec<u8> {
    let blocks: Vec<Value> = blocks
        .iter()
        .enumerate()
        .map(|(index, (role, text))| {
            json!({
                "block_id": format!("b{index}"),
                "order": index,
                "role": role,
                "text": text,
                "visibility": "window_text"
            })
        })
        .collect();
    serde_json::to_vec(&json!({
        "schema_version": 1,
        "encoding": "UTF-8",
        "stage": "approved_projection",
        "offset_unit": "utf8_bytes",
        "blocks": blocks
    }))
    .expect("approved ax text")
}

pub fn app_tree(pid: i32, bundle: &str, windows: Vec<(String, bool, AxNode)>) -> AxNode {
    AxNode {
        role: AxRole::Application,
        pid,
        start_ns: TREE_PROCESS_START_NS,
        bundle_id: bundle.into(),
        window_token: "app".into(),
        focused: false,
        secure: false,
        suppress: false,
        limit: None,
        text: None,
        visit_cost_ns: 1_000_000,
        children: windows
            .into_iter()
            .map(|(token, focused, body)| AxNode {
                role: AxRole::Window,
                pid,
                start_ns: TREE_PROCESS_START_NS,
                bundle_id: bundle.into(),
                window_token: token,
                focused,
                secure: false,
                suppress: false,
                limit: None,
                text: None,
                visit_cost_ns: 1_000_000,
                children: vec![body],
            })
            .collect(),
    }
}

pub fn text_area(text: &str) -> AxNode {
    AxNode {
        role: AxRole::TextArea,
        pid: 0,
        start_ns: 0,
        bundle_id: String::new(),
        window_token: String::new(),
        focused: false,
        secure: false,
        suppress: false,
        limit: None,
        text: Some(text.into()),
        visit_cost_ns: 1_000_000,
        children: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::identity::SourceIdentity;

    const PID: i32 = 4242;
    const TOKEN: &str = "w1";

    fn target() -> AxTarget {
        AxTarget {
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            process_instance_id: format_process_bind(PID, TREE_PROCESS_START_NS),
            window_token: TOKEN.into(),
        }
    }

    fn notes(canary: &str, front: &str) -> AxNode {
        app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![
                (TOKEN.into(), false, text_area(canary)),
                ("w2".into(), true, text_area(front)),
            ],
        )
    }

    fn text_of(candidate: &Candidate) -> String {
        let value: Value = serde_json::from_slice(candidate.bytes()).unwrap();
        value["blocks"][0]["text"].as_str().unwrap().into()
    }

    #[test]
    fn bound_window_is_not_frontmost() {
        let tree = notes("bound-canary", "frontmost-forbidden");
        assert!(!tree.children[0].focused);
        assert!(tree.children[1].focused);
        let mut ax = LiveAx::tree(tree);
        let got = ax.acquire(&target(), 0).unwrap();
        assert_eq!(text_of(&got), "bound-canary");
        match &got.identity {
            SourceIdentity::Native { window_token, .. } => assert_eq!(window_token, TOKEN),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn browser_and_terminal_never_walk() {
        let mut ax = LiveAx::tree(notes("secret", "x"));
        before_walk_excluded(&mut ax, "com.google.Chrome", DenyReason::AdapterRouting);
        before_walk_excluded(&mut ax, "com.apple.Safari", DenyReason::AdapterRouting);
        before_walk_excluded(&mut ax, "com.apple.Terminal", DenyReason::HardExcluded);
        assert_eq!(ax.acquire_count(), 0);
    }

    fn before_walk_excluded(ax: &mut LiveAx, bundle: &str, reason: DenyReason) {
        let mut target = target();
        target.bundle_id = bundle.into();
        let before = ax.acquire_count();
        assert_eq!(
            ax.acquire(&target, 0).err(),
            Some(BoundAcquireError::Excluded(reason))
        );
        assert_eq!(ax.acquire_count(), before);
    }

    #[test]
    fn duplicate_tokens_are_uncertain() {
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![
                (TOKEN.into(), false, text_area("a")),
                (TOKEN.into(), true, text_area("b")),
            ],
        );
        let mut ax = LiveAx::tree(root);
        assert_eq!(
            ax.acquire(&target(), 0).err(),
            Some(BoundAcquireError::UncertainAttribution)
        );
    }

    #[test]
    fn missing_window_is_a_gap() {
        let mut ax = LiveAx::tree(notes("a", "b"));
        let mut target = target();
        target.window_token = "missing".into();
        assert_eq!(
            ax.acquire(&target, 0).err(),
            Some(BoundAcquireError::TargetMissing)
        );
    }

    #[test]
    fn secure_subtree_is_not_read() {
        let mut secure = text_area("password-value");
        secure.role = AxRole::SecureTextField;
        secure.secure = true;
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), true, secure)],
        );
        let mut ax = LiveAx::tree(root);
        assert_eq!(
            ax.acquire(&target(), 0).err(),
            Some(BoundAcquireError::SecureOnly)
        );
    }

    #[test]
    fn time_budget_trips_then_opens_a_breaker() {
        let mut heavy = text_area("slow");
        heavy.visit_cost_ns = TRAVERSAL_BUDGET_NS;
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), false, heavy)],
        );
        let mut ax = LiveAx::tree(root);
        for _ in 0..TIMEOUT_TRIPS {
            assert_eq!(
                ax.acquire(&target(), 0).err(),
                Some(BoundAcquireError::Timeout)
            );
        }
        assert_eq!(
            ax.acquire(&target(), 0).err(),
            Some(BoundAcquireError::CircuitOpen)
        );
        assert_eq!(
            ax.acquire(&target(), 0).err(),
            Some(BoundAcquireError::Timeout)
        );
    }

    #[test]
    fn empty_window_token_is_uncertain() {
        let mut ax = LiveAx::tree(notes("a", "b"));
        let mut target = target();
        target.window_token.clear();
        assert_eq!(
            ax.acquire(&target, 0).err(),
            Some(BoundAcquireError::UncertainAttribution)
        );
    }

    #[test]
    fn depth_limit_truncates() {
        let mut node = text_area("leaf");
        for _ in 0..=MAX_DEPTH {
            node = AxNode {
                role: AxRole::Other,
                pid: PID,
                start_ns: TREE_PROCESS_START_NS,
                bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
                window_token: TOKEN.into(),
                focused: false,
                secure: false,
                suppress: false,
                limit: None,
                text: None,
                visit_cost_ns: 1,
                children: vec![node],
            };
        }
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), false, node)],
        );
        let mut ax = LiveAx::tree(root);
        let got = ax.acquire(&target(), 0);
        assert!(matches!(got, Err(BoundAcquireError::Empty) | Ok(_)));
        if let Ok(candidate) = got {
            assert_eq!(candidate.limits_reached, &["depth"] as &[&str]);
        }
    }

    fn field(role: AxRole, text: &str, suppress: bool, children: Vec<AxNode>) -> AxNode {
        AxNode {
            role,
            pid: PID,
            start_ns: TREE_PROCESS_START_NS,
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            window_token: TOKEN.into(),
            focused: false,
            secure: false,
            suppress,
            limit: None,
            text: Some(text.into()),
            visit_cost_ns: 1,
            children,
        }
    }

    #[test]
    fn text_field_missing_subrole_is_not_read() {
        assert_eq!(
            classify_field_access(AxRole::TextField, None),
            FieldAccess::Suppress
        );
        assert_eq!(
            classify_field_access(AxRole::TextField, Some("AXSecureTextField")),
            FieldAccess::Secure
        );
        assert_eq!(
            classify_field_access(AxRole::TextField, Some("AXSearchField")),
            FieldAccess::Read
        );
        assert_eq!(
            classify_field_access(AxRole::TextArea, None),
            FieldAccess::Read
        );
        assert_eq!(
            classify_field_access(AxRole::StaticText, None),
            FieldAccess::Read
        );
    }

    #[test]
    fn suppressed_text_field_does_not_read_descendant_static_text() {
        let leak = field(AxRole::StaticText, "secret-child-value", false, Vec::new());
        let suppressed = field(AxRole::TextField, "parent-value", true, vec![leak]);
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), false, suppressed)],
        );
        let mut ax = LiveAx::tree(root);
        assert_eq!(
            ax.acquire(&target(), 0).err(),
            Some(BoundAcquireError::Empty)
        );

        let leak = field(AxRole::StaticText, "secret-child-value", false, Vec::new());
        let open = field(AxRole::TextField, "parent-value", false, vec![leak]);
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), false, open)],
        );
        let mut ax = LiveAx::tree(root);
        let got = ax.acquire(&target(), 0).unwrap();
        let value: Value = serde_json::from_slice(got.bytes()).unwrap();
        let texts: Vec<&str> = value["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect();
        assert!(texts.contains(&"secret-child-value"));
        assert!(texts.contains(&"parent-value"));
    }

    #[test]
    fn convert_budget_rejects_before_alloc() {
        let sixteen_mib: usize = 16 * 1024 * 1024;
        let utf8_worst = sixteen_mib.saturating_mul(3);
        assert!(convert_buffer_len(sixteen_mib, utf8_worst, MAX_APPROVED_UTF8).is_none());
        assert!(
            convert_buffer_len(
                MAX_APPROVED_UTF8 + 1,
                MAX_APPROVED_UTF8 + 1,
                MAX_APPROVED_UTF8
            )
            .is_none()
        );
        assert_eq!(
            convert_buffer_len(MAX_APPROVED_UTF8, MAX_APPROVED_UTF8, MAX_APPROVED_UTF8),
            Some(MAX_APPROVED_UTF8 + 1)
        );
        assert_eq!(convert_buffer_len(16, 16, 32), Some(17));
        assert_eq!(convert_buffer_len(100, 300, 200), Some(201));
        assert!(convert_buffer_len(1, 3, 0).is_none());
        assert!(convert_buffer_len(MAX_ATTR_UTF8 + 1, MAX_ATTR_UTF8 + 1, MAX_ATTR_UTF8).is_none());
    }

    #[test]
    fn node_limit_stub_marks_truncated() {
        let kept = field(AxRole::TextArea, "kept-before-limit", false, Vec::new());
        let stub = AxNode {
            role: AxRole::Other,
            pid: PID,
            start_ns: TREE_PROCESS_START_NS,
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            window_token: TOKEN.into(),
            focused: false,
            secure: false,
            suppress: false,
            limit: Some("node_count"),
            text: None,
            visit_cost_ns: 1,
            children: Vec::new(),
        };
        let body = AxNode {
            role: AxRole::Other,
            pid: PID,
            start_ns: TREE_PROCESS_START_NS,
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            window_token: TOKEN.into(),
            focused: false,
            secure: false,
            suppress: false,
            limit: None,
            text: None,
            visit_cost_ns: 1,
            children: vec![kept, stub],
        };
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), false, body)],
        );
        let mut ax = LiveAx::tree(root);
        let got = ax.acquire(&target(), 0).unwrap();
        assert_eq!(got.limits_reached, &["node_count"] as &[&str]);
        assert_eq!(text_of(&got), "kept-before-limit");
    }

    #[test]
    fn process_bind_rejects_pid_only_reuse_and_missing_start() {
        assert_eq!(
            parse_process_bind(&PID.to_string()),
            None,
            "pid-only bind is unavailable"
        );
        assert_eq!(parse_process_bind("0:1"), None);
        assert_eq!(parse_process_bind("4242:0"), None);
        assert_eq!(
            parse_process_bind("4242:1"),
            Some(ProcessBind {
                pid: 4242,
                start_ns: 1
            })
        );

        let mut ax = LiveAx::tree(notes("bound-canary", "front"));
        assert!(ax.acquire(&target(), 0).is_ok());

        let mut reused = notes("other-document", "front");
        reused.start_ns = 9_999;
        for child in &mut reused.children {
            child.start_ns = 9_999;
        }
        let mut ax = LiveAx::tree(reused);
        assert_eq!(
            ax.acquire(&target(), 0).err(),
            Some(BoundAcquireError::UncertainAttribution)
        );

        let mut pid_only = target();
        pid_only.process_instance_id = PID.to_string();
        assert_eq!(
            ax.acquire(&pid_only, 0).err(),
            Some(BoundAcquireError::UncertainAttribution)
        );
    }

    #[test]
    fn byte_budget_limit_is_truncated() {
        let kept = field(AxRole::TextArea, "kept-before-bytes", false, Vec::new());
        let stub = AxNode {
            role: AxRole::Other,
            pid: PID,
            start_ns: TREE_PROCESS_START_NS,
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            window_token: TOKEN.into(),
            focused: false,
            secure: false,
            suppress: false,
            limit: Some("text_bytes"),
            text: None,
            visit_cost_ns: 1,
            children: Vec::new(),
        };
        let body = AxNode {
            role: AxRole::Other,
            pid: PID,
            start_ns: TREE_PROCESS_START_NS,
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            window_token: TOKEN.into(),
            focused: false,
            secure: false,
            suppress: false,
            limit: None,
            text: None,
            visit_cost_ns: 1,
            children: vec![kept, stub],
        };
        let root = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![(TOKEN.into(), false, body)],
        );
        let mut ax = LiveAx::tree(root);
        let got = ax.acquire(&target(), 0).unwrap();
        assert_eq!(got.limits_reached, &["text_bytes"] as &[&str]);
        assert_eq!(text_of(&got), "kept-before-bytes");
    }

    #[test]
    fn linux_host_marks_macos_ax_not_run() {
        let status = macos_ax_status();
        assert_eq!(status["api"], "AXUIElement");
        assert_eq!(status["first_supported_app"], FIRST_SUPPORTED_BUNDLE);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(status["macos_ax"], "NOT_RUN");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_ax_api_is_linked() {
        let _ = macos::process_trusted();
        assert_eq!(macos_ax_status()["api"], "AXUIElement");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_live_textedit_reads_bound_window() {
        let status = macos_ax_status();
        assert_eq!(status["api"], "AXUIElement");
        assert_eq!(status["first_supported_app"], FIRST_SUPPORTED_BUNDLE);
        if status["operator_gate"] != true {
            assert!(
                status["macos_ax"] == "NOT_RUN" || status["macos_ax"] == "trusted",
                "{status}"
            );
            return;
        }
        assert_eq!(status["macos_ax"], "trusted");
        let pid = std::env::var("FATFISH_LIVE_AX_PID").expect("live pid");
        let start = std::env::var("FATFISH_LIVE_AX_START").ok().or_else(|| {
            pid.parse()
                .ok()
                .and_then(macos::process_start_ns)
                .map(|start| start.to_string())
        });
        let target = AxTarget {
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            process_instance_id: format!("{}:{}", pid, start.expect("live process start")),
            window_token: std::env::var("FATFISH_LIVE_AX_WINDOW").expect("live window"),
        };
        let mut ax = LiveAx::macos();
        match ax.acquire(&target, 0) {
            Ok(_) | Err(BoundAcquireError::Empty) | Err(BoundAcquireError::SecureOnly) => {
                assert_eq!(ax.acquire_count(), 1);
            }
            Err(error) => panic!("did not acquire bound TextEdit window: {error:?}"),
        }
    }
}
