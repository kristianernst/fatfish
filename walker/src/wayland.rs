//! Wayland image capture detection (`org.freedesktop.portal.Screenshot` /
//! `ext-image-copy-capture-v1`). Never triggers an unsolicited interactive desktop
//! portal dialog; degrades cleanly to unavailable so AX text is still returned.

use std::path::PathBuf;

use zbus::Connection;
use zbus::proxy::CacheProperties;

/// Non-invasive Wayland image capture status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureStatus {
    /// `org.freedesktop.portal.Desktop` owns the bus name, but calling
    /// `org.freedesktop.portal.Screenshot` would pop an interactive user dialog.
    PortalInteractiveOnly,
    /// No silent `ext-image-copy-capture-v1` capture path is bound.
    Unavailable,
}

impl CaptureStatus {
    pub fn modality_image(self) -> &'static str {
        match self {
            Self::PortalInteractiveOnly | Self::Unavailable => "unavailable",
        }
    }
}

/// Checks Wayland session/portal availability without opening any interactive dialog.
pub async fn probe_image_capture(session_addr: &str) -> CaptureStatus {
    if !wayland_socket_exists() {
        return CaptureStatus::Unavailable;
    }
    if has_desktop_portal(session_addr).await {
        return CaptureStatus::PortalInteractiveOnly;
    }
    CaptureStatus::Unavailable
}

async fn has_desktop_portal(session_addr: &str) -> bool {
    let Ok(builder) = zbus::connection::Builder::address(session_addr) else {
        return false;
    };
    let Ok(conn) = builder
        .method_timeout(std::time::Duration::from_secs(2))
        .build()
        .await
    else {
        return false;
    };
    name_has_owner(&conn, "org.freedesktop.portal.Desktop").await
}

async fn name_has_owner(conn: &Connection, bus_name: &str) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::builder(conn)
        .cache_properties(CacheProperties::No)
        .build()
        .await
    else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(bus_name) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

fn wayland_socket_exists() -> bool {
    let Ok(display) = std::env::var("WAYLAND_DISPLAY") else {
        return false;
    };
    if display.is_empty() {
        return false;
    }
    let path = PathBuf::from(&display);
    if path.is_absolute() {
        return path.exists();
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir| PathBuf::from(dir).join(display))
        .is_some_and(|p| p.exists())
}
