//! One focused window's AT-SPI tree, as the Mac probe's JSON nodes.
//! Password text is never read. A window with no tree, or any terminal
//! role, is title-only. Text under a terminal role is never read.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use async_executor::LocalExecutor;
use atspi::proxy::accessible::AccessibleProxy;
use atspi::proxy::bus::{BusProxy, StatusProxy};
use atspi::proxy::component::ComponentProxy;
use atspi::proxy::document::DocumentProxy;
use atspi::proxy::hyperlink::HyperlinkProxy;
use atspi::proxy::text::TextProxy;
use atspi::{CoordType, Interface, ObjectRefOwned, Role, State, StateSet};
use fatfish_walker::image::MaskRect;
use futures_lite::future::{or, zip};
use serde::Serialize;
use zbus::Connection;
use zbus::proxy::CacheProperties;

use crate::rules::{self, last_chars};
use crate::x11::Focus;

const MAX_NODES: usize = 20_000;
const BATCH: usize = 32;
const DISCOVER_BATCH: usize = 8;
const DISCOVERY_DEADLINE: Duration = Duration::from_secs(5);
const MAX_CHARS: i32 = 1_000_000;
const NULL_PATH: &str = "/org/a11y/atspi/null";

pub struct Tree {
    pub app: String,
    pub nodes: Vec<Node>,
    pub frame_rect: Option<MaskRect>,
    pub password_rects: Vec<MaskRect>,
    pub password_mask_failed: bool,
    pub title_only: bool,
}

#[derive(Serialize)]
pub struct Node {
    pub depth: usize,
    pub role: &'static str,
    #[serde(skip_serializing_if = "empty_str")]
    pub subrole: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "skip_false")]
    pub selected: bool,
    #[serde(skip_serializing_if = "skip_false")]
    pub focused: bool,
}

fn empty_str(value: &&str) -> bool {
    value.is_empty()
}

fn skip_false(value: &bool) -> bool {
    !*value
}

/// The a11y bus and its applications. Fails when accessibility is off.
async fn registry(session_addr: &str) -> Result<(Connection, Vec<ObjectRefOwned>), String> {
    let session = connect(session_addr).await?;
    let status = StatusProxy::builder(&session)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|e| e.to_string())?;
    if !status.is_enabled().await.unwrap_or(false) {
        return Err(rules::A11Y.into());
    }
    let bus = BusProxy::builder(&session)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|_| rules::A11Y.to_string())?;
    let addr = bus
        .get_address()
        .await
        .map_err(|_| rules::A11Y.to_string())?;
    if !rules::unix_only(&addr) {
        return Err(rules::BUS_REFUSED.into());
    }
    let a11y = connect(&addr).await?;
    let root = proxy(
        &a11y,
        "org.a11y.atspi.Registry",
        "/org/a11y/atspi/accessible/root",
    )
    .await?;
    let apps = root.get_children().await.map_err(|e| e.to_string())?;
    Ok((a11y, apps))
}

pub async fn tree(session_addr: &str, focus: &Focus, with_image: bool) -> Result<Tree, String> {
    let (a11y, apps) = registry(session_addr).await?;
    let deadline = Instant::now() + DISCOVERY_DEADLINE;
    let Some(found) = with_deadline(deadline, discover_tree(&a11y, &apps, focus, deadline)).await
    else {
        return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
    };
    match found? {
        Some((dest, path, frame)) => {
            Ok(read_app(&a11y, dest, path, &frame, focus, with_image).await)
        }
        None => Ok(title_only(focus)),
    }
}

async fn discover_tree<'a>(
    a11y: &Connection,
    apps: &'a [ObjectRefOwned],
    focus: &Focus,
    deadline: Instant,
) -> Result<Option<(&'a str, &'a str, Frame)>, String> {
    let dbus = if focus.pid != 0 {
        dbus_proxy(a11y).await
    } else {
        None
    };
    let mut others = Vec::new();
    for app in apps {
        if Instant::now() >= deadline {
            return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
        }
        let Some(dest) = app.name_as_str() else {
            continue;
        };
        let path = app.path_as_str();
        if path.is_empty() || path == NULL_PATH {
            continue;
        }
        if focus.pid == 0 || process_id(dbus.as_ref(), dest).await != Some(focus.pid) {
            others.push((dest, path));
            continue;
        }
        let owned = |frame: &Frame| frame.active || titled(frame, focus);
        if let Some(frame) = find_frame(a11y, dest, path, deadline, &owned).await {
            return Ok(Some((dest, path, frame)));
        }
        if Instant::now() >= deadline {
            return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
        }
    }
    // A sandboxed app's bus pid is not its window's pid. Its frame must be
    // active and carry the focused window's title, or nothing is read.
    // Scan concurrently in bus-ordered batches and take the first match in bus order.
    let sandboxed = |frame: &Frame| frame.active && titled(frame, focus);
    for batch in others.chunks(DISCOVER_BATCH) {
        if Instant::now() >= deadline {
            return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
        }
        let frames = scan_batch(a11y, batch, deadline, &sandboxed).await;
        if Instant::now() >= deadline {
            return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
        }
        for (&(dest, path), frame) in batch.iter().zip(frames) {
            if let Some(frame) = frame {
                return Ok(Some((dest, path, frame)));
            }
        }
    }
    Ok(None)
}

/// Wayland has no focus API, so the one frame on the a11y bus whose state
/// is active is the window in front. None or several: nothing is read.
pub async fn active(session_addr: &str, with_image: bool) -> Result<(Focus, Tree), String> {
    let (a11y, apps) = registry(session_addr).await?;
    let deadline = Instant::now() + DISCOVERY_DEADLINE;
    let candidates: Vec<(&str, &str)> = apps
        .iter()
        .filter_map(|app| {
            let dest = app.name_as_str()?;
            let path = app.path_as_str();
            (!path.is_empty() && path != NULL_PATH).then_some((dest, path))
        })
        .collect();
    let Some(found) = with_deadline(deadline, discover_active(&a11y, &candidates, deadline)).await
    else {
        return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
    };
    let Some((dest, path, frame)) = found? else {
        return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
    };
    let dbus = dbus_proxy(&a11y).await;
    let app = match proxy(&a11y, dest, path).await {
        Ok(node) => node.name().await.unwrap_or_default(),
        Err(_) => String::new(),
    };
    let focus = Focus {
        xid: 0,
        pid: process_id(dbus.as_ref(), dest).await.unwrap_or(0),
        title: frame.name.clone(),
        instance: String::new(),
        class: app.clone(),
        gtk_id: app,
        kde: String::new(),
    };
    let tree = read_app(&a11y, dest, path, &frame, &focus, with_image).await;
    Ok((focus, tree))
}

async fn discover_active<'a>(
    a11y: &Connection,
    candidates: &[(&'a str, &'a str)],
    deadline: Instant,
) -> Result<Option<(&'a str, &'a str, Frame)>, String> {
    let mut found: Option<(&'a str, &'a str, Frame)> = None;
    let is_active = |frame: &Frame| frame.active;
    for batch in candidates.chunks(DISCOVER_BATCH) {
        if Instant::now() >= deadline {
            return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
        }
        let frames = scan_batch(a11y, batch, deadline, &is_active).await;
        if Instant::now() >= deadline {
            return Err(fatfish_walker::NO_WINDOW_ACCESSIBILITY.into());
        }
        for (&(dest, path), frame) in batch.iter().zip(frames) {
            let Some(frame) = frame else {
                continue;
            };
            if found.is_some() {
                return Err("More than one window says it is in front. Nothing was read.".into());
            }
            found = Some((dest, path, frame));
        }
    }
    Ok(found)
}

async fn scan_batch(
    conn: &Connection,
    batch: &[(&str, &str)],
    deadline: Instant,
    accept: &(impl Fn(&Frame) -> bool),
) -> Vec<Option<Frame>> {
    let ex = LocalExecutor::new();
    let tasks: Vec<_> = batch
        .iter()
        .map(|&(dest, path)| ex.spawn(find_frame(conn, dest, path, deadline, accept)))
        .collect();
    ex.run(async {
        let mut out = Vec::with_capacity(tasks.len());
        for task in tasks {
            out.push(task.await);
        }
        out
    })
    .await
}

fn titled(frame: &Frame, focus: &Focus) -> bool {
    !focus.title.is_empty() && frame.name == focus.title
}

struct Frame {
    path: String,
    active: bool,
    name: String,
}

struct Job {
    dest: String,
    path: String,
    depth: usize,
    in_nav: bool,
}

async fn connect(addr: &str) -> Result<Connection, String> {
    zbus::connection::Builder::address(addr)
        .map_err(|e| e.to_string())?
        .method_timeout(std::time::Duration::from_secs(3))
        .build()
        .await
        .map_err(|e| e.to_string())
}

async fn proxy<'a>(
    conn: &'a Connection,
    dest: &'a str,
    path: &'a str,
) -> Result<AccessibleProxy<'a>, String> {
    AccessibleProxy::builder(conn)
        .destination(dest)
        .map_err(|e| e.to_string())?
        .path(path)
        .map_err(|e| e.to_string())?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|e| e.to_string())
}

async fn dbus_proxy(conn: &Connection) -> Option<zbus::fdo::DBusProxy<'static>> {
    zbus::fdo::DBusProxy::builder(conn)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()
}

async fn process_id(dbus: Option<&zbus::fdo::DBusProxy<'_>>, dest: &str) -> Option<u32> {
    let dbus = dbus?;
    let name = zbus::names::BusName::try_from(dest).ok()?;
    dbus.get_connection_unix_process_id(name).await.ok()
}

/// The app's first frame that `accept` takes, an active one first.
async fn find_frame(
    conn: &Connection,
    dest: &str,
    path: &str,
    deadline: Instant,
    accept: &(impl Fn(&Frame) -> bool),
) -> Option<Frame> {
    let mut queue = vec![(path.to_string(), 0usize)];
    let mut next = 0;
    let mut first = None;
    while next < queue.len() && next < 400 {
        if Instant::now() >= deadline {
            return None;
        }
        let (path, depth) = queue[next].clone();
        next += 1;
        let Ok(node) = proxy(conn, dest, &path).await else {
            continue;
        };
        let ((role, state), children) = if depth < 8 {
            let ((role, state), children) =
                zip(zip(node.get_role(), node.get_state()), node.get_children()).await;
            ((role, state), children.ok())
        } else {
            let (role, state) = zip(node.get_role(), node.get_state()).await;
            ((role, state), None)
        };
        let role = role.unwrap_or(Role::Invalid);
        let state = state.unwrap_or_else(|_| StateSet::empty());
        if matches!(role, Role::Frame | Role::Window | Role::Dialog) {
            let frame = Frame {
                path: path.clone(),
                active: state.contains(State::Active),
                name: node.name().await.unwrap_or_default(),
            };
            if accept(&frame) {
                if frame.active {
                    return Some(frame);
                }
                if first.is_none() {
                    first = Some(frame);
                }
            }
        }
        let Some(children) = children else {
            continue;
        };
        for child in children {
            let child_path = child.path_as_str();
            let same_app = child.name_as_str().is_none_or(|name| name == dest);
            if !child_path.is_empty() && child_path != NULL_PATH && same_app {
                queue.push((child_path.to_string(), depth + 1));
            }
        }
    }
    first
}

struct DeadlineState {
    fired: bool,
    cancelled: bool,
    waker: Option<Waker>,
}

struct Deadline {
    at: Instant,
    shared: Option<Arc<(Mutex<DeadlineState>, Condvar)>>,
}

impl Deadline {
    fn new(at: Instant) -> Self {
        Self { at, shared: None }
    }
}

impl Future for Deadline {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if Instant::now() >= self.at {
            return Poll::Ready(());
        }
        if let Some(shared) = &self.shared {
            let mut guard = shared.0.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.fired || Instant::now() >= self.at {
                return Poll::Ready(());
            }
            guard.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let shared = Arc::new((
            Mutex::new(DeadlineState {
                fired: false,
                cancelled: false,
                waker: Some(cx.waker().clone()),
            }),
            Condvar::new(),
        ));
        let bg = Arc::clone(&shared);
        let at = self.at;
        if std::thread::Builder::new()
            .name("walker-deadline".into())
            .spawn(move || {
                let (lock, cvar) = &*bg;
                let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !guard.cancelled {
                    let now = Instant::now();
                    if now >= at {
                        guard.fired = true;
                        if let Some(waker) = guard.waker.take() {
                            drop(guard);
                            waker.wake();
                        }
                        return;
                    }
                    let (next, _) = cvar
                        .wait_timeout(guard, at.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner);
                    guard = next;
                }
            })
            .is_err()
        {
            return Poll::Ready(());
        }
        self.shared = Some(shared);
        Poll::Pending
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        if let Some(shared) = &self.shared {
            let (lock, cvar) = &**shared;
            let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
            guard.cancelled = true;
            guard.waker = None;
            cvar.notify_one();
        }
    }
}

async fn with_deadline<T>(deadline: Instant, fut: impl Future<Output = T>) -> Option<T> {
    or(async { Some(fut.await) }, async {
        Deadline::new(deadline).await;
        None
    })
    .await
}

async fn read_app(
    conn: &Connection,
    dest: &str,
    app_path: &str,
    frame: &Frame,
    focus: &Focus,
    with_image: bool,
) -> Tree {
    let app = match proxy(conn, dest, app_path).await {
        Ok(node) => node.name().await.unwrap_or_default(),
        Err(_) => String::new(),
    };
    let root = Job {
        dest: dest.to_string(),
        path: frame.path.clone(),
        depth: 0,
        in_nav: false,
    };
    let frame_rect = if with_image {
        component_extents(conn, dest, &frame.path).await
    } else {
        None
    };
    let Some(mut walked) = walk(conn, root, with_image).await else {
        return title_only(focus);
    };
    if walked.nodes.is_empty() {
        return title_only(focus);
    }
    if walked.nodes[0].title.is_empty() {
        walked.nodes[0].title = if frame.name.is_empty() {
            focus.title.clone()
        } else {
            frame.name.clone()
        };
    }
    Tree {
        app,
        nodes: walked.nodes,
        frame_rect,
        password_rects: walked.password_rects,
        password_mask_failed: walked.password_mask_failed,
        title_only: false,
    }
}

struct Walked {
    nodes: Vec<Node>,
    password_rects: Vec<MaskRect>,
    password_mask_failed: bool,
}

/// A queued node and where it goes: its parent's record and its place
/// among that parent's children.
struct Slot {
    job: Job,
    parent: Option<(usize, usize)>,
}

/// Depth-first walk that reads up to `BATCH` queued nodes at once, then
/// rebuilds document order from the parent links. `None` when a terminal
/// role was met: the window is title-only.
async fn walk(conn: &Connection, root: Job, with_image: bool) -> Option<Walked> {
    let mut read: Vec<(Option<Node>, Vec<Option<usize>>)> = Vec::new();
    let mut password_rects = Vec::new();
    let mut password_mask_failed = false;
    let mut stack = vec![Slot {
        job: root,
        parent: None,
    }];
    while !stack.is_empty() && read.len() < MAX_NODES {
        let take = stack.len().min(BATCH).min(MAX_NODES - read.len());
        // The stack's top, the next nodes in document order, is its end.
        let batch = stack.split_off(stack.len() - take);
        let results = {
            let ex = LocalExecutor::new();
            let tasks: Vec<_> = batch
                .iter()
                .map(|slot| ex.spawn(read_node(conn, &slot.job, with_image)))
                .collect();
            ex.run(async {
                let mut out = Vec::with_capacity(tasks.len());
                for task in tasks {
                    out.push(task.await);
                }
                out
            })
            .await
        };
        for (slot, result) in batch.into_iter().zip(results) {
            let (node, children) = match result {
                None => {
                    if with_image {
                        password_mask_failed = true;
                    }
                    continue;
                }
                Some(Read::Failed) => {
                    password_mask_failed = true;
                    continue;
                }
                Some(Read::Terminal) => return None,
                Some(Read::Node(node, children, extra_mask, children_failed)) => {
                    if with_image && children_failed {
                        password_mask_failed = true;
                    }
                    if let Some(mask) = extra_mask {
                        match mask {
                            Some(rect) => password_rects.push(rect),
                            None => password_mask_failed = true,
                        }
                    }
                    (node, children)
                }
                Some(Read::Secret(node, rect)) => {
                    match rect {
                        Some(rect) => password_rects.push(rect),
                        None => password_mask_failed = true,
                    }
                    (node, Vec::new())
                }
            };
            let index = read.len();
            if let Some((parent, place)) = slot.parent {
                read[parent].1[place] = Some(index);
            }
            read.push((Some(node), vec![None; children.len()]));
            for (place, job) in children.into_iter().enumerate().rev() {
                stack.push(Slot {
                    job,
                    parent: Some((index, place)),
                });
            }
        }
    }
    // Fail closed if MAX_NODES truncated the tree while capturing an image, since
    // unvisited subtrees could still contain password fields.
    if with_image && !stack.is_empty() {
        password_mask_failed = true;
    }
    for index in 0..read.len() {
        let text_children = read[index].1.iter().flatten().any(|&child| {
            read[child]
                .0
                .as_ref()
                .is_some_and(|n| n.role == "AXStaticText")
        });
        if let Some(node) = read[index].0.as_mut() {
            node.value = rules::embedded(&node.value, text_children);
        }
    }
    let mut nodes = Vec::with_capacity(read.len());
    let mut order = if read.is_empty() { vec![] } else { vec![0] };
    while let Some(index) = order.pop() {
        let (node, children) = &mut read[index];
        nodes.extend(node.take());
        order.extend(children.iter().rev().flatten());
    }
    Some(Walked {
        nodes,
        password_rects,
        password_mask_failed,
    })
}

enum Read {
    Terminal,
    Failed,
    Node(Node, Vec<Job>, Option<Option<MaskRect>>, bool),
    Secret(Node, Option<MaskRect>),
}

async fn read_node(conn: &Connection, job: &Job, with_image: bool) -> Option<Read> {
    let Ok(node) = proxy(conn, &job.dest, &job.path).await else {
        return if with_image { Some(Read::Failed) } else { None };
    };
    // Calls in one zip go out together, so a node costs three round trips.
    // Name and text wait until the node is known not to be a secret.
    let ((role, state), (attrs, list)) = zip(
        zip(node.get_role(), node.get_state()),
        zip(node.get_attributes(), node.get_children()),
    )
    .await;
    if with_image && (role.is_err() || attrs.is_err()) {
        return Some(Read::Failed);
    }
    let role = role.unwrap_or(Role::Invalid);
    let state = state.unwrap_or_else(|_| StateSet::empty());
    let attrs = attrs.unwrap_or_default();
    let mapped = rules::map_node(role, &attrs, state, job.in_nav);
    // Scrollback lives on the terminal role and under it. Stop before GetText.
    if mapped.terminal {
        return Some(Read::Terminal);
    }
    if mapped.secret {
        let node = blank(job.depth, mapped.role, mapped.subrole);
        if with_image {
            let rect = component_extents(conn, &job.dest, &job.path).await;
            return Some(Read::Secret(node, rect));
        }
        return Some(Read::Node(node, Vec::new(), None, false));
    }
    let ((title, description), ifaces) =
        zip(zip(node.name(), node.description()), node.get_interfaces()).await;
    let check_text_fail_closed = with_image && matches!(role, Role::Text | Role::Entry);
    if check_text_fail_closed && ifaces.is_err() {
        return Some(Read::Failed);
    }
    let mut title = title.unwrap_or_default();
    let mut description = description.unwrap_or_default();
    let ifaces = ifaces.ok();
    let has = |iface| ifaces.as_ref().is_some_and(|set| set.contains(iface));
    let text = async {
        if mapped.read_text && has(Interface::Text) {
            text_of(conn, &job.dest, &job.path, check_text_fail_closed).await
        } else {
            (String::new(), false, false)
        }
    };
    let link = async {
        if mapped.role == "AXLink" || has(Interface::Hyperlink) {
            uri(conn, &job.dest, &job.path).await
        } else if has(Interface::Document) {
            doc_url(conn, &job.dest, &job.path).await
        } else {
            String::new()
        }
    };
    let ((mut value, hidden, text_failed), mut url) = zip(text, link).await;
    if text_failed {
        return Some(Read::Failed);
    }
    let extra_mask = if with_image && hidden {
        Some(component_extents(conn, &job.dest, &job.path).await)
    } else {
        None
    };
    if value.is_empty() && mapped.value_from_name {
        value.clone_from(&title);
    }
    // The lens reads a link or heading from its title when it has no static child.
    if title.is_empty() && !value.is_empty() && matches!(mapped.role, "AXLink" | "AXHeading") {
        title.clone_from(&value);
    }
    // GTK 4.14 does not export Hyperlink. A link whose description is an
    // http(s) URL names its target that way.
    if url.is_empty()
        && mapped.role == "AXLink"
        && let Some(target) = rules::http_url(&description)
    {
        url = target;
        description.clear();
    }
    let node = Node {
        depth: job.depth,
        role: mapped.role,
        subrole: mapped.subrole,
        title,
        description,
        value,
        url,
        selected: state.contains(State::Selected),
        focused: state.contains(State::Focused),
    };
    let Ok(list) = list else {
        return Some(Read::Node(node, Vec::new(), extra_mask, true));
    };
    let in_nav = job.in_nav || mapped.subrole == "AXLandmarkNavigation";
    let mut children = Vec::new();
    for child in list {
        let path = child.path_as_str();
        if path.is_empty() || path == NULL_PATH {
            continue;
        }
        children.push(Job {
            dest: child.name_as_str().unwrap_or(&job.dest).to_string(),
            path: path.to_string(),
            depth: job.depth + 1,
            in_nav,
        });
    }
    Some(Read::Node(node, children, extra_mask, false))
}

fn blank(depth: usize, role: &'static str, subrole: &'static str) -> Node {
    Node {
        depth,
        role,
        subrole,
        title: String::new(),
        description: String::new(),
        value: String::new(),
        url: String::new(),
        selected: false,
        focused: false,
    }
}

async fn text_of(
    conn: &Connection,
    dest: &str,
    path: &str,
    detect_hidden: bool,
) -> (String, bool, bool) {
    let Ok(text) = text_proxy(conn, dest, path).await else {
        return (String::new(), false, detect_hidden);
    };
    // End offset -1 is the end of the string. A positive end offset reads a
    // hidden entry; -1 does not, so password text stays on the other side.
    let value = match text.get_text(0, -1).await {
        Ok(value) => last_chars(&value, MAX_CHARS as usize).to_string(),
        Err(_) if detect_hidden => return (String::new(), false, true),
        Err(_) => String::new(),
    };
    let hidden = if detect_hidden && value.is_empty() {
        match text.character_count().await {
            Ok(count) => count > 0,
            Err(_) => return (String::new(), false, true),
        }
    } else {
        false
    };
    (value, hidden, false)
}

async fn text_proxy<'a>(
    conn: &'a Connection,
    dest: &'a str,
    path: &'a str,
) -> Result<TextProxy<'a>, ()> {
    TextProxy::builder(conn)
        .destination(dest)
        .map_err(|_| ())?
        .path(path)
        .map_err(|_| ())?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|_| ())
}

async fn uri(conn: &Connection, dest: &str, path: &str) -> String {
    let Ok(link) = HyperlinkProxy::builder(conn)
        .destination(dest)
        .and_then(|builder| builder.path(path))
    else {
        return String::new();
    };
    let Ok(link) = link.cache_properties(CacheProperties::No).build().await else {
        return String::new();
    };
    link.get_uri(0).await.unwrap_or_default()
}

async fn doc_url(conn: &Connection, dest: &str, path: &str) -> String {
    let Ok(doc) = DocumentProxy::builder(conn)
        .destination(dest)
        .and_then(|builder| builder.path(path))
    else {
        return String::new();
    };
    let Ok(doc) = doc.cache_properties(CacheProperties::No).build().await else {
        return String::new();
    };
    doc.get_attribute_value("DocURL").await.unwrap_or_default()
}

/// Screen-space bounding box of a secret/password field. Never reads its text or value.
async fn component_extents(conn: &Connection, dest: &str, path: &str) -> Option<MaskRect> {
    let component = ComponentProxy::builder(conn)
        .destination(dest)
        .ok()?
        .path(path)
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;
    let (x, y, width, height) = component.get_extents(CoordType::Screen).await.ok()?;
    (width > 0 && height > 0).then_some(MaskRect {
        x,
        y,
        width,
        height,
    })
}

fn title_only(focus: &Focus) -> Tree {
    Tree {
        app: String::new(),
        nodes: vec![Node {
            depth: 0,
            role: "AXWindow",
            subrole: "",
            title: focus.title.clone(),
            description: String::new(),
            value: String::new(),
            url: String::new(),
            selected: false,
            focused: true,
        }],
        frame_rect: None,
        password_rects: Vec::new(),
        password_mask_failed: false,
        title_only: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_deadline_returns_ready_value_before_expiry() {
        let deadline = Instant::now() + Duration::from_secs(5);
        let out = zbus::block_on(with_deadline(deadline, async { 42u32 }));
        assert_eq!(out, Some(42));
    }

    #[test]
    fn with_deadline_expires_pending_future() {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(50);
        let out: Option<u32> = zbus::block_on(with_deadline(deadline, std::future::pending()));
        assert_eq!(out, None);
        assert!(start.elapsed() >= Duration::from_millis(45));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
