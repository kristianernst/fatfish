//! Local inspector. One badge + one line; requested stays visible until poll.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use super::{
    A11yDemo, AboutDemo, AccountDemo, AirplaneDemo, AppearanceDemo, ArchiveDemo, BackupDemo,
    BluetoothDemo, ClearRecentDemo, ClipboardDemo, ContactDemo, ContrastDemo, CrashDemo,
    DeniedDemo, DeviceBusyDemo, DiagnosticsDemo, DiagnosticsReportDemo, DiskDemo, DisplayDemo,
    ExportDemo, ExportDoneDemo, ExportFailedDemo, ExtDisplayDemo, FailedDemo, FeedbackDemo,
    FocusAssistDemo, FontSizeDemo, ForgetDeviceDemo, Glance, HeadphonesDemo, HelpDemo, HistoryDemo,
    HotspotDemo, InputLanguageDemo, JournalDemo, LanguageDemo, LocaleDemo, LockedDemo,
    LowMemoryDemo, MeteredDemo, MicDemo, MigrateDemo, MoveDemo, NightLightDemo, NotifyDemo,
    OfflineKind, OrientationDemo, PauseAllDemo, PendingDemo, PowerSaveDemo, PrinterDemo,
    PrivacyDemo, QuitDemo, RateDemo, ReconnectDemo, RemoveEnrollDemo, RenameDemo,
    ResetSettingsDemo, ResumeAllDemo, ScaleDemo, ScreenSharingDemo, SearchDemo, ShareDemo,
    ShortcutsDemo, SignOutDemo, SourceGoneDemo, StopAllDemo, SuspendDemo, SyncDemo, ThermalDemo,
    TimezoneDemo, UpdateDemo, UpdateInstallDemo, View, VpnDemo, WelcomeDemo, WhatsNewDemo,
    WipeDemo,
};

const CSS: &str = "
:root{--bg:#0c0d10;--plate:rgba(20,21,26,.92);--ink:#f2f3f5;--muted:#9aa0ab;--ok:#5dcea4;--warn:#e6b35c;--danger:#ff7a7a;--primary:#7aa2ff;--on-primary:#0c0d10;--input:rgb(255 255 255 / 8%);--border:rgb(255 255 255 / 8%)}
*{box-sizing:border-box}
html,body{margin:0;min-height:100%;background:var(--bg);color:var(--ink);font:15px/22px ui-sans-serif,system-ui,sans-serif}
body{display:flex;flex-direction:column;align-items:center;justify-content:center}
.plate{width:380px;margin:48px 16px;padding:24px 24px 20px;background:var(--plate);border:1px solid var(--border);border-radius:16px}
.head{display:flex;justify-content:space-between;gap:12px;align-items:flex-start}
h1{margin:0;font:600 18px/24px inherit;letter-spacing:-.02em}
.chip{display:inline-flex;align-items:center;gap:6px;border-radius:999px;padding:4px 10px;font:600 11px/16px inherit;white-space:nowrap}
.chip i{width:6px;height:6px;border-radius:50%;background:currentColor}
.chip.muted{background:var(--input);color:var(--muted)}
.chip.ok{background:color-mix(in srgb,var(--ok) 15%,transparent);color:var(--ok)}
.chip.warn{background:color-mix(in srgb,var(--warn) 15%,transparent);color:var(--warn)}
.chip.danger{background:color-mix(in srgb,var(--danger) 15%,transparent);color:var(--danger)}
.line{margin:12px 0 0;color:var(--muted);font:13px/20px inherit}
.source{display:flex;align-items:center;gap:12px;margin:20px 0 0;font:600 13px/18px inherit}
.source small{display:block;margin-top:2px;font:400 11px/16px inherit;color:var(--muted)}
.source .st{margin-left:auto;font:600 11px/16px inherit;color:var(--warn)}
.source .st.done{color:var(--muted)}
.note{width:26px;height:26px;border-radius:6px;background:#f7d154;box-shadow:inset 0 5px 0 #f2c94c,inset 0 7px 0 #e8b83a;flex:none}
.actions{display:flex;flex-wrap:wrap;gap:8px;margin:24px 0 0}
form{margin:0}
button{border:0;border-radius:999px;height:36px;padding:0 16px;font:600 12px/16px inherit}
button.primary{background:var(--primary);color:var(--on-primary)}
button.quiet{background:var(--input);color:var(--ink)}
button.danger{background:var(--danger);color:var(--on-primary)}
button.warn{background:color-mix(in srgb,var(--warn) 22%,transparent);color:var(--warn)}
button:disabled{opacity:.45}
.demo{margin:16px -24px -20px;padding:10px 24px 12px;border-top:1px solid var(--border)}
.demo summary{color:rgb(154 160 171 / 70%);font:11px/16px inherit;cursor:pointer}
.demo .row{display:flex;flex-wrap:wrap;gap:8px 12px;margin-top:8px}
.demo button,.demo .row form button{height:auto;padding:0;background:none;color:var(--muted);font:11px/16px inherit}
.fail{margin:12px 0 0;color:var(--warn);font:13px/20px inherit}
.hit{margin:16px 24px 0}
.hit .meta{color:var(--muted);font:12px/18px inherit}
.hit pre{margin:6px 0 0;font:13px/20px ui-monospace,Menlo,monospace;white-space:pre-wrap}
.glance{margin:16px 0 0;padding:0;list-style:none}
.glance li{display:flex;align-items:center;gap:12px;padding:8px 0}
.glance .who{flex:1;min-width:0}
.glance .who b{display:block;font:600 13px/18px inherit}
.glance .who small{display:block;font:400 11px/16px inherit;color:var(--muted)}
.glance .when{font:11px/16px inherit;color:var(--muted)}
.chrome{width:16px;height:16px;border-radius:50%;background:conic-gradient(#ea4335 0 33%,#fbbc05 33% 50%,#34a853 50% 83%,#4285f4 83% 100%);flex:none;position:relative}
.chrome:after{content:\"\";position:absolute;inset:4px;border-radius:50%;background:#4285f4;box-shadow:0 0 0 1.5px #fff}
.kv{display:flex;justify-content:space-between;gap:12px;margin:14px 0 0;font:13px/20px inherit}
.kv .k{color:var(--muted)}
.tag{margin-left:6px;color:var(--muted);font:11px/16px inherit}
.entry{margin:20px 0 0}
.entry .meta{display:flex;align-items:center;gap:8px;color:var(--muted);font:12px/18px inherit}
.entry h2{margin:10px 0 0;font:600 14px/20px inherit}
.entry p{margin:8px 0 0;color:var(--muted);font:13px/20px inherit}
.src{display:flex;align-items:center;gap:12px;margin:16px 0 0;font:600 13px/18px inherit}
.src.dim{opacity:.6}
.src small{display:block;margin-top:2px;font:400 11px/16px inherit;color:var(--muted)}
.empty{margin:20px 0 0;padding:28px 16px;border:1px dashed var(--border);border-radius:11px;color:var(--muted);font:12px/18px inherit;text-align:center}
.pref{display:flex;align-items:center;justify-content:space-between;gap:12px;margin:16px 0 0}
.pref b{display:block;font:600 13px/18px inherit}
.pref small{display:block;font:400 11px/16px inherit;color:var(--muted)}
.sw{width:40px;height:24px;border-radius:999px;background:var(--input);padding:0;position:relative}
.sw.on{background:var(--primary)}
.sw i{position:absolute;top:2px;left:2px;width:20px;height:20px;border-radius:50%;background:var(--muted)}
.sw.on i{left:18px;background:var(--on-primary)}
.pulse{display:inline-block;width:6px;height:6px;margin:20px 0 0;border-radius:50%;background:var(--primary);animation:pulse 1.2s ease-in-out infinite}
@keyframes pulse{0%,100%{opacity:1}50%{opacity:.35}}
.strip{display:flex;align-items:center;gap:10px;margin:20px 0 0;font:600 12px/16px inherit}
.strip .when{margin-left:auto;color:var(--muted);font:12px/16px inherit}
.toast{width:380px;margin:0 16px 12px;padding:12px 16px;background:var(--plate);border:1px solid var(--border);border-radius:14px;display:flex;align-items:flex-start;gap:10px}
.toast p{margin:0;flex:1;color:var(--muted);font:12px/18px inherit}
.toast button{height:auto;padding:0;background:none;color:var(--ink);font:600 11px/16px inherit}
.keys{display:flex;align-items:center;justify-content:space-between;gap:12px;margin:14px 0 0;font:600 13px/18px inherit}
kbd{display:inline-flex;min-width:1.5rem;justify-content:center;border:1px solid var(--border);background:var(--input);border-radius:6px;padding:2px 6px;font:600 11px/16px ui-monospace,Menlo,monospace}
.box{display:flex;align-items:center;height:36px;margin:16px 0 0;padding:0 16px;border-radius:999px;background:var(--input);font:12px/16px inherit}
.box .ph{color:var(--muted)}
.field{width:100%;height:40px;margin:16px 0 0;padding:0 12px;border:1px solid var(--border);border-radius:12px;background:var(--input);color:var(--ink);font:13px/20px inherit;outline:none}
.field:disabled{opacity:.7}
.bar{height:6px;margin:16px 0 0;border-radius:999px;background:var(--input);overflow:hidden}
.bar i{display:block;height:100%;width:62%;border-radius:999px;background:var(--primary)}
.report{margin:16px 0 0;padding:10px 12px;border-radius:12px;background:var(--input);font:11px/16px ui-monospace,Menlo,monospace;white-space:pre-wrap}
";

const NOTES: &str = "<span class=note aria-hidden=true></span>";

#[derive(Clone, Copy)]
enum Tone {
    Ok,
    Warn,
    Danger,
    Muted,
}

pub fn render(view: &View<'_>) -> String {
    let (title, badge, tone, line) = plate(view);
    let enrolled = matches!(view.permitted, "Notes" | "TextEdit window");
    let source = match view.permitted {
        "TextEdit window" => "TextEdit window",
        _ => "Notes",
    };
    let mut page = String::from(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>fatfish</title><style>",
    );
    page.push_str(CSS);
    page.push_str("</style></head><body>");
    if view.demo_fail
        || view.happening == "Pause failed"
        || (matches!(screen(view), Screen::Failed) && view.live_capture())
    {
        page.push_str("<div class=toast role=alert><span class=\"chip danger\"><i></i>Error</span><p>Capture may still be live.</p>");
        page.push_str(
            "<form method=post action=/dismiss><button type=submit>Dismiss</button></form></div>",
        );
    }
    page.push_str("<div class=plate>");
    page.push_str("<div class=head><h1 id=title>");
    page.push_str(title);
    page.push_str("</h1>");
    chip(&mut page, tone, badge);
    page.push_str("</div><p class=line>");
    page.push_str(&esc(line));
    page.push_str("</p>");
    facts(view, &mut page);
    body(view, enrolled, source, &mut page);
    actions(view, enrolled, &mut page);
    demo(view, enrolled, &mut page);
    if let Some(failure) = view.failure {
        page.push_str("<p class=fail id=failure>");
        page.push_str(&esc(failure));
        page.push_str("</p>");
    }
    page.push_str("</div>");
    if matches!(screen(view), Screen::Session) {
        for hit in view.hits {
            page.push_str("<div class=hit><div class=meta>");
            page.push_str(&esc(&hit.source));
            page.push_str(" · ");
            page.push_str(&esc(&hit.wall_start));
            page.push_str(" – ");
            page.push_str(&esc(&hit.wall_end));
            page.push_str("</div><pre>");
            page.push_str(&esc(hit.text.as_str()));
            page.push_str("</pre></div>");
        }
    }
    if view.stop_completed {
        page.push_str("<p hidden id=stop-completed>Stop completed</p>");
    }
    page.push_str("</body></html>");
    page
}

#[derive(Clone, Copy)]
enum Screen {
    Home,
    Context,
    Storage,
    Stopped,
    Session,
    Journal,
    Forget,
    Sources,
    Offline,
    Settings,
    About,
    Help,
    Quit,
    Update,
    Shortcuts,
    Welcome,
    Account,
    Privacy,
    Restart,
    Search,
    Sync,
    Export,
    Cache,
    Notify,
    Interrupted,
    Unenroll,
    Battery,
    Releases,
    Diagnostics,
    Backup,
    History,
    Contact,
    Disk,
    Rate,
    Migrate,
    A11y,
    Failed,
    Pending,
    WhatsNew,
    Feedback,
    Reconnect,
    Crash,
    SignOut,
    Login,
    Mic,
    Suspend,
    Wipe,
    Quiet,
    Display,
    Thermal,
    Rename,
    ExportDone,
    Permission,
    UpdateInstall,
    Share,
    Archive,
    Locked,
    SourceGone,
    DiagnosticsReport,
    Move,
    Timezone,
    ExportFailed,
    Clipboard,
    ResetSettings,
    Language,
    Metered,
    DeviceBusy,
    ClearRecent,
    Appearance,
    Vpn,
    FocusAssist,
    ForgetDevice,
    Locale,
    LowMemory,
    Sharing,
    RemoveEnroll,
    Scale,
    Bluetooth,
    ExtDisplay,
    PauseAll,
    Orientation,
    Printer,
    Hotspot,
    ResumeAll,
    NightLight,
    InputLanguage,
    PowerSave,
    StopAll,
    FontSize,
    Headphones,
    Airplane,
    Contrast,
}

fn screen(view: &View<'_>) -> Screen {
    if view.happening == "Blocked" {
        return Screen::Session;
    }
    if view.glance == Glance::Quit {
        return Screen::Quit;
    }
    if view.glance == Glance::Restart {
        return Screen::Restart;
    }
    if view.glance == Glance::Cache {
        return Screen::Cache;
    }
    if view.glance == Glance::Unenroll {
        return Screen::Unenroll;
    }
    if view.glance == Glance::Battery {
        return Screen::Battery;
    }
    if view.glance == Glance::Failed {
        return Screen::Failed;
    }
    if view.glance == Glance::Interrupted && !view.live_capture() && !view.closed {
        return Screen::Interrupted;
    }
    if view.glance == Glance::Backup {
        return Screen::Backup;
    }
    if view.glance == Glance::Disk {
        return Screen::Disk;
    }
    if view.glance == Glance::Reconnect {
        return Screen::Reconnect;
    }
    if view.glance == Glance::Crash {
        return Screen::Crash;
    }
    if view.glance == Glance::SignOut {
        return Screen::SignOut;
    }
    if view.glance == Glance::Mic {
        return Screen::Mic;
    }
    if view.glance == Glance::Suspend {
        return Screen::Suspend;
    }
    if view.glance == Glance::Wipe {
        return Screen::Wipe;
    }
    if view.glance == Glance::Display {
        return Screen::Display;
    }
    if view.glance == Glance::Rename {
        return Screen::Rename;
    }
    if view.glance == Glance::Permission {
        return Screen::Permission;
    }
    if view.glance == Glance::Archive {
        return Screen::Archive;
    }
    if view.glance == Glance::Locked {
        return Screen::Locked;
    }
    if view.glance == Glance::SourceGone {
        return Screen::SourceGone;
    }
    if view.glance == Glance::Move {
        return Screen::Move;
    }
    if view.glance == Glance::Timezone {
        return Screen::Timezone;
    }
    if view.glance == Glance::ResetSettings {
        return Screen::ResetSettings;
    }
    if view.glance == Glance::Language {
        return Screen::Language;
    }
    if view.glance == Glance::ClearRecent {
        return Screen::ClearRecent;
    }
    if view.glance == Glance::Appearance {
        return Screen::Appearance;
    }
    if view.glance == Glance::ForgetDevice {
        return Screen::ForgetDevice;
    }
    if view.glance == Glance::Locale {
        return Screen::Locale;
    }
    if view.glance == Glance::RemoveEnroll {
        return Screen::RemoveEnroll;
    }
    if view.glance == Glance::Scale {
        return Screen::Scale;
    }
    if view.glance == Glance::PauseAll {
        return Screen::PauseAll;
    }
    if view.glance == Glance::Orientation {
        return Screen::Orientation;
    }
    if view.glance == Glance::ResumeAll {
        return Screen::ResumeAll;
    }
    if view.glance == Glance::InputLanguage {
        return Screen::InputLanguage;
    }
    if view.glance == Glance::StopAll {
        return Screen::StopAll;
    }
    if view.glance == Glance::FontSize {
        return Screen::FontSize;
    }
    if view.glance == Glance::Contrast {
        return Screen::Contrast;
    }
    if view.closed || view.live_capture() {
        return Screen::Session;
    }
    match view.glance {
        Glance::Forget => Screen::Forget,
        Glance::Offline => Screen::Offline,
        Glance::Context => Screen::Context,
        Glance::Storage => Screen::Storage,
        Glance::Journal => Screen::Journal,
        Glance::Sources => Screen::Sources,
        Glance::Settings => Screen::Settings,
        Glance::About => Screen::About,
        Glance::Help => Screen::Help,
        Glance::Quit => Screen::Quit,
        Glance::Update => Screen::Update,
        Glance::Shortcuts => Screen::Shortcuts,
        Glance::Welcome => Screen::Welcome,
        Glance::Account => Screen::Account,
        Glance::Privacy => Screen::Privacy,
        Glance::Restart => Screen::Restart,
        Glance::Search => Screen::Search,
        Glance::Sync => Screen::Sync,
        Glance::Export => Screen::Export,
        Glance::Cache => Screen::Cache,
        Glance::Notify => Screen::Notify,
        Glance::Interrupted => Screen::Interrupted,
        Glance::Unenroll => Screen::Unenroll,
        Glance::Battery => Screen::Battery,
        Glance::Releases => Screen::Releases,
        Glance::Diagnostics => Screen::Diagnostics,
        Glance::Backup => Screen::Backup,
        Glance::History => Screen::History,
        Glance::Contact => Screen::Contact,
        Glance::Disk => Screen::Disk,
        Glance::Rate => Screen::Rate,
        Glance::Migrate => Screen::Migrate,
        Glance::A11y => Screen::A11y,
        Glance::Failed => Screen::Failed,
        Glance::Pending => Screen::Pending,
        Glance::WhatsNew => Screen::WhatsNew,
        Glance::Feedback => Screen::Feedback,
        Glance::Reconnect => Screen::Reconnect,
        Glance::Crash => Screen::Crash,
        Glance::SignOut => Screen::SignOut,
        Glance::Login => Screen::Login,
        Glance::Mic => Screen::Mic,
        Glance::Suspend => Screen::Suspend,
        Glance::Wipe => Screen::Wipe,
        Glance::Quiet => Screen::Quiet,
        Glance::Display => Screen::Display,
        Glance::Thermal => Screen::Thermal,
        Glance::Rename => Screen::Rename,
        Glance::ExportDone => Screen::ExportDone,
        Glance::Permission => Screen::Permission,
        Glance::UpdateInstall => Screen::UpdateInstall,
        Glance::Share => Screen::Share,
        Glance::Archive => Screen::Archive,
        Glance::Locked => Screen::Locked,
        Glance::SourceGone => Screen::SourceGone,
        Glance::DiagnosticsReport => Screen::DiagnosticsReport,
        Glance::Move => Screen::Move,
        Glance::Timezone => Screen::Timezone,
        Glance::ExportFailed => Screen::ExportFailed,
        Glance::Clipboard => Screen::Clipboard,
        Glance::ResetSettings => Screen::ResetSettings,
        Glance::Language => Screen::Language,
        Glance::Metered => Screen::Metered,
        Glance::DeviceBusy => Screen::DeviceBusy,
        Glance::ClearRecent => Screen::ClearRecent,
        Glance::Appearance => Screen::Appearance,
        Glance::Vpn => Screen::Vpn,
        Glance::FocusAssist => Screen::FocusAssist,
        Glance::ForgetDevice => Screen::ForgetDevice,
        Glance::Locale => Screen::Locale,
        Glance::LowMemory => Screen::LowMemory,
        Glance::ScreenSharing => Screen::Sharing,
        Glance::RemoveEnroll => Screen::RemoveEnroll,
        Glance::Scale => Screen::Scale,
        Glance::Bluetooth => Screen::Bluetooth,
        Glance::ExtDisplay => Screen::ExtDisplay,
        Glance::PauseAll => Screen::PauseAll,
        Glance::Orientation => Screen::Orientation,
        Glance::Printer => Screen::Printer,
        Glance::Hotspot => Screen::Hotspot,
        Glance::ResumeAll => Screen::ResumeAll,
        Glance::NightLight => Screen::NightLight,
        Glance::InputLanguage => Screen::InputLanguage,
        Glance::PowerSave => Screen::PowerSave,
        Glance::StopAll => Screen::StopAll,
        Glance::FontSize => Screen::FontSize,
        Glance::Headphones => Screen::Headphones,
        Glance::Airplane => Screen::Airplane,
        Glance::Contrast => Screen::Contrast,
        Glance::Stopped if view.permitted == "revoked" => Screen::Stopped,
        Glance::Home if view.happening == "Idle" || view.permitted == "revoked" => Screen::Home,
        Glance::Home | Glance::Session | Glance::Stopped => Screen::Session,
    }
}

fn plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match screen(view) {
        Screen::Home => {
            let enrolled = matches!(view.permitted, "Notes" | "TextEdit window");
            if enrolled {
                (
                    "Owner",
                    "Ready",
                    Tone::Ok,
                    "Sources enrolled. Start when you are ready.",
                )
            } else {
                (
                    "Owner",
                    "Idle",
                    Tone::Muted,
                    if view.journal_available {
                        "No session. Enroll sources to begin."
                    } else {
                        "journal unavailable"
                    },
                )
            }
        }
        Screen::Context => (
            "Recent context",
            "Local",
            Tone::Muted,
            if !view.hits.is_empty() || !view.inspected {
                "Last captures from this Mac."
            } else {
                "Nothing captured yet on this Mac."
            },
        ),
        Screen::Storage => (
            "Storage",
            "On this Mac",
            Tone::Muted,
            "Journal on disk. Limits apply on this Mac.",
        ),
        Screen::Stopped => {
            if view.forgotten {
                (
                    "Session ended",
                    "Cleared",
                    Tone::Muted,
                    "Journal data cleared.",
                )
            } else {
                (
                    "Session ended",
                    "Stopped",
                    Tone::Muted,
                    "Revoked. Capture stopped. Journal remains until Forget.",
                )
            }
        }
        Screen::Journal => journal_plate(view),
        Screen::Forget => forget_plate(view),
        Screen::Sources => {
            if matches!(view.permitted, "Notes" | "TextEdit window") {
                (
                    "Sources",
                    "Enrolled",
                    Tone::Ok,
                    "Notes is live. Chrome is design-only until granted.",
                )
            } else {
                ("Sources", "None", Tone::Muted, "No sources enrolled yet.")
            }
        }
        Screen::Offline => offline_plate(view),
        Screen::Settings => settings_plate(view),
        Screen::About => about_plate(view),
        Screen::Help => help_plate(view),
        Screen::Quit => quit_plate(view),
        Screen::Update => update_plate(view),
        Screen::Shortcuts => shortcuts_plate(view),
        Screen::Welcome => welcome_plate(view),
        Screen::Account => account_plate(view),
        Screen::Privacy => privacy_plate(view),
        Screen::Restart => restart_plate(view),
        Screen::Search => search_plate(view),
        Screen::Sync => sync_plate(view),
        Screen::Export => export_plate(view),
        Screen::Cache => cache_plate(view),
        Screen::Notify => notify_plate(view),
        Screen::Interrupted => (
            "Recording interrupted",
            "Interrupted",
            Tone::Danger,
            "Capture stopped unexpectedly. Resume or start again. Partial journal entries may remain — enrollment was not cleared.",
        ),
        Screen::Unenroll => unenroll_plate(view),
        Screen::Battery => (
            "Low battery",
            "Low · Demo",
            Tone::Warn,
            "Battery is low · Demo. Pause recommended so Notes can finish writing. Linux-friendly fiction.",
        ),
        Screen::Releases => (
            "Release notes",
            "Empty · Demo",
            Tone::Muted,
            "No release notes yet. Demo fiction — not What's new with content.",
        ),
        Screen::Diagnostics => diagnostics_plate(view),
        Screen::Backup => backup_plate(view),
        Screen::History => history_plate(view),
        Screen::Contact => contact_plate(view),
        Screen::Disk => disk_plate(view),
        Screen::Rate => rate_plate(view),
        Screen::Migrate => migrate_plate(view),
        Screen::A11y => a11y_plate(view),
        Screen::Failed => failed_plate(view),
        Screen::Pending => pending_plate(view),
        Screen::WhatsNew => whatsnew_plate(view),
        Screen::Feedback => feedback_plate(view),
        Screen::Reconnect => reconnect_plate(view),
        Screen::Crash => crash_plate(view),
        Screen::SignOut => signout_plate(view),
        Screen::Login => login_plate(view),
        Screen::Mic => mic_plate(view),
        Screen::Suspend => suspend_plate(view),
        Screen::Wipe => wipe_plate(view),
        Screen::Quiet => quiet_plate(view),
        Screen::Display => display_plate(view),
        Screen::Thermal => thermal_plate(view),
        Screen::Rename => rename_plate(view),
        Screen::ExportDone => export_done_plate(view),
        Screen::Permission => permission_plate(view),
        Screen::UpdateInstall => update_install_plate(view),
        Screen::Share => share_plate(view),
        Screen::Archive => archive_plate(view),
        Screen::Locked => locked_plate(view),
        Screen::SourceGone => source_gone_plate(view),
        Screen::DiagnosticsReport => diagnostics_report_plate(view),
        Screen::Move => move_plate(view),
        Screen::Timezone => timezone_plate(view),
        Screen::ExportFailed => export_failed_plate(view),
        Screen::Clipboard => clipboard_plate(view),
        Screen::ResetSettings => reset_settings_plate(view),
        Screen::Language => language_plate(view),
        Screen::Metered => metered_plate(view),
        Screen::DeviceBusy => device_busy_plate(view),
        Screen::ClearRecent => clear_recent_plate(view),
        Screen::Appearance => appearance_plate(view),
        Screen::Vpn => vpn_plate(view),
        Screen::FocusAssist => focus_assist_plate(view),
        Screen::ForgetDevice => forget_device_plate(view),
        Screen::Locale => locale_plate(view),
        Screen::LowMemory => low_memory_plate(view),
        Screen::Sharing => screen_sharing_plate(view),
        Screen::RemoveEnroll => remove_enroll_plate(view),
        Screen::Scale => scale_plate(view),
        Screen::Bluetooth => bluetooth_plate(view),
        Screen::ExtDisplay => ext_display_plate(view),
        Screen::PauseAll => pause_all_plate(view),
        Screen::Orientation => orientation_plate(view),
        Screen::Printer => printer_plate(view),
        Screen::Hotspot => hotspot_plate(view),
        Screen::ResumeAll => resume_all_plate(view),
        Screen::NightLight => night_light_plate(view),
        Screen::InputLanguage => input_language_plate(view),
        Screen::PowerSave => power_save_plate(view),
        Screen::StopAll => stop_all_plate(view),
        Screen::FontSize => font_size_plate(view),
        Screen::Contrast => contrast_plate(view),
        Screen::Headphones => headphones_plate(view),
        Screen::Airplane => airplane_plate(view),
        Screen::Session => session_plate(view),
    }
}

fn unenroll_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.revoke_unacked {
        (
            "Unenroll Notes?",
            "Requested",
            Tone::Warn,
            "Requested ≠ confirmed. Waiting for Notes to clear. Journal stays unless you Forget.",
        )
    } else if view.live_capture() {
        (
            "Unenroll Notes?",
            "Recording",
            Tone::Warn,
            "Capture will stop before Notes unenrolls.",
        )
    } else {
        (
            "Unenroll Notes?",
            "Confirm",
            Tone::Muted,
            "Unenroll Notes? Requested ≠ confirmed. Journal stays unless you Forget.",
        )
    }
}

fn settings_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.settings_launch {
        (
            "Settings",
            "Launch on",
            Tone::Ok,
            "Demo only — launch-at-login is not a live pref.",
        )
    } else if !view.settings_keep {
        (
            "Settings",
            "No retain",
            Tone::Muted,
            "Demo only — journal retention is not a live pref.",
        )
    } else {
        (
            "Settings",
            "Local prefs",
            Tone::Muted,
            "Sparse prefs for this Mac. Nothing leaves the device.",
        )
    }
}

fn about_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.about_demo {
        AboutDemo::Build => (
            "About",
            "Build · Demo",
            Tone::Muted,
            "Build stamp is Demo-tagged. Not a live release channel.",
        ),
        AboutDemo::Channel => (
            "About",
            "Personal Team",
            Tone::Ok,
            "Personal Team channel. Updates stay on this Mac until you choose.",
        ),
        AboutDemo::Version => (
            "About",
            "0.1.0 · Demo",
            Tone::Muted,
            "fatfish Owner. Version is Demo-tagged until a ship build lands.",
        ),
    }
}

fn help_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.help_demo {
        HelpDemo::Docs => (
            "Help",
            "Docs",
            Tone::Ok,
            "Local help is Demo until a real guide ships.",
        ),
        HelpDemo::Mail => (
            "Help",
            "Mail · Demo",
            Tone::Warn,
            "Mail support is Demo-only. Nothing sends from this plate.",
        ),
        HelpDemo::Sparse => (
            "Help",
            "Support",
            Tone::Muted,
            "Sparse help for this Mac. Prefer docs before mail.",
        ),
    }
}

fn quit_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.closed {
        (
            "Quit",
            "Quit",
            Tone::Muted,
            "Owner UI is closed. Enroll and the journal stay.",
        )
    } else if view.quit_demo == QuitDemo::Quit {
        (
            "Quit",
            "Info · Demo",
            Tone::Ok,
            "Sample quit path shown. This Demo does not close Owner, enroll, or capture.",
        )
    } else if view.quit_demo == QuitDemo::Confirm && !view.live_capture() {
        (
            "Quit",
            "Confirm",
            Tone::Danger,
            "Quit fatfish Owner? Closes the Owner UI only — enroll is not revoked and the journal is not wiped.",
        )
    } else if view.live_capture() {
        (
            "Quit",
            "Recording",
            Tone::Warn,
            "Quit will close the Owner UI and stop capture. Enroll and the journal stay. Pause and Stop stay available until you confirm.",
        )
    } else {
        (
            "Quit",
            "Request",
            Tone::Muted,
            "Quit fatfish Owner. Closes the Owner UI only — enroll and journal stay.",
        )
    }
}

fn update_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.update_demo {
        UpdateDemo::Installing => (
            "Update available",
            "Installing · Demo",
            Tone::Warn,
            "Demo fiction — nothing downloads. Notes Owner stays on this Mac.",
        ),
        UpdateDemo::Current => (
            "Update available",
            "Up to date",
            Tone::Ok,
            "Notes Owner 0.1.1. Channel Personal Team · Demo stamp.",
        ),
        UpdateDemo::Available => (
            "Update available",
            "Update · Demo",
            Tone::Warn,
            "0.1.1 is ready. Notes-only Owner. Demo-tagged — not a live release.",
        ),
    }
}

fn shortcuts_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.shortcuts_demo {
        ShortcutsDemo::Capture => (
            "Keyboard shortcuts",
            "Capture · Demo",
            Tone::Ok,
            "While Notes is writing. Demo fiction — keys are not wired.",
        ),
        ShortcutsDemo::Global => (
            "Keyboard shortcuts",
            "Global · Demo",
            Tone::Muted,
            "Owner-wide. Demo-tagged until a real keymap lands.",
        ),
        ShortcutsDemo::Sparse => (
            "Keyboard shortcuts",
            "Sparse · Demo",
            Tone::Muted,
            "Notes-only Owner. Few keys. Demo fiction.",
        ),
    }
}

fn welcome_kind(view: &View<'_>) -> WelcomeDemo {
    if matches!(view.permitted, "Notes" | "TextEdit window") {
        WelcomeDemo::Ready
    } else {
        view.welcome_demo
    }
}

fn welcome_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match welcome_kind(view) {
        WelcomeDemo::Enrolling => (
            "Welcome to Owner",
            "Enrolling…",
            Tone::Warn,
            "Asking Notes for permission. Demo fiction — nothing is granted yet.",
        ),
        WelcomeDemo::Ready => (
            "Welcome to Owner",
            "Notes ready",
            Tone::Ok,
            "Notes enrolled. Capture stays on this Mac until you quit.",
        ),
        WelcomeDemo::Welcome => (
            "Welcome to Owner",
            "First run · Demo",
            Tone::Muted,
            "Welcome. Notes-only Owner. Sparse on purpose — nothing leaves this Mac.",
        ),
    }
}

fn account_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.account_demo {
        AccountDemo::SignedOut => (
            "Account / device",
            "Signed out · Demo",
            Tone::Muted,
            "No Personal Team stamp on this Mac. Notes Owner stays local. Demo fiction.",
        ),
        AccountDemo::ThisMac => (
            "Account / device",
            "This Mac · Demo",
            Tone::Ok,
            "Personal Team · Notes-only Owner. Demo-tagged — not a live identity.",
        ),
    }
}

fn privacy_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.privacy_demo {
        PrivacyDemo::Cleared => (
            "Privacy summary",
            "Cleared · Demo",
            Tone::Ok,
            "Local journal forgotten on this Mac. Demo fiction — not a live wipe.",
        ),
        PrivacyDemo::Local => (
            "Privacy summary",
            "Local · Demo",
            Tone::Ok,
            "Notes Owner keeps the journal on this Mac. Demo-tagged privacy summary.",
        ),
    }
}

fn restart_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.restarting {
        (
            "Restart Owner?",
            "Restarting…",
            Tone::Muted,
            "Requested — waiting for Owner to come back. Demo fiction.",
        )
    } else if view.live_capture() {
        (
            "Restart Owner?",
            "Recording",
            Tone::Warn,
            "Capture will stop before Owner restarts.",
        )
    } else {
        (
            "Restart Owner?",
            "Confirm",
            Tone::Muted,
            "Restart Owner? Local journal stays on this Mac.",
        )
    }
}

fn search_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.search_demo {
        SearchDemo::EmptyQuery => (
            "Search",
            "Search",
            Tone::Muted,
            "Type to search the Notes journal on this Mac. Demo fiction.",
        ),
        SearchDemo::NoMatches => (
            "Search",
            "No matches",
            Tone::Muted,
            "Nothing in the local Notes journal matched \"invoice\". Demo fiction.",
        ),
    }
}

fn sync_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.sync_demo {
        SyncDemo::Syncing => (
            "Sync status",
            "Syncing… · Demo",
            Tone::Muted,
            "Pulling Notes journal stamps. Demo fiction — no live cloud sync.",
        ),
        SyncDemo::Offline => (
            "Sync status",
            "Offline · Demo",
            Tone::Muted,
            "No path to sync stamps. Notes journal stays on this Mac. Demo fiction.",
        ),
        SyncDemo::Current => (
            "Sync status",
            "Up to date · Demo",
            Tone::Ok,
            "Notes Owner stamps match this Mac. Demo-tagged — not a live sync.",
        ),
    }
}

fn export_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.export_demo {
        ExportDemo::Exporting => (
            "Export journal",
            "Exporting… · Demo",
            Tone::Muted,
            "Writing Notes journal to a local file. Demo fiction — nothing leaves this Mac.",
        ),
        ExportDemo::Exported => (
            "Export journal",
            "Exported · Demo",
            Tone::Ok,
            "Saved Notes journal beside Owner. Demo-tagged — not a live export path.",
        ),
        ExportDemo::Ready => (
            "Export journal",
            "Ready · Demo",
            Tone::Ok,
            "Export Notes journal from this Mac. Demo fiction — local file only.",
        ),
    }
}

fn cache_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.clearing {
        (
            "Clear cache?",
            "Clearing…",
            Tone::Muted,
            "Requested — waiting for Owner cache to drop. Demo fiction.",
        )
    } else if view.live_capture() {
        (
            "Clear cache?",
            "Recording",
            Tone::Warn,
            "Capture will stop before Owner clears cache.",
        )
    } else {
        (
            "Clear cache?",
            "Confirm",
            Tone::Muted,
            "Clear Owner cache? Notes journal stays on this Mac. Demo fiction.",
        )
    }
}

fn notify_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.notify_demo {
        NotifyDemo::Alerts => (
            "Notification prefs",
            "Alerts on · Demo",
            Tone::Ok,
            "Pause fails and Stop complete can ping. Demo fiction — no live prefs API.",
        ),
        NotifyDemo::Muted => (
            "Notification prefs",
            "All quiet · Demo",
            Tone::Muted,
            "No Owner pings on this Mac. Demo-tagged — not a live mute.",
        ),
        NotifyDemo::Quiet => (
            "Notification prefs",
            "Quiet · Demo",
            Tone::Ok,
            "Notes Owner stays quiet unless Pause fails. Demo fiction prefs.",
        ),
    }
}

fn diagnostics_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.diagnostics_demo {
        DiagnosticsDemo::Running => (
            "Diagnostics",
            "Running… · Demo",
            Tone::Muted,
            "Checking Notes Owner on this Mac. Demo fiction — no live probe.",
        ),
        DiagnosticsDemo::Pass => (
            "Diagnostics",
            "Pass · Demo",
            Tone::Ok,
            "Notes Owner looks healthy on this Mac. Demo-tagged — not a live report.",
        ),
        DiagnosticsDemo::Ready => (
            "Diagnostics",
            "Ready · Demo",
            Tone::Ok,
            "Run a Notes-only Owner check on this Mac. Demo fiction diagnostics.",
        ),
    }
}

fn backup_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.live_capture() {
        (
            "Backup reminder",
            "Still capturing",
            Tone::Warn,
            "Notes is still writing. Backup stops capture first. Demo only.",
        )
    } else if view.backup_demo == BackupDemo::Backing {
        (
            "Backup reminder",
            "Backing up… · Demo",
            Tone::Muted,
            "Copying Notes journal beside Owner. Demo fiction — stays on this Mac.",
        )
    } else if view.backup_demo == BackupDemo::Done {
        (
            "Backup reminder",
            "Backed up · Demo",
            Tone::Ok,
            "Notes journal copy is current. Demo-tagged — not a live backup path.",
        )
    } else {
        (
            "Backup reminder",
            "Due · Demo",
            Tone::Warn,
            "Notes journal backup is due on this Mac. Demo fiction reminder.",
        )
    }
}

fn history_kind(view: &View<'_>) -> HistoryDemo {
    if matches!(view.permitted, "Notes" | "TextEdit window") {
        HistoryDemo::Empty
    } else {
        view.history_demo
    }
}

fn history_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match history_kind(view) {
        HistoryDemo::Enroll => (
            "Session history",
            "Notes · Demo",
            Tone::Ok,
            "Enroll Notes to start a session. Demo fiction — history stays empty until capture.",
        ),
        HistoryDemo::Empty => (
            "Session history",
            "Empty · Demo",
            Tone::Muted,
            "No past Notes sessions on this Mac yet. Demo-tagged empty history.",
        ),
    }
}

fn failed_kind(view: &View<'_>) -> FailedDemo {
    if view.live_capture() && view.failed_demo == FailedDemo::Stopped {
        FailedDemo::Failed
    } else if view.happening == "Stopped" && !view.live_capture() {
        FailedDemo::Stopped
    } else {
        view.failed_demo
    }
}

fn failed_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match failed_kind(view) {
        FailedDemo::Retrying => (
            "Capture failed",
            "Retrying…",
            Tone::Muted,
            "Trying the recorder again. Enrollment unchanged — not cleared.",
        ),
        FailedDemo::Live => (
            "Capture failed",
            "Still capturing",
            Tone::Warn,
            "Recorder failed once, but the session is still live. Pause and Stop stay available.",
        ),
        FailedDemo::Stopped => (
            "Capture failed",
            "Stopped",
            Tone::Muted,
            "Capture stopped after recorder failure. Enrollment was not cleared.",
        ),
        FailedDemo::Failed => (
            "Capture failed",
            "Failed",
            Tone::Danger,
            "Recorder failed. Retry to resume, or Stop. Enrollment stays as-is.",
        ),
    }
}

fn pending_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.pending_demo {
        PendingDemo::Cancelled => (
            "Enroll pending",
            "Cancelled",
            Tone::Muted,
            "Notes request cancelled. Nothing enrolled. Chrome stays design-only.",
        ),
        PendingDemo::Confirmed => (
            "Enroll pending",
            "Notes ready",
            Tone::Ok,
            "Notes permission confirmed. You can start capture. No Chrome enroll.",
        ),
        PendingDemo::Pending => (
            "Enroll pending",
            "Pending",
            Tone::Warn,
            "Waiting for Notes permission. Requested ≠ confirmed. Capture stays idle.",
        ),
    }
}

fn whatsnew_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.whatsnew_demo {
        WhatsNewDemo::Dismissed => (
            "What's new",
            "Dismissed · Demo",
            Tone::Ok,
            "Release notes closed. Demo fiction — no live changelog feed.",
        ),
        WhatsNewDemo::Notes => (
            "What's new",
            "What's new · Demo",
            Tone::Muted,
            "Design fiction release notes for Notes Owner. Demo-tagged — not a live feed.",
        ),
    }
}

fn contact_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.contact_demo {
        ContactDemo::Compose => (
            "Contact support",
            "Compose · Demo",
            Tone::Muted,
            "Draft stays on this Mac until send. Demo fiction — nothing leaves yet.",
        ),
        ContactDemo::Sent => (
            "Contact support",
            "Sent · Demo",
            Tone::Ok,
            "Marked sent for design only. Demo-tagged — no live mail or ticket.",
        ),
        ContactDemo::Ready => (
            "Contact support",
            "Support · Demo",
            Tone::Ok,
            "Contact support about Notes Owner on this Mac. Demo fiction — distinct from Help docs.",
        ),
    }
}

fn disk_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.live_capture() {
        (
            "Disk full",
            "Still capturing",
            Tone::Warn,
            "Notes is still writing. Free space stops capture first. Demo only.",
        )
    } else if view.disk_demo == DiskDemo::Freeing {
        (
            "Disk full",
            "Freeing… · Demo",
            Tone::Muted,
            "Trimming Notes journal cache on this Mac. Demo fiction — no live disk wipe.",
        )
    } else if view.disk_demo == DiskDemo::Freed {
        (
            "Disk full",
            "Space freed · Demo",
            Tone::Ok,
            "Notes journal cache trimmed. Demo-tagged — not a live disk path.",
        )
    } else {
        (
            "Disk full",
            "Disk low · Demo",
            Tone::Warn,
            "This Mac is low on space for the Notes journal. Demo fiction warning.",
        )
    }
}

fn rate_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.rate_demo {
        RateDemo::Waiting => (
            "Rate limit",
            "Waiting… · Demo",
            Tone::Muted,
            "Owner is cooling Notes write bursts on this Mac. Demo fiction — no live throttle.",
        ),
        RateDemo::Clear => (
            "Rate limit",
            "Clear · Demo",
            Tone::Ok,
            "Notes write window is open again. Demo-tagged — not a live rate gate.",
        ),
        RateDemo::Limited => (
            "Rate limit",
            "Limited · Demo",
            Tone::Warn,
            "Notes write rate is limited on this Mac. Demo fiction throttle notice.",
        ),
    }
}

fn migrate_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.migrate_demo {
        MigrateDemo::Ready => (
            "Migration done",
            "Ready · Demo",
            Tone::Muted,
            "A Notes journal layout update is available on this Mac. Demo fiction.",
        ),
        MigrateDemo::Migrating => (
            "Migration done",
            "Migrating… · Demo",
            Tone::Muted,
            "Updating Notes journal layout on this Mac. Demo fiction — no live migrate.",
        ),
        MigrateDemo::Migrated => (
            "Migration done",
            "Migrated · Demo",
            Tone::Ok,
            "Notes journal layout is current on this Mac. Demo-tagged — not a live migrate.",
        ),
    }
}

fn a11y_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.a11y_demo {
        A11yDemo::Motion => (
            "Accessibility tips",
            "Reduced motion · Demo",
            Tone::Ok,
            "Owner prefers less motion on this Mac. Demo fiction — not a live system pref.",
        ),
        A11yDemo::Contrast => (
            "Accessibility tips",
            "High contrast · Demo",
            Tone::Ok,
            "Owner tips for stronger contrast on this Mac. Demo fiction — not a live a11y API.",
        ),
        A11yDemo::Tips => (
            "Accessibility tips",
            "Tips · Demo",
            Tone::Muted,
            "Notes-only Owner accessibility tips for this Mac. Demo fiction — no live prefs.",
        ),
    }
}

fn feedback_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.feedback_demo {
        FeedbackDemo::Sent => (
            "Send feedback",
            "Sent · Demo",
            Tone::Ok,
            "Marked sent for design only. Distinct from Contact support — no mail ticket.",
        ),
        FeedbackDemo::Compose => (
            "Send feedback",
            "Feedback · Demo",
            Tone::Muted,
            "Send product feedback about Notes Owner. Demo fiction — stays on this Mac until Send Demo.",
        ),
    }
}

fn reconnect_kind(view: &View<'_>) -> ReconnectDemo {
    if view.reconnect_demo == ReconnectDemo::Restored {
        ReconnectDemo::Restored
    } else if view.live_capture() {
        ReconnectDemo::Recording
    } else {
        view.reconnect_demo
    }
}

fn reconnect_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match reconnect_kind(view) {
        ReconnectDemo::Recording => (
            "Reconnecting",
            "Recording",
            Tone::Warn,
            "Network blip while Notes is writing. Waiting to reconnect…",
        ),
        ReconnectDemo::Restored => (
            "Reconnecting",
            "Connected",
            Tone::Ok,
            "Link restored. Capture continues if it was live.",
        ),
        ReconnectDemo::Waiting => (
            "Reconnecting",
            "Waiting",
            Tone::Muted,
            "Brief network interruption. Trying again…",
        ),
    }
}

fn crash_kind(view: &View<'_>) -> CrashDemo {
    if view.live_capture() {
        match view.crash_demo {
            CrashDemo::Started => CrashDemo::Started,
            _ => CrashDemo::Resumed,
        }
    } else {
        view.crash_demo
    }
}

fn crash_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match crash_kind(view) {
        CrashDemo::Resumed => (
            "Crash recovered",
            "Recording",
            Tone::Ok,
            "Last session restored. Pause and Stop stay available.",
        ),
        CrashDemo::Started => (
            "Crash recovered",
            "Recording",
            Tone::Ok,
            "New session started. Earlier crash snapshot was left alone.",
        ),
        CrashDemo::DiscardConfirm => (
            "Crash recovered",
            "Confirm discard",
            Tone::Danger,
            "Discard the recoverable session? Requested ≠ confirmed. This cannot be undone.",
        ),
        CrashDemo::Discarded => (
            "Crash recovered",
            "Discarded",
            Tone::Muted,
            "Recoverable session cleared. Owner is idle. Journal and enroll stay.",
        ),
        CrashDemo::Offer => (
            "Crash recovered",
            "Recoverable",
            Tone::Warn,
            "Owner quit unexpectedly. Last session can be restored.",
        ),
    }
}

fn signout_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.signout_demo == SignOutDemo::SigningOut && !view.live_capture() {
        (
            "Sign out",
            "Signing out…",
            Tone::Muted,
            "Leaving this account on this device…",
        )
    } else if view.signout_demo == SignOutDemo::SignedOut && !view.live_capture() {
        (
            "Sign out",
            "Signed out",
            Tone::Muted,
            "Left this account on this device. Local journal stays until you clear it.",
        )
    } else if view.live_capture() {
        (
            "Sign out",
            "Recording",
            Tone::Warn,
            "Sign out stops capture first, then leaves this account.",
        )
    } else {
        (
            "Sign out",
            "Confirm",
            Tone::Danger,
            "Leave this account on this device? Local journal stays until you clear it.",
        )
    }
}

fn login_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    (
        "Open at login",
        if view.login_saved {
            "Saved · Demo"
        } else {
            "Demo"
        },
        if view.login_saved {
            Tone::Ok
        } else {
            Tone::Muted
        },
        "Start Owner when you sign in to this computer. Demo prefs only — no live login-item write.",
    )
}

fn mic_kind(view: &View<'_>) -> MicDemo {
    if view.mic_demo == MicDemo::Unmuted {
        MicDemo::Unmuted
    } else if view.live_capture() {
        MicDemo::Recording
    } else {
        view.mic_demo
    }
}

fn mic_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match mic_kind(view) {
        MicDemo::Recording => (
            "Mic muted",
            "Recording",
            Tone::Warn,
            "No audio input while Notes is writing. Capture continues without mic.",
        ),
        MicDemo::Unmuted => (
            "Mic muted",
            "Mic on",
            Tone::Ok,
            "Microphone restored. Audio will join the next moments.",
        ),
        MicDemo::Muted => (
            "Mic muted",
            "Muted",
            Tone::Muted,
            "Microphone is off. No audio is being captured.",
        ),
    }
}

fn suspend_kind(view: &View<'_>) -> SuspendDemo {
    if view.live_capture() {
        match view.suspend_demo {
            SuspendDemo::Started => SuspendDemo::Started,
            _ => SuspendDemo::Resumed,
        }
    } else {
        view.suspend_demo
    }
}

fn suspend_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match suspend_kind(view) {
        SuspendDemo::Resumed => (
            "Suspend recovered",
            "Recording",
            Tone::Ok,
            "Session restored after suspend. Pause and Stop stay available.",
        ),
        SuspendDemo::Started => (
            "Suspend recovered",
            "Recording",
            Tone::Ok,
            "New session started. Earlier suspend snapshot was left alone.",
        ),
        SuspendDemo::DiscardConfirm => (
            "Suspend recovered",
            "Confirm discard",
            Tone::Danger,
            "Discard the recoverable session? Requested ≠ confirmed. This cannot be undone.",
        ),
        SuspendDemo::Discarded => (
            "Suspend recovered",
            "Discarded",
            Tone::Muted,
            "Recoverable session cleared. Owner is idle. Journal and enroll stay.",
        ),
        SuspendDemo::Offer => (
            "Suspend recovered",
            "Recoverable",
            Tone::Warn,
            "Device woke from suspend. Last session can be restored.",
        ),
    }
}

fn wipe_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.wipe_demo == WipeDemo::Wiping && !view.live_capture() {
        (
            "Wipe local data",
            "Wiping…",
            Tone::Muted,
            "Clearing local journal and cache…",
        )
    } else if view.wipe_demo == WipeDemo::Wiped && !view.live_capture() {
        (
            "Wipe local data",
            "Wiped",
            Tone::Muted,
            "Journal and cache cleared on this device. Enrollment stays.",
        )
    } else if view.live_capture() {
        (
            "Wipe local data",
            "Recording",
            Tone::Warn,
            "Wiping stops capture first, then clears journal and cache on this device.",
        )
    } else {
        (
            "Wipe local data",
            "Confirm",
            Tone::Danger,
            "Clear journal and cache on this device? This cannot be undone.",
        )
    }
}

fn quiet_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    (
        "Quiet hours",
        if view.quiet_saved {
            "Saved · Demo"
        } else {
            "Demo"
        },
        if view.quiet_saved {
            Tone::Ok
        } else {
            Tone::Muted
        },
        "Mute Owner alerts overnight so capture stays quiet while you sleep. Demo prefs only — no live quiet-hours write.",
    )
}

fn display_kind(view: &View<'_>) -> DisplayDemo {
    if view.display_demo == DisplayDemo::Kept {
        DisplayDemo::Kept
    } else if view.live_capture() {
        DisplayDemo::Recording
    } else {
        view.display_demo
    }
}

fn display_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match display_kind(view) {
        DisplayDemo::Recording => (
            "Display changed",
            "Recording",
            Tone::Warn,
            "A display was added or rearranged. Capture continues on the current layout.",
        ),
        DisplayDemo::Kept => (
            "Display changed",
            "Capturing",
            Tone::Ok,
            "Layout update noted. Still writing to this session.",
        ),
        DisplayDemo::Idle => (
            "Display changed",
            "Idle",
            Tone::Muted,
            "A display was added or rearranged. No capture is running.",
        ),
    }
}

fn thermal_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    (
        "Running warm",
        if view.thermal_demo == ThermalDemo::Noted {
            "Noted · Demo"
        } else {
            "Demo"
        },
        if view.thermal_demo == ThermalDemo::Noted {
            Tone::Ok
        } else {
            Tone::Warn
        },
        "This device is warm. Capture may slow briefly until temperatures ease. Demo fiction — no live thermal sensor.",
    )
}

fn rename_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.rename_demo {
        RenameDemo::Done if !view.live_capture() => (
            "Rename device",
            "Renamed",
            Tone::Ok,
            "This Owner name is confirmed on this device.",
        ),
        RenameDemo::Confirm if !view.live_capture() => (
            "Rename device",
            "Confirm",
            Tone::Muted,
            "Rename this Owner? Requested ≠ confirmed until you confirm.",
        ),
        _ if view.live_capture() => (
            "Rename device",
            "Recording",
            Tone::Warn,
            "Rename stays local. Pause and Stop stay available.",
        ),
        _ => (
            "Rename device",
            "Edit",
            Tone::Muted,
            "Choose a name for this Owner device.",
        ),
    }
}

fn export_done_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    (
        "Export complete",
        if view.export_done_demo == ExportDoneDemo::Saved {
            "Saved · Demo"
        } else {
            "Demo"
        },
        Tone::Ok,
        "Journal export finished in this Demo. Demo-tagged — not a live export path.",
    )
}

fn permission_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.live_capture() {
        (
            "Permission revoked",
            "Recording",
            Tone::Warn,
            if view.happening == "Paused" {
                "Screen or input permission was revoked. Capture paused until access returns."
            } else {
                "Screen or input permission was revoked. Open settings to restore access."
            },
        )
    } else {
        (
            "Permission revoked",
            "Idle",
            Tone::Muted,
            "Screen or input permission was revoked. Open settings to restore access.",
        )
    }
}

fn update_install_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.update_install_demo == UpdateInstallDemo::Ready {
        (
            "Update installing",
            "Ready · Demo",
            Tone::Ok,
            "Install finished. Restart when you are ready to use the new build. Demo fiction — no live updater.",
        )
    } else {
        (
            "Update installing",
            "Demo",
            Tone::Muted,
            "Downloading and verifying the new build. Owner stays idle until this finishes. Demo fiction — no live updater.",
        )
    }
}

fn share_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    (
        "Share link",
        if view.share_demo == ShareDemo::Copied {
            "Copied · Demo"
        } else {
            "Demo"
        },
        if view.share_demo == ShareDemo::Copied {
            Tone::Ok
        } else {
            Tone::Muted
        },
        "Example link only. Demo fiction — no live share API, no revoke.",
    )
}

fn archive_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.archive_demo {
        ArchiveDemo::Archived if !view.live_capture() => (
            "Archive session",
            "Archived",
            Tone::Ok,
            "Session moved to Archived. Active list is updated.",
        ),
        ArchiveDemo::Confirm if !view.live_capture() => (
            "Archive session",
            "Confirm",
            Tone::Danger,
            "Archive this session? Requested ≠ confirmed until you confirm.",
        ),
        _ if view.live_capture() => (
            "Archive session",
            "Recording",
            Tone::Warn,
            "Archiving stops capture, then moves this session out of the active list.",
        ),
        _ => (
            "Archive session",
            "Request",
            Tone::Muted,
            "Move this session out of the active list. You can open it later from Archived.",
        ),
    }
}

fn locked_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.locked_demo {
        LockedDemo::DiscardConfirm if !view.live_capture() => (
            "Locked recovered",
            "Confirm discard",
            Tone::Danger,
            "Discard this recoverable capture? Requested ≠ confirmed. Journal stays; enroll is unchanged.",
        ),
        LockedDemo::Discarded if !view.live_capture() => (
            "Locked recovered",
            "Discarded",
            Tone::Muted,
            "Recoverable capture cleared. Owner is idle — journal and enroll remain.",
        ),
        LockedDemo::Resume if !view.live_capture() => (
            "Locked recovered",
            "Recording",
            Tone::Ok,
            "Capture resumed after unlock. Pause and Stop stay available.",
        ),
        LockedDemo::Again if !view.live_capture() => (
            "Locked recovered",
            "Recording",
            Tone::Ok,
            "New session started. Earlier lock snapshot was left alone.",
        ),
        _ if view.happening == "Paused" => (
            "Locked recovered",
            "Paused",
            Tone::Warn,
            "Screen lock ended. Capture is paused.",
        ),
        _ if view.happening == "Recording" => (
            "Locked recovered",
            "Recording",
            Tone::Ok,
            match view.locked_demo {
                LockedDemo::Again => "New session started. Earlier lock snapshot was left alone.",
                LockedDemo::Resume => {
                    "Capture resumed after unlock. Pause and Stop stay available."
                }
                _ => "Screen lock ended. Pause and Stop stay available.",
            },
        ),
        _ => (
            "Locked recovered",
            "Recoverable",
            Tone::Warn,
            "Screen lock ended. Capture may need Resume to continue.",
        ),
    }
}

fn source_gone_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.happening == "Paused" {
        (
            "Source unavailable",
            "Paused",
            Tone::Warn,
            "Enrolled capture source is gone — window closed or app unavailable. Capture is paused.",
        )
    } else if view.live_capture() {
        (
            "Source unavailable",
            "Recording",
            Tone::Warn,
            if view.source_gone_demo == SourceGoneDemo::StopFocus {
                "Capture source missing mid-session. Stop ends capture; Open sources lets you pick another."
            } else {
                "Enrolled capture source is gone — window closed or app unavailable. Pause and Stop stay available."
            },
        )
    } else {
        (
            "Source unavailable",
            "Idle",
            Tone::Muted,
            "Enrolled capture source is unavailable. Open sources to choose a window or display.",
        )
    }
}

fn diagnostics_report_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.diagnostics_report_demo {
        DiagnosticsReportDemo::Sent => (
            "Diagnostics",
            "Sent · Demo",
            Tone::Ok,
            "Sample report marked sent. This Demo does not upload or change capture.",
        ),
        DiagnosticsReportDemo::Copied => (
            "Diagnostics",
            "Copied · Demo",
            Tone::Ok,
            "Preview a sample diagnostics report. Send is fiction — nothing leaves this device.",
        ),
        DiagnosticsReportDemo::Idle => (
            "Diagnostics",
            "Demo",
            Tone::Muted,
            "Preview a sample diagnostics report. Send is fiction — nothing leaves this device.",
        ),
    }
}

fn move_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.move_demo {
        MoveDemo::Moved if !view.live_capture() => (
            "Move journal",
            "Moved",
            Tone::Ok,
            "Move confirmed. Journal files only — enroll stays.",
        ),
        MoveDemo::Confirm if !view.live_capture() => (
            "Move journal",
            "Confirm",
            Tone::Danger,
            "Move journal storage? Requested ≠ confirmed. Files relocate; enroll is not revoked.",
        ),
        _ if view.live_capture() => (
            "Move journal",
            "Recording",
            Tone::Warn,
            "Moving stops capture, then relocates journal files. Enroll stays as-is.",
        ),
        _ => (
            "Move journal",
            "Request",
            Tone::Muted,
            "Relocate journal storage on this device. Moves journal files only — enroll stays.",
        ),
    }
}

fn timezone_kind(view: &View<'_>) -> TimezoneDemo {
    if view.timezone_demo == TimezoneDemo::Kept && view.live_capture() {
        TimezoneDemo::Kept
    } else if view.live_capture() && view.timezone_demo == TimezoneDemo::StopFocus {
        TimezoneDemo::StopFocus
    } else if view.live_capture() {
        TimezoneDemo::Recording
    } else {
        TimezoneDemo::Idle
    }
}

fn timezone_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match timezone_kind(view) {
        TimezoneDemo::StopFocus => (
            "Timezone changed",
            "Recording",
            Tone::Warn,
            "Timezone jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        TimezoneDemo::Recording => (
            "Timezone changed",
            "Recording",
            Tone::Warn,
            "System timezone changed mid-session. Times may look off until restart. Pause and Stop stay available.",
        ),
        TimezoneDemo::Kept => (
            "Timezone changed",
            "Capturing",
            Tone::Ok,
            "Timezone change noted. Still writing to this session.",
        ),
        TimezoneDemo::Idle => (
            "Timezone changed",
            "Idle",
            Tone::Muted,
            "System timezone changed. Timestamps may look off until you restart fatfish.",
        ),
    }
}

fn export_failed_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.export_failed_demo == ExportFailedDemo::Retried {
        (
            "Export failed",
            "Retried · Demo",
            Tone::Ok,
            "Sample retry shown. This Demo does not write files or change capture.",
        )
    } else {
        (
            "Export failed",
            "Demo",
            Tone::Warn,
            "Sample export could not finish. Retry is presentation only — nothing is written.",
        )
    }
}

fn clipboard_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.clipboard_demo == ClipboardDemo::Opened {
        (
            "Clipboard blocked",
            "Settings · Demo",
            Tone::Ok,
            "Sample settings path shown. This Demo does not grant clipboard or paste access.",
        )
    } else {
        (
            "Clipboard blocked",
            "Demo",
            Tone::Warn,
            "Paste or clipboard access looks blocked by the OS. Open settings is navigation fiction only.",
        )
    }
}

fn reset_settings_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.reset_settings_demo {
        ResetSettingsDemo::Reset if !view.live_capture() => (
            "Reset settings",
            "Reset",
            Tone::Ok,
            "fatfish preferences are back to defaults. Capture can start again when ready.",
        ),
        ResetSettingsDemo::Confirm if !view.live_capture() => (
            "Reset settings",
            "Confirm",
            Tone::Danger,
            "Reset fatfish preferences to defaults? Requested ≠ confirmed. Local settings only — journal is not wiped and enroll is not revoked.",
        ),
        _ if view.live_capture() => (
            "Reset settings",
            "Recording",
            Tone::Warn,
            "Resetting stops capture, then restores fatfish prefs to defaults. Journal and enroll stay as-is.",
        ),
        _ => (
            "Reset settings",
            "Request",
            Tone::Muted,
            "Reset fatfish preferences to defaults on this device. Local settings only — journal and enroll stay.",
        ),
    }
}

fn language_kind(view: &View<'_>) -> LanguageDemo {
    if view.language_demo == LanguageDemo::Kept && view.live_capture() {
        LanguageDemo::Kept
    } else if view.live_capture() && view.language_demo == LanguageDemo::StopFocus {
        LanguageDemo::StopFocus
    } else if view.live_capture() {
        LanguageDemo::Recording
    } else {
        LanguageDemo::Idle
    }
}

fn language_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match language_kind(view) {
        LanguageDemo::StopFocus => (
            "Language changed",
            "Recording",
            Tone::Warn,
            "Language jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        LanguageDemo::Recording => (
            "Language changed",
            "Recording",
            Tone::Warn,
            "System UI language changed mid-session. Labels may look off until restart. Pause and Stop stay available.",
        ),
        LanguageDemo::Kept => (
            "Language changed",
            "Capturing",
            Tone::Ok,
            "Language change noted. Still writing to this session.",
        ),
        LanguageDemo::Idle => (
            "Language changed",
            "Idle",
            Tone::Muted,
            "System UI language changed. Labels may look off until you restart fatfish.",
        ),
    }
}

fn metered_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.metered_demo == MeteredDemo::Anyway {
        (
            "Metered network",
            "Anyway · Demo",
            Tone::Ok,
            "Sample override shown. This Demo does not write a network policy or change capture.",
        )
    } else {
        (
            "Metered network",
            "Demo",
            Tone::Warn,
            "This connection looks metered or data-saver. Use anyway is presentation only — nothing is written.",
        )
    }
}

fn device_busy_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.device_busy_demo == DeviceBusyDemo::Opened {
        (
            "Capture device busy",
            "Apps · Demo",
            Tone::Ok,
            "Sample apps path shown. This Demo does not steal the screen or capture device.",
        )
    } else {
        (
            "Capture device busy",
            "Demo",
            Tone::Warn,
            "Another app appears to hold the screen or capture device. Open apps is navigation fiction only.",
        )
    }
}

fn clear_recent_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.clear_recent_demo {
        ClearRecentDemo::Cleared if !view.live_capture() => (
            "Clear recent",
            "Cleared",
            Tone::Ok,
            "Recent list is empty. Journal files and enroll stay.",
        ),
        ClearRecentDemo::Confirm if !view.live_capture() => (
            "Clear recent",
            "Confirm",
            Tone::Danger,
            "Clear the recent sessions list? Requested ≠ confirmed. List only — journal is not wiped and enroll is not revoked.",
        ),
        _ if view.live_capture() => (
            "Clear recent",
            "Recording",
            Tone::Warn,
            "Clearing stops capture, then clears the recent list. Journal and enroll stay as-is.",
        ),
        _ => (
            "Clear recent",
            "Request",
            Tone::Muted,
            "Clear the recent sessions list on this device. List only — journal and enroll stay.",
        ),
    }
}

fn appearance_kind(view: &View<'_>) -> AppearanceDemo {
    if view.appearance_demo == AppearanceDemo::Kept && view.live_capture() {
        AppearanceDemo::Kept
    } else if view.live_capture() && view.appearance_demo == AppearanceDemo::StopFocus {
        AppearanceDemo::StopFocus
    } else if view.live_capture() {
        AppearanceDemo::Recording
    } else {
        AppearanceDemo::Idle
    }
}

fn appearance_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match appearance_kind(view) {
        AppearanceDemo::StopFocus => (
            "Appearance changed",
            "Recording",
            Tone::Warn,
            "Appearance jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        AppearanceDemo::Recording => (
            "Appearance changed",
            "Recording",
            Tone::Warn,
            "System appearance changed mid-session. Chrome may look off until restart. Pause and Stop stay available.",
        ),
        AppearanceDemo::Kept => (
            "Appearance changed",
            "Capturing",
            Tone::Ok,
            "Appearance change noted. Still writing to this session.",
        ),
        AppearanceDemo::Idle => (
            "Appearance changed",
            "Idle",
            Tone::Muted,
            "System light or dark appearance changed. Chrome may look off until you restart fatfish.",
        ),
    }
}

fn vpn_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.vpn_demo == VpnDemo::More {
        (
            "VPN connected",
            "More · Demo",
            Tone::Ok,
            "Sample help shown. This Demo does not open real docs or change capture.",
        )
    } else {
        (
            "VPN connected",
            "Demo",
            Tone::Warn,
            "A VPN or private network appears connected. Learn more is fiction only — nothing is written.",
        )
    }
}

fn focus_assist_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.focus_assist_demo == FocusAssistDemo::Opened {
        (
            "Focus assist",
            "Settings · Demo",
            Tone::Ok,
            "Sample settings path shown. This Demo does not write a focus or quiet-mode policy.",
        )
    } else {
        (
            "Focus assist",
            "Demo",
            Tone::Warn,
            "Focus or quiet mode appears on. Open settings is navigation fiction only — nothing is written.",
        )
    }
}

fn forget_device_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.forget_device_demo {
        ForgetDeviceDemo::Forgotten if !view.live_capture() => (
            "Forget device",
            "Forgotten",
            Tone::Ok,
            "Device removed from the Owner list. Journal files and enroll stay.",
        ),
        ForgetDeviceDemo::Confirm if !view.live_capture() => (
            "Forget device",
            "Confirm",
            Tone::Danger,
            "Forget this device from the Owner list? Requested ≠ confirmed. Device list only — journal is not wiped and enroll is not revoked.",
        ),
        _ if view.live_capture() => (
            "Forget device",
            "Recording",
            Tone::Warn,
            "Forgetting stops capture, then removes this device from the Owner list. Journal and enroll stay as-is.",
        ),
        _ => (
            "Forget device",
            "Request",
            Tone::Muted,
            "Forget this device from the Owner list. Local device record only — journal and enroll stay.",
        ),
    }
}

fn locale_kind(view: &View<'_>) -> LocaleDemo {
    if view.locale_demo == LocaleDemo::Kept && view.live_capture() {
        LocaleDemo::Kept
    } else if view.live_capture() && view.locale_demo == LocaleDemo::StopFocus {
        LocaleDemo::StopFocus
    } else if view.live_capture() {
        LocaleDemo::Recording
    } else {
        LocaleDemo::Idle
    }
}

fn locale_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match locale_kind(view) {
        LocaleDemo::StopFocus => (
            "Locale changed",
            "Recording",
            Tone::Warn,
            "Locale jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        LocaleDemo::Recording => (
            "Locale changed",
            "Recording",
            Tone::Warn,
            "System locale or region format changed mid-session. Dates and numbers may look off until restart. Pause and Stop stay available.",
        ),
        LocaleDemo::Kept => (
            "Locale changed",
            "Capturing",
            Tone::Ok,
            "Locale change noted. Still writing to this session.",
        ),
        LocaleDemo::Idle => (
            "Locale changed",
            "Idle",
            Tone::Muted,
            "System locale or region format changed. Dates and numbers may look off until you restart fatfish.",
        ),
    }
}

fn low_memory_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.low_memory_demo == LowMemoryDemo::Freed {
        (
            "Low memory",
            "Freed · Demo",
            Tone::Ok,
            "Sample reclaim shown. This Demo does not free memory or change capture.",
        )
    } else {
        (
            "Low memory",
            "Demo",
            Tone::Warn,
            "Memory pressure appears high. Free memory is fiction only — nothing is reclaimed or written.",
        )
    }
}

fn screen_sharing_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.screen_sharing_demo == ScreenSharingDemo::Opened {
        (
            "Screen sharing",
            "Apps · Demo",
            Tone::Ok,
            "Sample apps path shown. This Demo does not start screen share or change capture.",
        )
    } else {
        (
            "Screen sharing",
            "Demo",
            Tone::Warn,
            "Another app appears to be screen-sharing or using remote desktop. Open apps is navigation fiction only — nothing is written.",
        )
    }
}

fn remove_enroll_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.remove_enroll_demo {
        RemoveEnrollDemo::Removed if !view.live_capture() => (
            "Remove enroll",
            "Removed",
            Tone::Ok,
            "That enroll entry is gone. Other sources and journal stay.",
        ),
        RemoveEnrollDemo::Confirm if !view.live_capture() => (
            "Remove enroll",
            "Confirm",
            Tone::Danger,
            "Remove this enrolled source from the fatfish Owner list? Requested ≠ confirmed. That enroll entry only — other sources and journal stay.",
        ),
        _ if view.live_capture() => (
            "Remove enroll",
            "Recording",
            Tone::Warn,
            "Removing stops capture, then removes this enroll entry only. Other sources and journal stay as-is.",
        ),
        _ => (
            "Remove enroll",
            "Request",
            Tone::Muted,
            "Remove this enrolled source from the fatfish Owner list. That enroll entry only — other sources stay.",
        ),
    }
}

fn scale_kind(view: &View<'_>) -> ScaleDemo {
    if view.scale_demo == ScaleDemo::Kept && view.live_capture() {
        ScaleDemo::Kept
    } else if view.live_capture() && view.scale_demo == ScaleDemo::StopFocus {
        ScaleDemo::StopFocus
    } else if view.live_capture() {
        ScaleDemo::Recording
    } else {
        ScaleDemo::Idle
    }
}

fn scale_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match scale_kind(view) {
        ScaleDemo::StopFocus => (
            "Scale changed",
            "Recording",
            Tone::Warn,
            "Scale jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        ScaleDemo::Recording => (
            "Scale changed",
            "Recording",
            Tone::Warn,
            "Display scale or DPI changed mid-session. Layout may look off until restart. Pause and Stop stay available.",
        ),
        ScaleDemo::Kept => (
            "Scale changed",
            "Capturing",
            Tone::Ok,
            "Scale change noted. Still writing to this session — layout may look off until restart.",
        ),
        ScaleDemo::Idle => (
            "Scale changed",
            "Idle",
            Tone::Muted,
            "System display scale or DPI changed. Some layout may look off until you restart fatfish Owner.",
        ),
    }
}

fn bluetooth_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.bluetooth_demo == BluetoothDemo::Switched {
        (
            "Bluetooth audio",
            "Info · Demo",
            Tone::Ok,
            "Sample switch-device path shown. This Demo does not change Bluetooth routing or capture.",
        )
    } else {
        (
            "Bluetooth audio",
            "Demo",
            Tone::Warn,
            "A Bluetooth headset appears connected and the audio route changed. Switch device is fiction only — nothing is written.",
        )
    }
}

fn ext_display_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.ext_display_demo == ExtDisplayDemo::Arranged {
        (
            "External display",
            "Info · Demo",
            Tone::Ok,
            "Sample arrange-displays path shown. This Demo does not change monitors or capture.",
        )
    } else {
        (
            "External display",
            "Demo",
            Tone::Warn,
            "An external monitor appears attached. Arrange displays is navigation fiction only — nothing is written.",
        )
    }
}

fn pause_all_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.pause_all_demo == PauseAllDemo::Paused {
        if view.happening == "Pausing…" {
            return (
                "Pause all",
                "Pausing…",
                Tone::Warn,
                "Pause requested. Waiting for ack. Enroll and the journal stay.",
            );
        }
        if !view.live_capture() {
            return (
                "Pause all",
                "Paused",
                Tone::Ok,
                "All active capture sessions are paused. Enroll and the journal are unchanged.",
            );
        }
    }
    if view.pause_all_demo == PauseAllDemo::Confirm && !view.live_capture() {
        (
            "Pause all",
            "Confirm",
            Tone::Danger,
            "Pause all active capture sessions? Pauses capture only — enroll is not revoked and the journal is not wiped.",
        )
    } else if view.live_capture() {
        (
            "Pause all",
            "Recording",
            Tone::Warn,
            "Pause all will pause every active capture session. Enroll and the journal stay as-is. Pause and Stop stay available until you confirm.",
        )
    } else {
        (
            "Pause all",
            "Request",
            Tone::Muted,
            "Pause all active capture sessions in fatfish Owner. Capture only — enroll and journal stay.",
        )
    }
}

fn orientation_kind(view: &View<'_>) -> OrientationDemo {
    if view.orientation_demo == OrientationDemo::Kept && view.live_capture() {
        OrientationDemo::Kept
    } else if view.live_capture() && view.orientation_demo == OrientationDemo::StopFocus {
        OrientationDemo::StopFocus
    } else if view.live_capture() {
        OrientationDemo::Recording
    } else {
        OrientationDemo::Idle
    }
}

fn orientation_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match orientation_kind(view) {
        OrientationDemo::StopFocus => (
            "Orientation changed",
            "Recording",
            Tone::Warn,
            "Orientation jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        OrientationDemo::Recording => (
            "Orientation changed",
            "Recording",
            Tone::Warn,
            "Screen orientation or rotation changed mid-session. Layout may look off until restart. Pause and Stop stay available.",
        ),
        OrientationDemo::Kept => (
            "Orientation changed",
            "Capturing",
            Tone::Ok,
            "Orientation change noted. Still writing to this session — layout may look off until restart.",
        ),
        OrientationDemo::Idle => (
            "Orientation changed",
            "Idle",
            Tone::Muted,
            "Screen orientation or rotation changed. Some layout may look off until you restart fatfish Owner.",
        ),
    }
}

fn printer_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.printer_demo == PrinterDemo::Printed {
        (
            "Printer available",
            "Info · Demo",
            Tone::Ok,
            "Sample print path shown. This Demo does not print, write a spool, or change capture.",
        )
    } else {
        (
            "Printer available",
            "Demo",
            Tone::Warn,
            "A printer appears discovered on the network. Print sample is Demo presentation only — nothing is written.",
        )
    }
}

fn hotspot_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.hotspot_demo == HotspotDemo::Opened {
        (
            "Hotspot active",
            "Info · Demo",
            Tone::Ok,
            "Sample open-network path shown. This Demo does not change hotspot, tether, or capture.",
        )
    } else {
        (
            "Hotspot active",
            "Demo",
            Tone::Warn,
            "A personal hotspot or tether appears active. Open network is navigation fiction only — nothing is written.",
        )
    }
}

fn resume_all_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.resume_all_demo == ResumeAllDemo::Resumed && view.live_capture() {
        if view.start_unacked {
            return (
                "Resume all",
                "Recording",
                Tone::Warn,
                "Resume requested. Waiting for ack. Enroll stays.",
            );
        }
        return (
            "Resume all",
            "Recording",
            Tone::Ok,
            "All paused capture sessions are recording. Enroll is unchanged.",
        );
    }
    if view.resume_all_demo == ResumeAllDemo::Confirm && !view.live_capture() {
        (
            "Resume all",
            "Confirm",
            Tone::Danger,
            "Resume all paused capture sessions? Resumes capture only — enroll is not changed.",
        )
    } else if view.live_capture() {
        (
            "Resume all",
            "Recording",
            Tone::Warn,
            "Resume all will resume every paused capture session. This session is already recording. Pause and Stop stay available.",
        )
    } else {
        (
            "Resume all",
            "Request",
            Tone::Muted,
            "Resume all paused capture sessions in fatfish Owner. Capture only — enroll stays.",
        )
    }
}

fn night_light_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.night_light_demo == NightLightDemo::Opened {
        (
            "Night light",
            "Info · Demo",
            Tone::Ok,
            "Sample display path shown. This Demo does not change night light, warm filter, or capture.",
        )
    } else {
        (
            "Night light",
            "Demo",
            Tone::Warn,
            "Night light or a warm blue-light filter appears on. Open display is navigation fiction only — nothing is written.",
        )
    }
}

fn input_language_kind(view: &View<'_>) -> InputLanguageDemo {
    if view.input_language_demo == InputLanguageDemo::Kept && view.live_capture() {
        InputLanguageDemo::Kept
    } else if view.live_capture() && view.input_language_demo == InputLanguageDemo::StopFocus {
        InputLanguageDemo::StopFocus
    } else if view.live_capture() {
        InputLanguageDemo::Recording
    } else {
        InputLanguageDemo::Idle
    }
}

fn input_language_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match input_language_kind(view) {
        InputLanguageDemo::StopFocus => (
            "Input language changed",
            "Recording",
            Tone::Warn,
            "Input language jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        InputLanguageDemo::Recording => (
            "Input language changed",
            "Recording",
            Tone::Warn,
            "Keyboard or input method language jumped mid-session. Typing may look off until restart. Pause and Stop stay available.",
        ),
        InputLanguageDemo::Kept => (
            "Input language changed",
            "Capturing",
            Tone::Ok,
            "Input language change noted. Still writing to this session — typing may look off until restart.",
        ),
        InputLanguageDemo::Idle => (
            "Input language changed",
            "Idle",
            Tone::Muted,
            "Keyboard or input method language changed. Typing may look off until you restart fatfish Owner.",
        ),
    }
}

fn power_save_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.power_save_demo == PowerSaveDemo::Kept {
        (
            "Power save",
            "Info · Demo",
            Tone::Ok,
            "Sample keep-capturing path shown. This Demo does not change power saver, battery saver, or capture.",
        )
    } else {
        (
            "Power save",
            "Demo",
            Tone::Warn,
            "Power saver or battery saver appears on. Keep capturing is Demo presentation only — nothing is written.",
        )
    }
}

fn stop_all_terminal(view: &View<'_>) -> bool {
    view.stop_all_demo == StopAllDemo::Stopped && !view.live_capture() && view.happening != "Paused"
}

fn stop_all_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.stop_all_demo == StopAllDemo::Stopped {
        if view.happening == "Stopping…" {
            return (
                "Stop all",
                "Stopping…",
                Tone::Warn,
                "Stop requested. Waiting for ack. Enroll and the journal stay.",
            );
        }
        if stop_all_terminal(view) {
            return (
                "Stop all",
                "Stopped",
                Tone::Muted,
                "All active capture sessions are stopped. Enroll and the journal are unchanged.",
            );
        }
    }
    if view.stop_all_demo == StopAllDemo::Confirm && !view.live_capture() {
        (
            "Stop all",
            "Confirm",
            Tone::Danger,
            "Stop all active capture sessions? Stops capture only — enroll is not revoked and the journal is not wiped.",
        )
    } else if view.live_capture() {
        (
            "Stop all",
            "Recording",
            Tone::Warn,
            "Stop all will end every active capture session. Enroll and the journal stay as-is. Pause and Stop stay available until you confirm.",
        )
    } else {
        (
            "Stop all",
            "Request",
            Tone::Muted,
            "Stop all active capture sessions in fatfish Owner. Capture only — enroll and journal stay.",
        )
    }
}

fn font_size_kind(view: &View<'_>) -> FontSizeDemo {
    if view.font_size_demo == FontSizeDemo::Kept && view.live_capture() {
        FontSizeDemo::Kept
    } else if view.live_capture() && view.font_size_demo == FontSizeDemo::StopFocus {
        FontSizeDemo::StopFocus
    } else if view.live_capture() {
        FontSizeDemo::Recording
    } else {
        FontSizeDemo::Idle
    }
}

fn font_size_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match font_size_kind(view) {
        FontSizeDemo::StopFocus => (
            "Font size changed",
            "Recording",
            Tone::Warn,
            "Font size jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        FontSizeDemo::Recording => (
            "Font size changed",
            "Recording",
            Tone::Warn,
            "System font size or text scaling jumped mid-session. Text may look off until restart. Pause and Stop stay available.",
        ),
        FontSizeDemo::Kept => (
            "Font size changed",
            "Capturing",
            Tone::Ok,
            "Font size change noted. Still writing to this session — text may look off until restart.",
        ),
        FontSizeDemo::Idle => (
            "Font size changed",
            "Idle",
            Tone::Muted,
            "System font size or text scaling changed. Text may look off until you restart fatfish.",
        ),
    }
}

fn contrast_kind(view: &View<'_>) -> ContrastDemo {
    if view.contrast_demo == ContrastDemo::Kept && view.live_capture() {
        ContrastDemo::Kept
    } else if view.live_capture() && view.contrast_demo == ContrastDemo::StopFocus {
        ContrastDemo::StopFocus
    } else if view.live_capture() {
        ContrastDemo::Recording
    } else {
        ContrastDemo::Idle
    }
}

fn contrast_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match contrast_kind(view) {
        ContrastDemo::StopFocus => (
            "Contrast changed",
            "Recording",
            Tone::Warn,
            "Contrast jumped while capturing. Stop ends capture; Keep capturing dismisses this notice.",
        ),
        ContrastDemo::Recording => (
            "Contrast changed",
            "Recording",
            Tone::Warn,
            "System contrast or high-contrast theme jumped mid-session. UI contrast may look off until restart. Pause and Stop stay available.",
        ),
        ContrastDemo::Kept => (
            "Contrast changed",
            "Capturing",
            Tone::Ok,
            "Contrast change noted. Still writing to this session — UI contrast may look off until restart.",
        ),
        ContrastDemo::Idle => (
            "Contrast changed",
            "Idle",
            Tone::Muted,
            "System contrast or high-contrast theme changed. UI contrast may look off until you restart fatfish.",
        ),
    }
}

fn headphones_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.headphones_demo == HeadphonesDemo::Switched {
        (
            "Headphones connected",
            "Info · Demo",
            Tone::Ok,
            "Sample switch-device path shown. This Demo does not change headphone routing or capture.",
        )
    } else {
        (
            "Headphones connected",
            "Demo",
            Tone::Warn,
            "Wired or USB headphones appear connected. Switch device is Demo fiction only — nothing is written.",
        )
    }
}

fn airplane_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.airplane_demo == AirplaneDemo::Opened {
        (
            "Airplane mode",
            "Info · Demo",
            Tone::Ok,
            "Sample network path shown. This Demo does not change airplane mode, radios, or capture.",
        )
    } else {
        (
            "Airplane mode",
            "Demo",
            Tone::Warn,
            "Airplane or flight mode appears on. Open network is navigation fiction only — nothing is written.",
        )
    }
}

fn journal_empty(view: &View<'_>) -> bool {
    match view.journal_demo {
        JournalDemo::Empty => true,
        JournalDemo::Live => view.hits.is_empty() && view.inspected,
        JournalDemo::Chrome | JournalDemo::Notes => false,
    }
}

fn journal_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if journal_empty(view) {
        if view.forgotten {
            (
                "Capture timeline",
                "Cleared",
                Tone::Ok,
                "Timeline is empty after forget. Nothing retained.",
            )
        } else if matches!(view.journal_demo, JournalDemo::Empty) {
            (
                "Capture timeline",
                "Empty",
                Tone::Muted,
                "No journal rows on this Mac right now.",
            )
        } else {
            (
                "Capture timeline",
                "Empty",
                Tone::Muted,
                "Nothing to inspect yet.",
            )
        }
    } else {
        (
            "Journal",
            "Local",
            Tone::Muted,
            "One capture from this Mac.",
        )
    }
}

fn forget_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.forget_unacked {
        (
            "Forget journal",
            "Forgetting…",
            Tone::Warn,
            "Requested — waiting to clear local journal.",
        )
    } else if view.forgotten {
        (
            "Forget journal",
            "Cleared",
            Tone::Ok,
            if matches!(view.permitted, "Notes" | "TextEdit window") {
                "Journal data cleared. Enrollment remains."
            } else {
                "Journal data cleared."
            },
        )
    } else {
        (
            if view.happening == "Paused" {
                "Forget while paused"
            } else {
                "Forget journal"
            },
            "Confirm",
            Tone::Muted,
            "Clears local journal captures. Cannot undo.",
        )
    }
}

fn offline_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.offline_kind {
        OfflineKind::Denied => match view.denied_demo {
            DeniedDemo::Opening => (
                "Permission denied",
                "Opening…",
                Tone::Warn,
                "Demo only — System Settings is not opened from this plate.",
            ),
            DeniedDemo::Granted => (
                "Permission denied",
                "Granted",
                Tone::Ok,
                "Demo only — Notes permission is not a live gate.",
            ),
            DeniedDemo::Denied => (
                "Permission denied",
                "Denied · Sample",
                Tone::Danger,
                "Notes permission denied. Design fiction only — not a live gate.",
            ),
        },
        OfflineKind::Unreachable => (
            "Owner unavailable",
            "Unreachable",
            Tone::Warn,
            "Owner process is not responding.",
        ),
        OfflineKind::Offline => (
            "Owner unavailable",
            "Offline",
            Tone::Muted,
            "No connection to the local Owner.",
        ),
    }
}

fn session_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.happening == "Blocked" {
        return (
            "Session",
            "Blocked",
            Tone::Danger,
            "Close and reopen this journal.",
        );
    }
    if view.revoke_unacked {
        return (
            "Revoke enrollment",
            "Revoking…",
            Tone::Warn,
            "Requested — waiting for sources to clear.",
        );
    }
    if view.permitted == "revoked" {
        return (
            "Revoke enrollment",
            "None enrolled",
            Tone::Muted,
            "Permission cleared. Forget is separate.",
        );
    }
    if view.start_unacked {
        return (
            "Start capture",
            "Starting…",
            Tone::Warn,
            "Requested — waiting for barrier ack.",
        );
    }
    if view.demo_fail {
        return (
            "Error",
            "Failed: no ack",
            Tone::Danger,
            "No ack. Still capturing.",
        );
    }
    match view.happening {
        "Pausing…" => (
            "Pause",
            "Pause requested",
            Tone::Warn,
            "Requested — waiting for barrier ack.",
        ),
        "Stopping…" => (
            "Stop",
            "Stopping…",
            Tone::Warn,
            "Requested — waiting for barrier ack.",
        ),
        "Recording" => (
            "Capturing",
            "Capturing",
            Tone::Ok,
            if view.journal_available {
                "Journal writing locally."
            } else {
                "journal unavailable"
            },
        ),
        "Paused" => (
            "Paused",
            "Paused",
            Tone::Ok,
            "Barrier confirmed. Resume, or forget what was kept.",
        ),
        "Stopped" => ("Session", "Stopped", Tone::Muted, "Stop completed."),
        "Pause failed" => (
            "Error",
            "Failed: no ack",
            Tone::Danger,
            "No ack. Still capturing.",
        ),
        "Idle" if matches!(view.permitted, "Notes" | "TextEdit window") => (
            "Start capture",
            "Ready",
            Tone::Muted,
            "Enrollment confirmed. Ready when you are.",
        ),
        _ => (
            "Enroll",
            "None enrolled",
            Tone::Muted,
            if view.journal_available {
                "No sources yet. Enroll Notes to begin. Chrome stays design-only."
            } else {
                "journal unavailable"
            },
        ),
    }
}

fn body(view: &View<'_>, enrolled: bool, source: &str, page: &mut String) {
    match screen(view) {
        Screen::Home if enrolled => {
            page.push_str("<div class=source>");
            page.push_str(NOTES);
            page.push_str(&esc(source));
            page.push_str("</div>");
            return;
        }
        Screen::Context => {
            context_body(view, page);
            return;
        }
        Screen::Storage => {
            page.push_str("<div class=kv><span class=k>Used</span><span>1.4 / 8 GiB<span class=tag>Demo</span></span></div>");
            page.push_str("<div class=kv><span class=k>Keep context</span><span>30 days<span class=tag>Demo</span></span></div>");
            return;
        }
        Screen::Journal => {
            journal_body(view, page);
            return;
        }
        Screen::Sources => {
            sources_body(enrolled, source, page);
            return;
        }
        Screen::Offline if matches!(view.offline_kind, OfflineKind::Denied) => {
            page.push_str("<div class=source>");
            page.push_str(NOTES);
            page.push_str("<span>Notes<small>");
            page.push_str(match view.denied_demo {
                DeniedDemo::Granted => "Accessibility on",
                _ => "Needs Accessibility",
            });
            page.push_str("</small></span></div>");
            return;
        }
        Screen::Settings => {
            settings_body(view, page);
            return;
        }
        Screen::About => {
            about_body(view, page);
            return;
        }
        Screen::Help => {
            help_body(page);
            return;
        }
        Screen::Quit => {
            kv(
                page,
                "Owner UI",
                if view.closed {
                    "Closed"
                } else if view.quit_demo == QuitDemo::Quit {
                    "Demo"
                } else {
                    "Closes on confirm"
                },
            );
            kv(page, "Enroll", "Stays");
            kv(page, "Journal", "Stays");
            return;
        }
        Screen::Update => {
            update_body(view, page);
            return;
        }
        Screen::Shortcuts => {
            shortcuts_body(view, page);
            return;
        }
        Screen::Welcome => {
            welcome_body(view, page);
            return;
        }
        Screen::Account => {
            account_body(view, page);
            return;
        }
        Screen::Privacy => {
            privacy_body(view, page);
            return;
        }
        Screen::Restart => {
            if view.live_capture() && !view.restarting {
                page.push_str("<p class=line>Recording active · capture stops before restart.</p>");
            }
            return;
        }
        Screen::Search => {
            search_body(view, page);
            return;
        }
        Screen::Sync => {
            sync_body(view, page);
            return;
        }
        Screen::Export => {
            export_body(view, page);
            return;
        }
        Screen::Cache => {
            if view.live_capture() && !view.clearing {
                page.push_str("<p class=line>Recording active · capture stops before clear.</p>");
            } else if !view.clearing {
                page.push_str("<p class=line>Temp stamps only · journal not forgotten.</p>");
            }
            return;
        }
        Screen::Notify => {
            notify_body(view, page);
            return;
        }
        Screen::Interrupted => {
            kv(page, "Recorder", "Stopped unexpectedly");
            kv(page, "Journal", "Partials may remain");
            kv(page, "Enroll", "Unchanged");
            return;
        }
        Screen::Unenroll => {
            if view.live_capture() && !view.revoke_unacked {
                page.push_str(
                    "<p class=line>Recording active · capture stops before unenroll.</p>",
                );
            }
            unenroll_body(page);
            return;
        }
        Screen::Battery => {
            kv(page, "Battery", "Low · Demo");
            kv(
                page,
                "Capture",
                if view.live_capture() {
                    "Recording · Demo"
                } else {
                    "Idle or at risk"
                },
            );
            kv(page, "Enroll", "Unchanged");
            return;
        }
        Screen::Releases => {
            page.push_str(
                "<div class=empty><b>Nothing here yet</b><br>When notes land, they'll show here. Demo only.</div>",
            );
            return;
        }
        Screen::Diagnostics => {
            diagnostics_body(view, page);
            return;
        }
        Screen::Backup => {
            backup_body(view, page);
            return;
        }
        Screen::History => {
            history_body(view, page);
            return;
        }
        Screen::Contact => {
            contact_body(view, page);
            return;
        }
        Screen::Disk => {
            disk_body(view, page);
            return;
        }
        Screen::Rate => {
            rate_body(view, page);
            return;
        }
        Screen::Migrate => {
            migrate_body(view, page);
            return;
        }
        Screen::A11y => {
            a11y_body(view, page);
            return;
        }
        Screen::Failed => {
            failed_body(view, page);
            return;
        }
        Screen::Pending => {
            pending_body(view, page);
            return;
        }
        Screen::WhatsNew => {
            whatsnew_body(view, page);
            return;
        }
        Screen::Feedback => {
            feedback_body(page);
            return;
        }
        Screen::Reconnect => {
            if reconnect_kind(view) != ReconnectDemo::Restored {
                page.push_str("<div class=pulse aria-hidden=true></div>");
            }
            return;
        }
        Screen::Crash => {
            kv(page, "Journal", "Stays unless you Forget");
            kv(page, "Enroll", "Unchanged");
            return;
        }
        Screen::SignOut => {
            if view.live_capture() && view.signout_demo != SignOutDemo::SigningOut {
                page.push_str(
                    "<p class=line>Recording active · capture stops before sign out.</p>",
                );
            }
            kv(page, "Journal", "Stays until clear / Forget");
            kv(page, "Account", "This device");
            return;
        }
        Screen::Login => {
            page.push_str("<div class=pref><span><b>Launch Owner at login</b><small>Applies on next sign-in · Demo</small></span>");
            switch(
                page,
                if view.login_on {
                    "/login?q=off"
                } else {
                    "/login?q=on"
                },
                view.login_on,
            );
            page.push_str("</div>");
            return;
        }
        Screen::Mic => return,
        Screen::Suspend => {
            kv(page, "Journal", "Stays unless you Forget");
            kv(page, "Enroll", "Unchanged");
            return;
        }
        Screen::Wipe => {
            if view.live_capture() && view.wipe_demo != WipeDemo::Wiping {
                page.push_str("<p class=line>Recording active · capture stops before wipe.</p>");
            }
            let cleared = view.wipe_demo == WipeDemo::Wiped && !view.live_capture();
            kv(
                page,
                "Journal",
                if cleared {
                    "Cleared on this device"
                } else {
                    "Clears on confirm"
                },
            );
            kv(
                page,
                "Cache",
                if cleared {
                    "Cleared on this device"
                } else {
                    "Clears on confirm"
                },
            );
            kv(page, "Enroll", "Stays");
            return;
        }
        Screen::Quiet => {
            page.push_str("<div class=pref><span><b>Quiet hours</b><small>22:00 – 07:00 · Demo</small></span>");
            switch(
                page,
                if view.quiet_on {
                    "/quiet?q=off"
                } else {
                    "/quiet?q=on"
                },
                view.quiet_on,
            );
            page.push_str("</div>");
            return;
        }
        Screen::Display => return,
        Screen::Thermal => return,
        Screen::Rename => {
            if view.rename_demo == RenameDemo::Done && !view.live_capture() {
                page.push_str("<p class=line>This Owner is now “");
                page.push_str(&esc(view.device_name));
                page.push_str("”.</p>");
            } else if view.rename_demo == RenameDemo::Confirm && !view.live_capture() {
                page.push_str("<p class=line>from “");
                page.push_str(&esc(view.device_name));
                page.push_str("” to “");
                page.push_str(&esc(view.rename_draft));
                page.push_str("”.</p>");
            }
            if view.rename_demo != RenameDemo::Done || view.live_capture() {
                page.push_str("<form method=post action=/rename id=rename>");
                page.push_str("<input class=field name=q value=\"");
                page.push_str(&esc(view.rename_draft));
                page.push_str("\" aria-label=\"Device name\"");
                if view.rename_demo == RenameDemo::Confirm {
                    page.push_str(" disabled");
                }
                page.push_str("></form>");
            }
            return;
        }
        Screen::ExportDone => return,
        Screen::Permission => return,
        Screen::UpdateInstall => {
            if view.update_install_demo == UpdateInstallDemo::Installing {
                page.push_str("<div class=bar role=progressbar aria-valuemin=0 aria-valuemax=100 aria-valuenow=62 aria-label=\"Update progress\"><i></i></div>");
                page.push_str("<p class=line>62% · about a minute left · Demo</p>");
            }
            return;
        }
        Screen::Share => {
            page.push_str("<div class=box title=\"https://owner.example/s/8f3k-demo\">https://owner.example/s/8f3k-demo</div>");
            return;
        }
        Screen::Archive => return,
        Screen::Locked => return,
        Screen::SourceGone => return,
        Screen::DiagnosticsReport => {
            page.push_str("<pre class=report>Owner diagnostics (sample)\nbuild: 0.4.2-demo\nplatform: linux\nsession: idle\nenroll: ok\njournal: ~/Documents/Owner/journal\nlast_error: none\nnote: fiction only — no upload</pre>");
            return;
        }
        Screen::Move => {
            kv(page, "Journal", &esc(view.journal_path));
            kv(page, "Enroll", "Stays");
            return;
        }
        Screen::Timezone => return,
        Screen::ExportFailed => return,
        Screen::Clipboard => return,
        Screen::ResetSettings => {
            kv(
                page,
                "Journal",
                if view.reset_settings_demo == ResetSettingsDemo::Reset && !view.live_capture() {
                    "Unchanged"
                } else {
                    "Stays"
                },
            );
            kv(page, "Enroll", "Stays");
            return;
        }
        Screen::Language => return,
        Screen::Metered => return,
        Screen::DeviceBusy => return,
        Screen::Appearance => return,
        Screen::Vpn => return,
        Screen::FocusAssist => return,
        Screen::ClearRecent => {
            let cleared =
                view.clear_recent_demo == ClearRecentDemo::Cleared && !view.live_capture();
            kv(
                page,
                "Recent list",
                if cleared {
                    "Cleared"
                } else {
                    "Clears on confirm"
                },
            );
            kv(page, "Journal", "Stays");
            kv(page, "Enroll", "Stays");
            return;
        }
        Screen::ForgetDevice => {
            let forgotten = view.device_forgotten && !view.live_capture();
            kv(
                page,
                "Device list",
                if forgotten {
                    "Forgotten"
                } else {
                    "Removes on confirm"
                },
            );
            kv(page, "Journal", "Stays");
            kv(page, "Enroll", "Stays");
            return;
        }
        Screen::Locale => return,
        Screen::LowMemory => return,
        Screen::Sharing => return,
        Screen::RemoveEnroll => {
            let removed = view.enroll_removed && !view.live_capture();
            kv(
                page,
                "This enroll",
                if removed {
                    "Removed"
                } else {
                    "Removes on confirm"
                },
            );
            kv(page, "Other sources", "Stay");
            kv(page, "Journal", "Stays");
            return;
        }
        Screen::Scale => return,
        Screen::Bluetooth => return,
        Screen::ExtDisplay => return,
        Screen::PauseAll => {
            let paused = view.pause_all_demo == PauseAllDemo::Paused && !view.live_capture();
            kv(
                page,
                "Capture",
                if paused {
                    "Paused"
                } else if view.pause_all_demo == PauseAllDemo::Paused {
                    "Pausing"
                } else {
                    "Pauses on confirm"
                },
            );
            kv(page, "Enroll", "Stays");
            kv(page, "Journal", "Stays");
            return;
        }
        Screen::Orientation => return,
        Screen::Printer => return,
        Screen::Hotspot => return,
        Screen::NightLight => return,
        Screen::InputLanguage => return,
        Screen::PowerSave => return,
        Screen::ResumeAll => {
            let resumed = view.resume_all_demo == ResumeAllDemo::Resumed && view.live_capture();
            kv(
                page,
                "Capture",
                if resumed {
                    "Recording"
                } else if view.resume_all_demo == ResumeAllDemo::Resumed {
                    "Resuming"
                } else {
                    "Resumes on confirm"
                },
            );
            kv(page, "Enroll", "Stays");
            return;
        }
        Screen::StopAll => {
            let stopped = stop_all_terminal(view);
            kv(
                page,
                "Capture",
                if stopped {
                    "Stopped"
                } else if view.stop_all_demo == StopAllDemo::Stopped {
                    "Stopping"
                } else {
                    "Stops on confirm"
                },
            );
            kv(page, "Enroll", "Stays");
            kv(page, "Journal", "Stays");
            return;
        }
        Screen::FontSize => return,
        Screen::Contrast => return,
        Screen::Headphones => return,
        Screen::Airplane => return,
        Screen::Forget | Screen::Offline | Screen::Stopped | Screen::Home => return,
        Screen::Session => {}
    }
    if view.happening == "Idle" && !enrolled {
        page.push_str("<div class=empty>Nothing enrolled</div>");
        return;
    }
    if !view.demo_fail && view.happening == "Recording" && !view.start_unacked {
        page.push_str("<div class=strip id=capture-strip>");
        page.push_str(NOTES);
        page.push_str("Notes<span class=when>04:12<span class=tag>Demo</span></span></div>");
        return;
    }
    if !view.demo_fail && view.start_unacked {
        page.push_str("<div class=source>");
        page.push_str(NOTES);
        page.push_str(&esc(source));
        page.push_str("</div>");
        return;
    }
    if view.revoke_unacked || view.permitted == "revoked" || view.happening == "Idle" {
        page.push_str("<div class=source>");
        page.push_str(NOTES);
        page.push_str("<span>");
        page.push_str(&esc(source));
        if view.happening == "Idle" && !enrolled {
            page.push_str("<small>Open note body text</small>");
        }
        page.push_str("</span>");
        if view.revoke_unacked {
            page.push_str("<span class=st>Revoking…</span>");
        } else if view.permitted == "revoked" {
            page.push_str("<span class=\"st done\">Revoked</span>");
        }
        page.push_str("</div>");
    }
}

fn actions(view: &View<'_>, enrolled: bool, page: &mut String) {
    page.push_str("<div class=actions>");
    match screen(view) {
        Screen::Home => {
            if enrolled {
                action(page, "/start", "Start capture", true, "primary");
            } else {
                action(
                    page,
                    "/enroll",
                    "Enroll sources",
                    view.journal_available,
                    "primary",
                );
            }
        }
        Screen::Context => {
            if view.hits.is_empty() && view.inspected && !enrolled {
                action(
                    page,
                    "/enroll",
                    "Enroll sources",
                    view.journal_available,
                    "primary",
                );
            } else {
                page.push_str("<form class=search method=get action=/inspect>");
                page.push_str("<input type=hidden name=q value=\"\">");
                page.push_str("<button type=submit class=primary>Open journal</button></form>");
            }
        }
        Screen::Storage => {
            action(page, "/storage", "Manage storage", false, "primary");
            action(page, "/home", "Return home", true, "quiet");
        }
        Screen::Stopped => {
            action(page, "/home", "Return home", true, "primary");
            if !view.forgotten {
                action(
                    page,
                    "/forget-confirm",
                    "Forget journal",
                    view.journal_available,
                    "quiet",
                );
            }
        }
        Screen::Journal => {
            if journal_empty(view) {
                if view.forgotten {
                    action(page, "/home", "Return home", true, "primary");
                } else if enrolled {
                    action(page, "/start", "Start capture", true, "primary");
                } else {
                    action(
                        page,
                        "/enroll",
                        "Enroll Notes",
                        view.journal_available,
                        "primary",
                    );
                }
            } else {
                action(page, "/context", "Back to glance", true, "primary");
            }
        }
        Screen::Forget => {
            if view.forget_unacked {
                action(page, "/poll", "Waiting…", false, "warn");
            } else if view.forgotten {
                action(page, "/home", "Return home", true, "primary");
            } else {
                action(
                    page,
                    "/forget",
                    "Forget forever",
                    view.journal_available,
                    "danger",
                );
                action(page, "/cancel", "Cancel", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::Settings | Screen::About => {
            action(page, "/home", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Help => {
            action(page, "/help?q=docs", "Open docs", false, "primary");
            action(page, "/home", "Done", true, "quiet");
            paused_stop(view, page);
        }
        Screen::Quit => {
            if view.closed {
                action(page, "/close", "Waiting…", false, "quiet");
            } else if view.quit_demo == QuitDemo::Quit {
                action(page, "/home", "Done", true, "primary");
            } else {
                if view.live_capture() {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
                match view.quit_demo {
                    QuitDemo::Confirm => {
                        action(
                            page,
                            "/quit?q=go",
                            if view.live_capture() {
                                "Quit &amp; stop"
                            } else {
                                "Quit"
                            },
                            true,
                            "danger",
                        );
                        action(page, "/quit", "Cancel", true, "quiet");
                    }
                    QuitDemo::Request | QuitDemo::Quit => {
                        action(page, "/quit?q=ask", "Quit", true, "danger");
                        action(
                            page,
                            if view.live_capture() {
                                "/session"
                            } else {
                                "/home"
                            },
                            "Cancel",
                            true,
                            "quiet",
                        );
                    }
                }
            }
        }
        Screen::Update => match view.update_demo {
            UpdateDemo::Installing => {
                action(page, "/update?q=current", "Installing…", true, "quiet")
            }
            UpdateDemo::Current => action(page, "/home", "Done", true, "primary"),
            UpdateDemo::Available => {
                action(
                    page,
                    "/update?q=installing",
                    "Install Demo",
                    true,
                    "primary",
                );
                action(page, "/home", "Later", true, "quiet");
            }
        },
        Screen::Shortcuts => action(page, "/home", "Done", true, "primary"),
        Screen::Welcome => match welcome_kind(view) {
            WelcomeDemo::Enrolling => action(page, "/welcome", "Waiting…", false, "quiet"),
            WelcomeDemo::Ready => {
                action(page, "/start", "Start capture", enrolled, "primary");
            }
            WelcomeDemo::Welcome => {
                action(
                    page,
                    "/enroll",
                    "Enroll Notes",
                    view.journal_available,
                    "primary",
                );
                action(page, "/home", "Skip for now", true, "quiet");
            }
        },
        Screen::Account => {
            match view.account_demo {
                AccountDemo::SignedOut => action(page, "/account", "Sign in Demo", true, "primary"),
                AccountDemo::ThisMac => action(page, "/home", "Done", true, "primary"),
            }
            paused_stop(view, page);
        }
        Screen::Privacy => {
            action(page, "/home", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Restart => {
            if view.restarting {
                action(page, "/restart?q=go", "Waiting…", false, "quiet");
            } else if view.live_capture() {
                action(page, "/restart?q=go", "Restart &amp; stop", true, "danger");
                action(page, "/session", "Cancel", true, "quiet");
            } else {
                action(page, "/restart?q=go", "Restart", true, "danger");
                action(page, "/home", "Cancel", true, "quiet");
            }
        }
        Screen::Search => {
            match view.search_demo {
                SearchDemo::EmptyQuery => {
                    action(page, "/journal", "Browse journal", true, "primary")
                }
                SearchDemo::NoMatches => {
                    action(page, "/search?q=empty", "Clear search", true, "primary")
                }
            }
            paused_stop(view, page);
        }
        Screen::Sync => {
            match view.sync_demo {
                SyncDemo::Syncing => action(page, "/sync", "Cancel Demo", true, "quiet"),
                SyncDemo::Offline => action(page, "/sync", "Try again Demo", true, "primary"),
                SyncDemo::Current => {
                    action(page, "/sync?q=syncing", "Sync now Demo", true, "primary")
                }
            }
            if view.sync_demo != SyncDemo::Syncing {
                action(page, "/home", "Close", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::Export => {
            match view.export_demo {
                ExportDemo::Exporting => action(page, "/export", "Cancel Demo", true, "quiet"),
                ExportDemo::Exported => action(page, "/home", "Done", true, "primary"),
                ExportDemo::Ready => {
                    action(page, "/export?q=exporting", "Export Demo", true, "primary");
                    action(page, "/home", "Cancel", true, "quiet");
                }
            }
            paused_stop(view, page);
        }
        Screen::Cache => {
            if view.clearing {
                action(page, "/cache?q=go", "Waiting…", false, "quiet");
            } else if view.live_capture() {
                action(page, "/cache?q=go", "Clear &amp; stop", true, "danger");
                action(page, "/session", "Cancel", true, "quiet");
            } else {
                action(page, "/cache?q=go", "Clear cache", true, "danger");
                action(page, "/home", "Cancel", true, "quiet");
            }
        }
        Screen::Notify => {
            action(page, "/home", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Interrupted => {
            action(page, "/start", "Resume", enrolled, "primary");
            action(page, "/start", "Start again", enrolled, "quiet");
            action(page, "/stop", "Stop", !view.closed, "quiet");
        }
        Screen::Unenroll => {
            if view.revoke_unacked {
                action(page, "/poll", "Waiting…", false, "warn");
            } else if view.live_capture() {
                action(
                    page,
                    "/unenroll?q=go",
                    "Unenroll &amp; stop",
                    true,
                    "danger",
                );
                action(page, "/session", "Cancel", true, "quiet");
            } else {
                action(page, "/unenroll?q=go", "Unenroll", true, "danger");
                action(page, "/home", "Cancel", true, "quiet");
            }
        }
        Screen::Battery => {
            action(page, "/pause", "Pause recommended", true, "primary");
            action(
                page,
                if view.live_capture() {
                    "/session"
                } else {
                    "/home"
                },
                "Dismiss",
                true,
                "quiet",
            );
            recording_controls(view, page);
        }
        Screen::Releases => action(page, "/home", "Done", true, "primary"),
        Screen::Diagnostics => {
            match view.diagnostics_demo {
                DiagnosticsDemo::Running => {
                    action(page, "/diagnostics", "Cancel Demo", true, "quiet")
                }
                DiagnosticsDemo::Pass => action(page, "/home", "Done", true, "quiet"),
                DiagnosticsDemo::Ready => {
                    action(page, "/diagnostics?q=running", "Run Demo", true, "primary");
                    action(page, "/home", "Close", true, "quiet");
                }
            }
            paused_stop(view, page);
        }
        Screen::Backup => {
            if view.live_capture() {
                action(page, "/backup?q=go", "Backup &amp; stop", true, "danger");
                action(page, "/pause", "Pause", true, "quiet");
                action(page, "/stop", "Stop", !view.stop_completed, "danger");
                action(page, "/session", "Cancel", true, "quiet");
            } else if view.backup_demo == BackupDemo::Backing {
                action(page, "/backup?q=go", "Waiting…", false, "quiet");
            } else if view.backup_demo == BackupDemo::Done {
                action(page, "/home", "Done", true, "quiet");
                action(page, "/home", "Close", true, "quiet");
            } else {
                action(page, "/backup?q=go", "Backup Demo", true, "primary");
                action(page, "/home", "Later", true, "quiet");
                paused_stop(view, page);
            }
        }
        Screen::History => {
            match history_kind(view) {
                HistoryDemo::Enroll => action(
                    page,
                    "/enroll",
                    "Enroll Notes",
                    view.journal_available,
                    "primary",
                ),
                HistoryDemo::Empty => action(
                    page,
                    "/start",
                    "Start capture",
                    enrolled && view.journal_available,
                    "primary",
                ),
            }
            action(page, "/home", "Close", true, "quiet");
            paused_stop(view, page);
        }
        Screen::Contact => {
            match view.contact_demo {
                ContactDemo::Compose => {
                    action(page, "/contact?q=sent", "Send Demo", true, "primary");
                    action(page, "/home", "Cancel", true, "quiet");
                }
                ContactDemo::Sent => {
                    action(page, "/home", "Done", true, "quiet");
                    action(page, "/home", "Close", true, "quiet");
                }
                ContactDemo::Ready => {
                    action(page, "/contact?q=compose", "Compose Demo", true, "primary");
                    action(page, "/home", "Cancel", true, "quiet");
                }
            }
            paused_stop(view, page);
        }
        Screen::Disk => {
            if view.live_capture() {
                action(page, "/disk?q=go", "Free &amp; stop", true, "danger");
                action(page, "/pause", "Pause", true, "quiet");
                action(page, "/stop", "Stop", !view.stop_completed, "danger");
                action(page, "/session", "Cancel", true, "quiet");
            } else if view.disk_demo == DiskDemo::Freeing {
                action(page, "/disk?q=go", "Waiting…", false, "quiet");
            } else if view.disk_demo == DiskDemo::Freed {
                action(page, "/home", "Done", true, "quiet");
            } else {
                action(page, "/disk?q=go", "Free space Demo", true, "primary");
                action(page, "/home", "Later", true, "quiet");
                paused_stop(view, page);
            }
        }
        Screen::Rate => {
            match view.rate_demo {
                RateDemo::Waiting => action(page, "/rate", "Waiting…", false, "quiet"),
                RateDemo::Clear => action(page, "/home", "Done", true, "quiet"),
                RateDemo::Limited => {
                    action(page, "/rate?q=waiting", "Wait Demo", true, "primary");
                    action(page, "/home", "Dismiss", true, "quiet");
                }
            }
            paused_stop(view, page);
        }
        Screen::Migrate => {
            match view.migrate_demo {
                MigrateDemo::Ready => {
                    action(
                        page,
                        "/migrate?q=migrating",
                        "Migrate Demo",
                        true,
                        "primary",
                    );
                    action(page, "/home", "Later", true, "quiet");
                }
                MigrateDemo::Migrating => action(page, "/migrate", "Waiting…", false, "quiet"),
                MigrateDemo::Migrated => action(page, "/home", "Done", true, "primary"),
            }
            paused_stop(view, page);
        }
        Screen::A11y => {
            match view.a11y_demo {
                A11yDemo::Tips => {
                    action(page, "/a11y?q=motion", "Apply Demo", true, "primary");
                    action(page, "/home", "Dismiss", true, "quiet");
                }
                A11yDemo::Motion | A11yDemo::Contrast => {
                    action(page, "/home", "Done", true, "primary")
                }
            }
            paused_stop(view, page);
        }
        Screen::Failed => match failed_kind(view) {
            FailedDemo::Retrying => {
                action(page, "/failed?q=retry", "Waiting…", false, "quiet");
                if view.live_capture() {
                    action(page, "/pause", "Pause", true, "quiet");
                }
                action(page, "/stop", "Stop", !view.stop_completed, "danger");
            }
            FailedDemo::Live => {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "danger");
            }
            FailedDemo::Stopped => action(page, "/home", "Done", true, "quiet"),
            FailedDemo::Failed => {
                action(page, "/failed?q=retry", "Retry", true, "primary");
                if view.live_capture() {
                    action(page, "/pause", "Pause", true, "quiet");
                }
                action(page, "/stop", "Stop", !view.stop_completed, "danger");
            }
        },
        Screen::Pending => match view.pending_demo {
            PendingDemo::Pending => action(page, "/pending?q=cancelled", "Cancel", true, "quiet"),
            PendingDemo::Confirmed => action(page, "/start", "Start capture", enrolled, "primary"),
            PendingDemo::Cancelled => action(page, "/home", "Done", true, "quiet"),
        },
        Screen::WhatsNew => {
            action(page, "/home", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Feedback => {
            match view.feedback_demo {
                FeedbackDemo::Compose => {
                    action(page, "/feedback?q=sent", "Send (Demo)", true, "primary");
                    action(page, "/home", "Cancel", true, "quiet");
                }
                FeedbackDemo::Sent => action(page, "/home", "Done", true, "primary"),
            }
            paused_stop(view, page);
        }
        Screen::Reconnect => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match reconnect_kind(view) {
                ReconnectDemo::Restored => action(page, "/session", "Done", true, "quiet"),
                _ => action(page, "/reconnect?q=go", "Dismiss", true, "quiet"),
            }
        }
        Screen::Crash => match crash_kind(view) {
            CrashDemo::Resumed | CrashDemo::Started => {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            CrashDemo::DiscardConfirm => {
                action(page, "/crash?q=go", "Discard", true, "danger");
                action(page, "/crash", "Cancel", true, "quiet");
            }
            CrashDemo::Discarded => action(page, "/home", "Done", true, "quiet"),
            CrashDemo::Offer => {
                action(page, "/crash?q=resume", "Resume", true, "primary");
                action(page, "/crash?q=again", "Start again", true, "quiet");
                action(page, "/crash?q=discard", "Discard", true, "quiet");
            }
        },
        Screen::SignOut => {
            if view.signout_demo == SignOutDemo::SigningOut && !view.live_capture() {
                action(page, "/signout?q=go", "Waiting…", false, "quiet");
            } else if view.signout_demo == SignOutDemo::SignedOut && !view.live_capture() {
                action(page, "/home", "Done", true, "quiet");
            } else if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                action(page, "/signout?q=go", "Sign out &amp; stop", true, "danger");
                action(page, "/session", "Cancel", true, "quiet");
            } else {
                action(page, "/signout?q=go", "Sign out", true, "danger");
                action(page, "/home", "Cancel", true, "quiet");
            }
        }
        Screen::Login => {
            action(page, "/login?q=done", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Mic => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match mic_kind(view) {
                MicDemo::Unmuted if !view.live_capture() => {
                    action(page, "/session", "Done", true, "quiet")
                }
                _ => {
                    action(
                        page,
                        "/mic?q=unmute",
                        "Unmute",
                        true,
                        if view.live_capture() {
                            "quiet"
                        } else {
                            "primary"
                        },
                    );
                    action(page, "/mic?q=go", "Dismiss", true, "quiet");
                }
            }
        }
        Screen::Suspend => match suspend_kind(view) {
            SuspendDemo::Resumed | SuspendDemo::Started => {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            SuspendDemo::DiscardConfirm => {
                action(page, "/suspend?q=go", "Discard", true, "danger");
                action(page, "/suspend", "Cancel", true, "quiet");
            }
            SuspendDemo::Discarded => action(page, "/home", "Done", true, "quiet"),
            SuspendDemo::Offer => {
                action(page, "/suspend?q=resume", "Resume", true, "primary");
                action(page, "/suspend?q=again", "Start again", true, "quiet");
                action(page, "/suspend?q=discard", "Discard", true, "quiet");
            }
        },
        Screen::Wipe => {
            if view.wipe_demo == WipeDemo::Wiping && !view.live_capture() {
                action(page, "/wipe?q=go", "Waiting…", false, "quiet");
            } else if view.wipe_demo == WipeDemo::Wiped && !view.live_capture() {
                action(page, "/home", "Done", true, "quiet");
            } else if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                action(page, "/wipe?q=go", "Wipe &amp; stop", true, "danger");
                action(page, "/session", "Cancel", true, "quiet");
            } else {
                action(page, "/wipe?q=go", "Wipe", true, "danger");
                action(page, "/home", "Cancel", true, "quiet");
            }
        }
        Screen::Quiet => {
            action(page, "/quiet?q=done", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Display => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match display_kind(view) {
                DisplayDemo::Recording => {
                    action(page, "/display?q=go", "Keep capturing", true, "quiet")
                }
                DisplayDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                DisplayDemo::Idle => action(page, "/home", "Dismiss", true, "primary"),
            }
        }
        Screen::Thermal => {
            if view.thermal_demo == ThermalDemo::Noted {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/thermal?q=noted", "Dismiss", true, "primary");
            }
            paused_stop(view, page);
        }
        Screen::Rename => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.rename_demo {
                RenameDemo::Done if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                RenameDemo::Confirm => {
                    action(page, "/rename?q=go", "Confirm rename", true, "primary");
                    action(page, "/rename", "Cancel", true, "quiet");
                }
                _ => {
                    page.push_str("<button type=submit form=rename class=primary>Rename</button>");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Permission => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                action(page, "/settings", "Open settings", true, "quiet");
                action(page, "/session", "Dismiss", true, "quiet");
            } else {
                action(page, "/settings", "Open settings", true, "primary");
                action(page, "/home", "Dismiss", true, "quiet");
            }
        }
        Screen::UpdateInstall => {
            if view.update_install_demo == UpdateInstallDemo::Ready {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
            }
            paused_stop(view, page);
        }
        Screen::Share => {
            action(
                page,
                "/share?q=copied",
                if view.share_demo == ShareDemo::Copied {
                    "Copied"
                } else {
                    "Copy"
                },
                true,
                "primary",
            );
            action(page, "/home", "Done", true, "quiet");
            paused_stop(view, page);
        }
        Screen::Archive => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.archive_demo {
                ArchiveDemo::Archived if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                ArchiveDemo::Confirm => {
                    if view.live_capture() {
                        action(page, "/archive?q=go", "Archive &amp; stop", true, "danger");
                    } else {
                        action(page, "/archive?q=go", "Archive", true, "danger");
                    }
                    action(page, "/archive", "Cancel", true, "quiet");
                }
                _ => {
                    action(page, "/archive?q=ask", "Archive", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Locked => match view.locked_demo {
            LockedDemo::DiscardConfirm if !view.live_capture() => {
                action(page, "/locked?q=go", "Discard", true, "danger");
                action(page, "/locked", "Cancel", true, "quiet");
            }
            LockedDemo::Discarded if !view.live_capture() => {
                action(page, "/home", "Done", true, "quiet")
            }
            _ if view.live_capture()
                || matches!(view.locked_demo, LockedDemo::Resume | LockedDemo::Again) =>
            {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            _ => {
                action(page, "/locked?q=resume", "Resume", true, "primary");
                action(page, "/locked?q=again", "Start again", true, "quiet");
                action(page, "/locked?q=discard", "Discard", true, "quiet");
            }
        },
        Screen::SourceGone => {
            if view.live_capture() {
                if view.source_gone_demo == SourceGoneDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
                action(page, "/sources", "Open sources", true, "quiet");
                action(page, "/session", "Dismiss", true, "quiet");
            } else {
                action(page, "/sources", "Open sources", true, "primary");
                action(page, "/home", "Dismiss", true, "quiet");
            }
        }
        Screen::DiagnosticsReport => {
            if view.diagnostics_report_demo == DiagnosticsReportDemo::Sent {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(
                    page,
                    "/diagnosticsdemo?q=copied",
                    "Copy report",
                    true,
                    "quiet",
                );
                action(
                    page,
                    "/diagnosticsdemo?q=sent",
                    "Send diagnostics",
                    true,
                    "quiet",
                );
            }
            paused_stop(view, page);
        }
        Screen::Move => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.move_demo {
                MoveDemo::Moved if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                MoveDemo::Confirm => {
                    if view.live_capture() {
                        action(page, "/move?q=go", "Move &amp; stop", true, "danger");
                    } else {
                        action(page, "/move?q=go", "Move", true, "danger");
                    }
                    action(page, "/move", "Cancel", true, "quiet");
                }
                _ => {
                    action(page, "/move?q=ask", "Move", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Timezone => {
            if view.live_capture() {
                if timezone_kind(view) == TimezoneDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match timezone_kind(view) {
                TimezoneDemo::Recording | TimezoneDemo::StopFocus => {
                    action(page, "/timezone?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                TimezoneDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                TimezoneDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::ExportFailed => {
            if view.export_failed_demo == ExportFailedDemo::Retried {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/exportfailed?q=retry", "Retry", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::Clipboard => {
            if view.clipboard_demo == ClipboardDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/settings", "Open settings", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::ResetSettings => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.reset_settings_demo {
                ResetSettingsDemo::Reset if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                ResetSettingsDemo::Confirm => {
                    if view.live_capture() {
                        action(
                            page,
                            "/resetsettings?q=go",
                            "Reset &amp; stop",
                            true,
                            "danger",
                        );
                    } else {
                        action(page, "/resetsettings?q=go", "Reset", true, "danger");
                    }
                    action(page, "/resetsettings", "Cancel", true, "quiet");
                }
                _ => {
                    action(page, "/resetsettings?q=ask", "Reset", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Language => {
            if view.live_capture() {
                if language_kind(view) == LanguageDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match language_kind(view) {
                LanguageDemo::Recording | LanguageDemo::StopFocus => {
                    action(page, "/language?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                LanguageDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                LanguageDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::Appearance => {
            if view.live_capture() {
                if appearance_kind(view) == AppearanceDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match appearance_kind(view) {
                AppearanceDemo::Recording | AppearanceDemo::StopFocus => {
                    action(page, "/appearance?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                AppearanceDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                AppearanceDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::Vpn => {
            if view.vpn_demo == VpnDemo::More {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/vpn?q=more", "Learn more", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::FocusAssist => {
            if view.focus_assist_demo == FocusAssistDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/settings", "Open settings", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::ForgetDevice => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.forget_device_demo {
                ForgetDeviceDemo::Forgotten if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                ForgetDeviceDemo::Confirm => {
                    if view.live_capture() {
                        action(
                            page,
                            "/forgetdevice?q=go",
                            "Forget &amp; stop",
                            true,
                            "danger",
                        );
                    } else {
                        action(page, "/forgetdevice?q=go", "Forget", true, "danger");
                    }
                    action(page, "/forgetdevice", "Cancel", true, "quiet");
                }
                _ => {
                    action(page, "/forgetdevice?q=ask", "Forget", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Locale => {
            if view.live_capture() {
                if locale_kind(view) == LocaleDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match locale_kind(view) {
                LocaleDemo::Recording | LocaleDemo::StopFocus => {
                    action(page, "/locale?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                LocaleDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                LocaleDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::LowMemory => {
            if view.low_memory_demo == LowMemoryDemo::Freed {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/lowmemory?q=free", "Free memory", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::Sharing => {
            if view.screen_sharing_demo == ScreenSharingDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/sources", "Open apps", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::RemoveEnroll => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.remove_enroll_demo {
                RemoveEnrollDemo::Removed if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                RemoveEnrollDemo::Confirm => {
                    if view.live_capture() {
                        action(
                            page,
                            "/removeenroll?q=go",
                            "Remove &amp; stop",
                            true,
                            "danger",
                        );
                    } else {
                        action(page, "/removeenroll?q=go", "Remove", true, "danger");
                    }
                    action(page, "/removeenroll", "Cancel", true, "quiet");
                }
                _ => {
                    action(page, "/removeenroll?q=ask", "Remove", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Scale => {
            if view.live_capture() {
                if scale_kind(view) == ScaleDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match scale_kind(view) {
                ScaleDemo::Recording | ScaleDemo::StopFocus => {
                    action(page, "/scale?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                ScaleDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                ScaleDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::Bluetooth => {
            if view.bluetooth_demo == BluetoothDemo::Switched {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(
                    page,
                    "/bluetooth?q=switched",
                    "Switch device",
                    true,
                    "quiet",
                );
            }
            paused_stop(view, page);
        }
        Screen::ExtDisplay => {
            if view.ext_display_demo == ExtDisplayDemo::Arranged {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/settings", "Arrange displays", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::PauseAll => {
            if view.live_capture() && view.pause_all_demo != PauseAllDemo::Paused {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.pause_all_demo {
                PauseAllDemo::Paused if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                PauseAllDemo::Paused => {
                    action(page, "/pause", "Pause", true, "quiet");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
                PauseAllDemo::Confirm => {
                    action(page, "/pauseall?q=go", "Pause all", true, "danger");
                    action(page, "/pauseall", "Cancel", true, "quiet");
                }
                PauseAllDemo::Request => {
                    action(page, "/pauseall?q=ask", "Pause all", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::Orientation => {
            if view.live_capture() {
                if orientation_kind(view) == OrientationDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match orientation_kind(view) {
                OrientationDemo::Recording | OrientationDemo::StopFocus => {
                    action(page, "/orientation?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                OrientationDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                OrientationDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::Printer => {
            if view.printer_demo == PrinterDemo::Printed {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/printer?q=printed", "Print sample", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::Hotspot => {
            if view.hotspot_demo == HotspotDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/settings", "Open network", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::ResumeAll => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.resume_all_demo {
                ResumeAllDemo::Resumed if view.live_capture() => {
                    action(page, "/session", "Done", true, "quiet")
                }
                ResumeAllDemo::Resumed => {
                    action(page, "/resumeall?q=ask", "Resume all", true, "primary");
                    action(page, "/home", "Cancel", true, "quiet");
                }
                ResumeAllDemo::Confirm if !view.live_capture() => {
                    action(page, "/resumeall?q=go", "Resume all", true, "danger");
                    action(page, "/resumeall", "Cancel", true, "quiet");
                }
                ResumeAllDemo::Confirm | ResumeAllDemo::Request => {
                    action(page, "/resumeall?q=ask", "Resume all", true, "primary");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::NightLight => {
            if view.night_light_demo == NightLightDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/settings", "Open display", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::InputLanguage => {
            if view.live_capture() {
                if input_language_kind(view) == InputLanguageDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match input_language_kind(view) {
                InputLanguageDemo::Recording | InputLanguageDemo::StopFocus => {
                    action(page, "/inputlanguage?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                InputLanguageDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                InputLanguageDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::PowerSave => {
            if view.power_save_demo == PowerSaveDemo::Kept {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/powersave?q=kept", "Keep capturing", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::StopAll => {
            if view.live_capture() && view.stop_all_demo != StopAllDemo::Stopped {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.stop_all_demo {
                StopAllDemo::Stopped if stop_all_terminal(view) => {
                    action(page, "/home", "Done", true, "primary")
                }
                StopAllDemo::Stopped => {
                    action(page, "/pause", "Pause", true, "quiet");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
                StopAllDemo::Confirm => {
                    action(page, "/stopall?q=go", "Stop all", true, "danger");
                    action(page, "/stopall", "Cancel", true, "quiet");
                }
                StopAllDemo::Request => {
                    action(page, "/stopall?q=ask", "Stop all", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::FontSize => {
            if view.live_capture() {
                if font_size_kind(view) == FontSizeDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match font_size_kind(view) {
                FontSizeDemo::Recording | FontSizeDemo::StopFocus => {
                    action(page, "/fontsize?q=go", "Keep capturing", true, "quiet");
                    action(page, "/session", "Dismiss", true, "quiet");
                }
                FontSizeDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                FontSizeDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::Contrast => {
            if view.live_capture() {
                if contrast_kind(view) == ContrastDemo::StopFocus {
                    action(page, "/stop", "Stop", !view.stop_completed, "primary");
                    action(page, "/pause", "Pause", true, "quiet");
                } else {
                    action(page, "/pause", "Pause", true, "primary");
                    action(page, "/stop", "Stop", !view.stop_completed, "quiet");
                }
            }
            match contrast_kind(view) {
                ContrastDemo::Recording | ContrastDemo::StopFocus => {
                    action(page, "/contrast?q=go", "Keep capturing", true, "quiet");
                }
                ContrastDemo::Kept => action(page, "/session", "Dismiss", true, "quiet"),
                ContrastDemo::Idle => action(page, "/home", "Acknowledge", true, "primary"),
            }
        }
        Screen::Headphones => {
            if view.headphones_demo == HeadphonesDemo::Switched {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(
                    page,
                    "/headphones?q=switched",
                    "Switch device",
                    true,
                    "quiet",
                );
            }
            paused_stop(view, page);
        }
        Screen::Airplane => {
            if view.airplane_demo == AirplaneDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/settings", "Open network", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::Metered => {
            if view.metered_demo == MeteredDemo::Anyway {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/metered?q=anyway", "Use anyway", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::DeviceBusy => {
            if view.device_busy_demo == DeviceBusyDemo::Opened {
                action(page, "/home", "Done", true, "primary");
            } else {
                action(page, "/home", "Dismiss", true, "primary");
                action(page, "/sources", "Open apps", true, "quiet");
            }
            paused_stop(view, page);
        }
        Screen::ClearRecent => {
            if view.live_capture() {
                action(page, "/pause", "Pause", true, "primary");
                action(page, "/stop", "Stop", !view.stop_completed, "quiet");
            }
            match view.clear_recent_demo {
                ClearRecentDemo::Cleared if !view.live_capture() => {
                    action(page, "/home", "Done", true, "primary")
                }
                ClearRecentDemo::Confirm => {
                    if view.live_capture() {
                        action(
                            page,
                            "/clearrecent?q=go",
                            "Clear &amp; stop",
                            true,
                            "danger",
                        );
                    } else {
                        action(page, "/clearrecent?q=go", "Clear", true, "danger");
                    }
                    action(page, "/clearrecent", "Cancel", true, "quiet");
                }
                _ => {
                    action(page, "/clearrecent?q=ask", "Clear", true, "danger");
                    action(
                        page,
                        if view.live_capture() {
                            "/session"
                        } else {
                            "/home"
                        },
                        "Cancel",
                        true,
                        "quiet",
                    );
                }
            }
        }
        Screen::ExportDone => {
            action(page, "/home", "Done", true, "primary");
            paused_stop(view, page);
        }
        Screen::Sources => {
            if enrolled {
                action(page, "/start", "Start capture", true, "primary");
            } else {
                action(
                    page,
                    "/enroll",
                    "Enroll Notes",
                    view.journal_available,
                    "primary",
                );
            }
        }
        Screen::Offline => match view.offline_kind {
            OfflineKind::Denied => match view.denied_demo {
                DeniedDemo::Opening => action(page, "/denied", "Waiting…", false, "quiet"),
                DeniedDemo::Granted => action(page, "/enroll", "Enroll Notes", false, "primary"),
                DeniedDemo::Denied => {
                    action(page, "/denied?q=opening", "Open settings", true, "primary")
                }
            },
            OfflineKind::Offline | OfflineKind::Unreachable => {
                action(
                    page,
                    "/home",
                    "Try again",
                    view.journal_available,
                    "primary",
                );
            }
        },
        Screen::Session => session_actions(view, enrolled, page),
    }
    page.push_str("</div>");
}

fn session_actions(view: &View<'_>, enrolled: bool, page: &mut String) {
    if view.closed || view.happening == "Blocked" {
        action(page, "/close", "Close", false, "quiet");
    } else if view.revoke_unacked {
        action(page, "/poll", "Revoking…", false, "warn");
    } else if view.permitted == "revoked" {
        action(page, "/enroll", "Enroll again", true, "primary");
        action(
            page,
            "/forget-confirm",
            "Forget journal",
            view.journal_available,
            "quiet",
        );
    } else if view.start_unacked {
        action(page, "/poll", "Starting…", false, "warn");
    } else if view.happening == "Pausing…" || view.happening == "Stopping…" {
        action(
            page,
            "/poll",
            if view.happening == "Stopping…" {
                "Stopping…"
            } else {
                "Pause requested…"
            },
            false,
            "warn",
        );
    } else if view.demo_fail || view.happening == "Recording" || view.happening == "Pause failed" {
        let retry = view.demo_fail || view.happening == "Pause failed";
        action(
            page,
            "/pause",
            if retry { "Retry pause" } else { "Pause" },
            true,
            if retry { "warn" } else { "quiet" },
        );
        action(page, "/stop", "Stop", !view.stop_completed, "danger");
    } else if view.happening == "Paused" {
        action(page, "/start", "Resume", true, "primary");
        action(
            page,
            "/forget-confirm",
            "Forget",
            view.journal_available,
            "quiet",
        );
        action(page, "/stop", "Stop", !view.stop_completed, "danger");
    } else if view.happening == "Stopped" {
        action(page, "/start", "Start capture", enrolled, "primary");
    } else if enrolled {
        action(page, "/start", "Start capture", true, "primary");
    } else {
        action(
            page,
            "/enroll",
            "Enroll Notes",
            view.journal_available,
            "primary",
        );
    }
}

fn demo(view: &View<'_>, enrolled: bool, page: &mut String) {
    match screen(view) {
        Screen::Home => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/session", "Open enroll", true, "");
            action(page, "/context", "Context glance", true, "");
            action(page, "/sources", "Sources", true, "");
            action(page, "/storage", "Storage summary", true, "");
            action(page, "/settings", "Settings", true, "");
            action(page, "/about", "About", true, "");
            action(page, "/help", "Help", true, "");
            action(page, "/update", "Update Demo", true, "");
            action(page, "/shortcuts", "Shortcuts Demo", true, "");
            action(page, "/welcome", "First-run welcome", true, "");
            action(page, "/account", "Account Demo", true, "");
            action(page, "/privacy", "Privacy Demo", true, "");
            action(page, "/search", "Empty search", true, "");
            action(page, "/restart", "Restart", !view.closed, "");
            action(page, "/sync", "Sync Demo", true, "");
            action(page, "/export", "Export Demo", true, "");
            action(page, "/notify", "Notification prefs", true, "");
            action(page, "/diagnostics", "Diagnostics Demo", true, "");
            action(page, "/backup", "Backup reminder", !view.closed, "");
            action(page, "/history", "Session history", true, "");
            action(page, "/contact", "Contact support", true, "");
            action(page, "/disk", "Disk full", !view.closed, "");
            action(page, "/rate", "Rate limit Demo", true, "");
            action(page, "/migrate", "Migration done", true, "");
            action(page, "/a11y", "Accessibility tips", true, "");
            action(page, "/cache", "Clear cache", !view.closed, "");
            action(page, "/interrupt", "Interrupted", true, "");
            action(page, "/unenroll", "Unenroll Notes", true, "");
            action(page, "/battery", "Low battery", true, "");
            action(page, "/releases", "Release notes", true, "");
            action(page, "/failed", "Capture failed", !view.closed, "");
            action(page, "/pending", "Enroll pending", true, "");
            action(page, "/whatsnew", "What's new", true, "");
            action(page, "/feedback", "Send feedback", true, "");
            action(page, "/reconnect", "Reconnecting", !view.closed, "");
            action(page, "/crash", "Crash recovered", !view.closed, "");
            action(page, "/signout", "Sign out", !view.closed, "");
            action(page, "/login", "Open at login Demo", true, "");
            action(page, "/mic", "Mic muted", !view.closed, "");
            action(page, "/suspend", "Suspend recovered", !view.closed, "");
            action(page, "/wipe", "Wipe local data", !view.closed, "");
            action(page, "/quiet", "Quiet hours Demo", true, "");
            action(page, "/display", "Display changed", !view.closed, "");
            action(page, "/thermal", "Thermal warn Demo", true, "");
            action(page, "/rename", "Rename device", !view.closed, "");
            action(page, "/exportdone", "Export complete Demo", true, "");
            action(page, "/permission", "Permission revoked", !view.closed, "");
            action(page, "/updateinstall", "Update installing Demo", true, "");
            action(page, "/share", "Share link Demo", true, "");
            action(page, "/archive", "Archive session", !view.closed, "");
            action(page, "/locked", "Locked recovered", !view.closed, "");
            action(page, "/sourcegone", "Source unavailable", !view.closed, "");
            action(
                page,
                "/diagnosticsdemo",
                "Diagnostics report Demo",
                true,
                "",
            );
            action(page, "/move", "Move journal", !view.closed, "");
            action(page, "/timezone", "Timezone changed", !view.closed, "");
            action(page, "/exportfailed", "Export failed Demo", true, "");
            action(page, "/clipboard", "Clipboard blocked Demo", true, "");
            action(page, "/resetsettings", "Reset settings", !view.closed, "");
            action(page, "/language", "Language changed", !view.closed, "");
            action(page, "/metered", "Metered network Demo", true, "");
            action(page, "/devicebusy", "Capture device busy Demo", true, "");
            action(page, "/clearrecent", "Clear recent", !view.closed, "");
            action(page, "/appearance", "Appearance changed", !view.closed, "");
            action(page, "/vpn", "VPN connected Demo", true, "");
            action(page, "/focusassist", "Focus assist Demo", true, "");
            action(page, "/forgetdevice", "Forget device", !view.closed, "");
            action(page, "/locale", "Locale changed", !view.closed, "");
            action(page, "/lowmemory", "Low memory Demo", true, "");
            action(page, "/screensharing", "Screen sharing Demo", true, "");
            action(page, "/removeenroll", "Remove enroll", !view.closed, "");
            action(page, "/scale", "Scale changed", !view.closed, "");
            action(page, "/bluetooth", "Bluetooth audio Demo", true, "");
            action(page, "/extdisplay", "External display Demo", true, "");
            action(page, "/pauseall", "Pause all", !view.closed, "");
            action(
                page,
                "/orientation",
                "Orientation changed",
                !view.closed,
                "",
            );
            action(page, "/printer", "Printer available Demo", true, "");
            action(page, "/hotspot", "Hotspot active Demo", true, "");
            action(page, "/resumeall", "Resume all", !view.closed, "");
            action(page, "/nightlight", "Night light Demo", true, "");
            action(
                page,
                "/inputlanguage",
                "Input language changed",
                !view.closed,
                "",
            );
            action(page, "/powersave", "Power save Demo", true, "");
            action(page, "/stopall", "Stop all", !view.closed, "");
            action(page, "/fontsize", "Font size changed", !view.closed, "");
            action(page, "/contrast", "Contrast changed", !view.closed, "");
            action(page, "/headphones", "Headphones connected Demo", true, "");
            action(page, "/airplane", "Airplane mode Demo", true, "");
            action(page, "/offline", "Offline", true, "");
            page.push_str("<form method=get action=\"/get\"><button>Get fatfish</button></form>");
            action(page, "/quit", "Quit", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Settings
        | Screen::About
        | Screen::Help
        | Screen::Update
        | Screen::Shortcuts
        | Screen::Welcome
        | Screen::Account
        | Screen::Privacy
        | Screen::Search
        | Screen::Restart
        | Screen::Sync
        | Screen::Export
        | Screen::Notify
        | Screen::Cache
        | Screen::Interrupted
        | Screen::Unenroll
        | Screen::Battery
        | Screen::Releases
        | Screen::Diagnostics
        | Screen::Backup
        | Screen::History
        | Screen::Contact
        | Screen::Disk
        | Screen::Rate
        | Screen::Migrate
        | Screen::A11y
        | Screen::Failed
        | Screen::Pending
        | Screen::WhatsNew
        | Screen::Feedback
        | Screen::Reconnect
        | Screen::Crash
        | Screen::SignOut
        | Screen::Login
        | Screen::Mic
        | Screen::Suspend
        | Screen::Wipe
        | Screen::Quiet
        | Screen::Display
        | Screen::Thermal
        | Screen::Rename
        | Screen::ExportDone
        | Screen::Permission
        | Screen::UpdateInstall
        | Screen::Share
        | Screen::Archive
        | Screen::Locked
        | Screen::SourceGone
        | Screen::DiagnosticsReport
        | Screen::Move
        | Screen::Timezone
        | Screen::ExportFailed
        | Screen::Clipboard
        | Screen::ResetSettings
        | Screen::Language
        | Screen::Metered
        | Screen::DeviceBusy
        | Screen::ClearRecent
        | Screen::Appearance
        | Screen::Vpn
        | Screen::FocusAssist
        | Screen::ForgetDevice
        | Screen::Locale
        | Screen::LowMemory
        | Screen::Sharing
        | Screen::RemoveEnroll
        | Screen::Scale
        | Screen::Bluetooth
        | Screen::ExtDisplay
        | Screen::PauseAll
        | Screen::Orientation
        | Screen::Printer
        | Screen::Hotspot
        | Screen::ResumeAll
        | Screen::NightLight
        | Screen::InputLanguage
        | Screen::PowerSave
        | Screen::StopAll
        | Screen::FontSize
        | Screen::Contrast
        | Screen::Headphones
        | Screen::Airplane
        | Screen::Quit => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            match screen(view) {
                Screen::Settings => {
                    action(page, "/settings?q=defaults", "Defaults", true, "");
                    action(page, "/settings?q=launch", "Launch on", true, "");
                    action(page, "/settings?q=nokeep", "No retain", true, "");
                }
                Screen::About => {
                    action(page, "/about", "Version", true, "");
                    action(page, "/about?q=build", "Build", true, "");
                    action(page, "/about?q=channel", "Channel", true, "");
                }
                Screen::Help => {
                    action(page, "/help", "Sparse", true, "");
                    action(page, "/help?q=docs", "Docs", true, "");
                    action(page, "/help?q=mail", "Mail Demo", true, "");
                }
                Screen::Update => {
                    action(page, "/update", "Available", true, "");
                    action(page, "/update?q=installing", "Installing…", true, "");
                    action(page, "/update?q=current", "Up to date", true, "");
                }
                Screen::Shortcuts => {
                    action(page, "/shortcuts", "Sparse", true, "");
                    action(page, "/shortcuts?q=capture", "Capture", true, "");
                    action(page, "/shortcuts?q=global", "Global", true, "");
                }
                Screen::Welcome => {
                    action(page, "/welcome", "Welcome", true, "");
                    action(page, "/welcome?q=enrolling", "Enrolling…", true, "");
                    action(page, "/welcome?q=ready", "Notes ready", true, "");
                }
                Screen::Quit => {
                    if !view.live_capture() && !view.closed {
                        action(page, "/quit", "Request", true, "");
                        action(page, "/quit?q=ask", "Confirm", true, "");
                        action(page, "/quit?q=quit", "Quit", true, "");
                    }
                    action(page, "/quit", "Recording", true, "");
                }
                Screen::Account => {
                    action(page, "/account", "This Mac", true, "");
                    action(page, "/account?q=out", "Signed out", true, "");
                }
                Screen::Privacy => {
                    action(page, "/privacy", "Local", true, "");
                    action(page, "/privacy?q=cleared", "Cleared", true, "");
                }
                Screen::Search => {
                    action(page, "/search", "No matches", true, "");
                    action(page, "/search?q=empty", "Empty query", true, "");
                }
                Screen::Restart => {
                    if !view.live_capture() && !view.restarting {
                        action(page, "/restart", "Idle", true, "");
                    }
                    if !view.live_capture() {
                        action(page, "/restart?q=go", "Restarting…", true, "");
                    }
                }
                Screen::Sync => {
                    action(page, "/sync", "Up to date", true, "");
                    action(page, "/sync?q=syncing", "Syncing…", true, "");
                    action(page, "/sync?q=offline", "Offline", true, "");
                }
                Screen::Export => {
                    action(page, "/export", "Ready", true, "");
                    action(page, "/export?q=exporting", "Exporting…", true, "");
                    action(page, "/export?q=exported", "Exported", true, "");
                }
                Screen::Notify => {
                    action(page, "/notify", "Quiet", true, "");
                    action(page, "/notify?q=alerts", "Alerts on", true, "");
                    action(page, "/notify?q=muted", "All quiet", true, "");
                }
                Screen::Cache => {
                    if !view.live_capture() && !view.clearing {
                        action(page, "/cache", "Idle", true, "");
                    }
                    if !view.live_capture() {
                        action(page, "/cache?q=go", "Clearing…", true, "");
                    }
                }
                Screen::Interrupted => {
                    if !view.live_capture() {
                        action(page, "/interrupt", "Idle", true, "");
                    }
                    if view.live_capture() {
                        action(page, "/interrupt?q=go", "Simulate", true, "");
                    }
                }
                Screen::Unenroll => {
                    if !view.revoke_unacked {
                        action(page, "/unenroll", "Confirm", true, "");
                    }
                    if view.revoke_unacked {
                        action(page, "/poll", "Ack", true, "");
                    }
                }
                Screen::Battery => action(page, "/battery", "Low", true, ""),
                Screen::Releases => action(page, "/releases", "Empty", true, ""),
                Screen::Diagnostics => {
                    action(page, "/diagnostics", "Ready", true, "");
                    action(page, "/diagnostics?q=running", "Running…", true, "");
                    action(page, "/diagnostics?q=pass", "Pass", true, "");
                }
                Screen::Backup => {
                    if !view.live_capture() && view.backup_demo != BackupDemo::Backing {
                        action(page, "/backup", "Due", true, "");
                    }
                    if !view.live_capture() {
                        action(page, "/backup?q=backing", "Backing up…", true, "");
                        action(page, "/backup?q=done", "Backed up", true, "");
                    }
                }
                Screen::History => {
                    action(page, "/history", "Empty", true, "");
                    action(page, "/history?q=enroll", "Enroll first", true, "");
                }
                Screen::Contact => {
                    action(page, "/contact", "Ready", true, "");
                    action(page, "/contact?q=compose", "Compose", true, "");
                    action(page, "/contact?q=sent", "Sent", true, "");
                }
                Screen::Disk => {
                    if !view.live_capture() && view.disk_demo != DiskDemo::Freeing {
                        action(page, "/disk", "Disk low", true, "");
                    }
                    if !view.live_capture() {
                        action(page, "/disk?q=freeing", "Freeing…", true, "");
                        action(page, "/disk?q=freed", "Space freed", true, "");
                    }
                }
                Screen::Rate => {
                    action(page, "/rate", "Limited", true, "");
                    action(page, "/rate?q=waiting", "Waiting…", true, "");
                    action(page, "/rate?q=clear", "Clear", true, "");
                }
                Screen::Migrate => {
                    action(page, "/migrate?q=ready", "Ready", true, "");
                    action(page, "/migrate?q=migrating", "Migrating…", true, "");
                    action(page, "/migrate", "Migrated", true, "");
                }
                Screen::A11y => {
                    action(page, "/a11y", "Tips", true, "");
                    action(page, "/a11y?q=motion", "Reduced motion", true, "");
                    action(page, "/a11y?q=contrast", "High contrast", true, "");
                }
                Screen::Failed => {
                    action(page, "/failed", "Failed", true, "");
                    action(page, "/failed?q=retrying", "Retrying…", true, "");
                    action(page, "/failed?q=live", "Still capturing", true, "");
                    if !view.live_capture() {
                        action(page, "/failed?q=stopped", "Stopped", true, "");
                    }
                }
                Screen::Pending => {
                    action(page, "/pending", "Pending", true, "");
                    action(page, "/pending?q=confirmed", "Confirmed", true, "");
                    action(page, "/pending?q=cancelled", "Cancelled", true, "");
                }
                Screen::WhatsNew => {
                    action(page, "/whatsnew", "Release notes", true, "");
                    action(page, "/whatsnew?q=dismissed", "Dismissed", true, "");
                }
                Screen::Feedback => {
                    action(page, "/feedback", "Compose", true, "");
                    action(page, "/feedback?q=sent", "Sent", true, "");
                }
                Screen::Reconnect => {
                    if !view.live_capture() {
                        action(page, "/reconnect", "Idle blip", true, "");
                    }
                    action(page, "/reconnect?q=live", "Recording", true, "");
                    action(page, "/reconnect?q=restored", "Restored", true, "");
                }
                Screen::Crash => {
                    if !view.live_capture() {
                        action(page, "/crash", "Offer", true, "");
                        action(page, "/crash?q=discard", "Discard confirm", true, "");
                    }
                    action(page, "/crash?q=resumed", "Resumed", true, "");
                    action(page, "/crash?q=started", "Started again", true, "");
                }
                Screen::SignOut => {
                    if !view.live_capture() {
                        action(page, "/signout", "Idle", true, "");
                        action(page, "/signout?q=signing", "Signing out…", true, "");
                    }
                    action(page, "/signout", "Recording", true, "");
                }
                Screen::Login => {
                    action(page, "/login?q=off", "Off", true, "");
                    action(page, "/login?q=on", "On", true, "");
                    action(page, "/login?q=done", "Saved", true, "");
                }
                Screen::Mic => {
                    if !view.live_capture() {
                        action(page, "/mic", "Idle muted", true, "");
                    }
                    action(page, "/mic?q=live", "Recording", true, "");
                    action(page, "/mic?q=unmuted", "Unmuted", true, "");
                }
                Screen::Suspend => {
                    if !view.live_capture() {
                        action(page, "/suspend", "Offer", true, "");
                        action(page, "/suspend?q=discard", "Discard confirm", true, "");
                    }
                    action(page, "/suspend?q=resumed", "Resumed", true, "");
                    action(page, "/suspend?q=started", "Started again", true, "");
                }
                Screen::Wipe => {
                    if !view.live_capture() {
                        action(page, "/wipe", "Idle", true, "");
                        action(page, "/wipe?q=wiping", "Wiping…", true, "");
                    }
                    action(page, "/wipe", "Recording", true, "");
                }
                Screen::Quiet => {
                    action(page, "/quiet?q=off", "Off", true, "");
                    action(page, "/quiet?q=on", "On", true, "");
                    action(page, "/quiet?q=done", "Saved", true, "");
                }
                Screen::Display => {
                    if !view.live_capture() {
                        action(page, "/display", "Idle", true, "");
                    }
                    action(page, "/display?q=live", "Recording", true, "");
                    action(page, "/display?q=kept", "Kept", true, "");
                }
                Screen::Thermal => {
                    action(page, "/thermal", "Warn", true, "");
                    action(page, "/thermal?q=noted", "Noted", true, "");
                }
                Screen::Rename => {
                    if !view.live_capture() {
                        action(page, "/rename", "Edit", true, "");
                        action(page, "/rename?q=Desk+Mac", "Confirm", true, "");
                    }
                    action(page, "/rename", "Recording", true, "");
                    action(page, "/rename?q=renamed", "Renamed", true, "");
                }
                Screen::ExportDone => {
                    action(page, "/exportdone", "Ready", true, "");
                    action(page, "/exportdone?q=saved", "Saved", true, "");
                }
                Screen::Permission => {
                    if !view.live_capture() {
                        action(page, "/permission", "Idle", true, "");
                    }
                    action(page, "/permission", "Recording", true, "");
                }
                Screen::UpdateInstall => {
                    action(page, "/updateinstall", "Installing", true, "");
                    action(page, "/updateinstall?q=done", "Ready", true, "");
                }
                Screen::Share => {
                    action(page, "/share", "Link", true, "");
                    action(page, "/share?q=copied", "Copied", true, "");
                }
                Screen::Archive => {
                    if !view.live_capture() {
                        action(page, "/archive", "Request", true, "");
                        action(page, "/archive?q=ask", "Confirm", true, "");
                    }
                    action(page, "/archive", "Recording", true, "");
                    action(page, "/archive?q=archived", "Archived", true, "");
                }
                Screen::Locked => {
                    if !view.live_capture() {
                        action(page, "/locked", "Offer", true, "");
                        action(page, "/locked?q=discard", "Discard confirm", true, "");
                    }
                    action(page, "/locked?q=resumed", "Resumed", true, "");
                    action(page, "/locked?q=started", "Started again", true, "");
                }
                Screen::SourceGone => {
                    if !view.live_capture() {
                        action(page, "/sourcegone", "Idle", true, "");
                    }
                    action(page, "/sourcegone", "Recording", true, "");
                    action(page, "/sourcegone?q=stop", "Stop-focused", true, "");
                }
                Screen::DiagnosticsReport => {
                    action(page, "/diagnosticsdemo", "Demo", true, "");
                    action(page, "/diagnosticsdemo?q=copied", "Copied", true, "");
                    action(page, "/diagnosticsdemo?q=sent", "Sent", true, "");
                }
                Screen::Move => {
                    if !view.live_capture() {
                        action(page, "/move", "Request", true, "");
                        action(page, "/move?q=ask", "Confirm", true, "");
                    }
                    action(page, "/move", "Recording", true, "");
                    action(page, "/move?q=moved", "Moved", true, "");
                }
                Screen::Timezone => {
                    if !view.live_capture() {
                        action(page, "/timezone", "Idle", true, "");
                    }
                    action(page, "/timezone?q=live", "Recording", true, "");
                    action(page, "/timezone?q=stop", "Stop-focused", true, "");
                    action(page, "/timezone?q=kept", "Kept", true, "");
                }
                Screen::ExportFailed => {
                    action(page, "/exportfailed", "Idle", true, "");
                    action(page, "/exportfailed?q=retry", "Retried", true, "");
                }
                Screen::Clipboard => {
                    action(page, "/clipboard", "Idle", true, "");
                    action(page, "/clipboard?q=opened", "Opened", true, "");
                }
                Screen::ResetSettings => {
                    if !view.live_capture() {
                        action(page, "/resetsettings", "Request", true, "");
                        action(page, "/resetsettings?q=ask", "Confirm", true, "");
                    }
                    action(page, "/resetsettings", "Recording", true, "");
                }
                Screen::Language => {
                    if !view.live_capture() {
                        action(page, "/language", "Idle", true, "");
                    }
                    action(page, "/language?q=live", "Recording", true, "");
                    action(page, "/language?q=stop", "Stop-focused", true, "");
                    action(page, "/language?q=kept", "Kept", true, "");
                }
                Screen::Metered => {
                    action(page, "/metered", "Idle", true, "");
                    action(page, "/metered?q=anyway", "Use anyway", true, "");
                }
                Screen::DeviceBusy => {
                    action(page, "/devicebusy", "Idle", true, "");
                    action(page, "/devicebusy?q=opened", "Opened", true, "");
                }
                Screen::ClearRecent => {
                    if !view.live_capture() {
                        action(page, "/clearrecent", "Request", true, "");
                        action(page, "/clearrecent?q=ask", "Confirm", true, "");
                    }
                    action(page, "/clearrecent", "Recording", true, "");
                }
                Screen::Appearance => {
                    if !view.live_capture() {
                        action(page, "/appearance", "Idle", true, "");
                    }
                    action(page, "/appearance?q=live", "Recording", true, "");
                    action(page, "/appearance?q=stop", "Stop-focused", true, "");
                    action(page, "/appearance?q=kept", "Kept", true, "");
                }
                Screen::Vpn => {
                    action(page, "/vpn", "Idle", true, "");
                    action(page, "/vpn?q=more", "Learn more", true, "");
                }
                Screen::FocusAssist => {
                    action(page, "/focusassist", "Idle", true, "");
                    action(page, "/focusassist?q=opened", "Opened", true, "");
                }
                Screen::ForgetDevice => {
                    if !view.live_capture() {
                        action(page, "/forgetdevice", "Request", true, "");
                        action(page, "/forgetdevice?q=ask", "Confirm", true, "");
                    }
                    action(page, "/forgetdevice", "Recording", true, "");
                }
                Screen::Locale => {
                    if !view.live_capture() {
                        action(page, "/locale", "Idle", true, "");
                    }
                    action(page, "/locale?q=live", "Recording", true, "");
                    action(page, "/locale?q=stop", "Stop-focused", true, "");
                    action(page, "/locale?q=kept", "Kept", true, "");
                }
                Screen::LowMemory => {
                    action(page, "/lowmemory", "Idle", true, "");
                    action(page, "/lowmemory?q=free", "Free memory", true, "");
                }
                Screen::Sharing => {
                    action(page, "/screensharing", "Idle", true, "");
                    action(page, "/screensharing?q=opened", "Opened", true, "");
                }
                Screen::RemoveEnroll => {
                    if !view.live_capture() {
                        action(page, "/removeenroll", "Request", true, "");
                        action(page, "/removeenroll?q=ask", "Confirm", true, "");
                    }
                    action(page, "/removeenroll", "Recording", true, "");
                }
                Screen::Scale => {
                    if !view.live_capture() {
                        action(page, "/scale", "Idle", true, "");
                    }
                    action(page, "/scale?q=live", "Recording", true, "");
                    action(page, "/scale?q=stop", "Stop-focused", true, "");
                    action(page, "/scale?q=kept", "Kept", true, "");
                }
                Screen::Bluetooth => {
                    action(page, "/bluetooth", "Idle", true, "");
                    action(page, "/bluetooth?q=switched", "Switch device", true, "");
                }
                Screen::ExtDisplay => {
                    action(page, "/extdisplay", "Idle", true, "");
                    action(page, "/extdisplay?q=arranged", "Arranged", true, "");
                }
                Screen::PauseAll => {
                    if !view.live_capture() {
                        action(page, "/pauseall", "Request", true, "");
                        action(page, "/pauseall?q=ask", "Confirm", true, "");
                        action(page, "/pauseall?q=paused", "Paused", true, "");
                    }
                    action(page, "/pauseall", "Recording", true, "");
                }
                Screen::Orientation => {
                    if !view.live_capture() {
                        action(page, "/orientation", "Idle", true, "");
                    }
                    action(page, "/orientation?q=live", "Recording", true, "");
                    action(page, "/orientation?q=stop", "Stop-focused", true, "");
                    action(page, "/orientation?q=kept", "Kept", true, "");
                }
                Screen::Printer => {
                    action(page, "/printer", "Idle", true, "");
                    action(page, "/printer?q=printed", "Print sample", true, "");
                }
                Screen::Hotspot => {
                    action(page, "/hotspot", "Idle", true, "");
                    action(page, "/hotspot?q=opened", "Opened", true, "");
                }
                Screen::ResumeAll => {
                    if !view.live_capture() {
                        action(page, "/resumeall", "Request", true, "");
                        action(page, "/resumeall?q=ask", "Confirm", true, "");
                    }
                    action(page, "/resumeall", "Recording", true, "");
                }
                Screen::NightLight => {
                    action(page, "/nightlight", "Idle", true, "");
                    action(page, "/nightlight?q=opened", "Opened", true, "");
                }
                Screen::InputLanguage => {
                    if !view.live_capture() {
                        action(page, "/inputlanguage", "Idle", true, "");
                    }
                    action(page, "/inputlanguage?q=live", "Recording", true, "");
                    action(page, "/inputlanguage?q=stop", "Stop-focused", true, "");
                    action(page, "/inputlanguage?q=kept", "Kept", true, "");
                }
                Screen::PowerSave => {
                    action(page, "/powersave", "Idle", true, "");
                    action(page, "/powersave?q=kept", "Keep capturing", true, "");
                }
                Screen::StopAll => {
                    if !view.live_capture() {
                        action(page, "/stopall", "Request", true, "");
                        action(page, "/stopall?q=ask", "Confirm", true, "");
                        if view.happening != "Paused" {
                            action(page, "/stopall?q=stopped", "Stopped", true, "");
                        }
                    }
                    action(page, "/stopall", "Recording", true, "");
                }
                Screen::FontSize => {
                    if !view.live_capture() {
                        action(page, "/fontsize", "Idle", true, "");
                    }
                    action(page, "/fontsize?q=live", "Recording", true, "");
                    action(page, "/fontsize?q=stop", "Stop-focused", true, "");
                    action(page, "/fontsize?q=kept", "Kept", true, "");
                }
                Screen::Contrast => {
                    if !view.live_capture() {
                        action(page, "/contrast", "Idle", true, "");
                    }
                    action(page, "/contrast?q=live", "Recording", true, "");
                    action(page, "/contrast?q=stop", "Stop-focused", true, "");
                    action(page, "/contrast?q=kept", "Kept", true, "");
                }
                Screen::Headphones => {
                    action(page, "/headphones", "Idle", true, "");
                    action(page, "/headphones?q=switched", "Switch device", true, "");
                }
                Screen::Airplane => {
                    action(page, "/airplane", "Idle", true, "");
                    action(page, "/airplane?q=opened", "Opened", true, "");
                }
                _ => {}
            }
            action(page, "/home", "Home", true, "");
            action(page, "/quit", "Quit", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Context | Screen::Storage | Screen::Journal | Screen::Sources => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/home", "Home", true, "");
            if matches!(screen(view), Screen::Journal) {
                action(page, "/journal?q=chrome", "Chrome entry", true, "");
                action(page, "/journal?q=notes", "Notes entry", true, "");
                action(page, "/journal?q=empty", "Empty", true, "");
            } else if matches!(screen(view), Screen::Context) {
                action(page, "/storage", "Storage summary", true, "");
            } else {
                action(page, "/context", "Context glance", true, "");
            }
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Forget => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            if view.forget_unacked {
                action(page, "/poll", "Ack", true, "");
            }
            action(page, "/home", "Home", true, "");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Offline => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/offline", "Offline", true, "");
            action(page, "/denied", "Denied Sample", true, "");
            action(page, "/denied?q=opening", "Opening…", true, "");
            action(page, "/denied?q=granted", "Granted", true, "");
            action(page, "/unreachable", "Unreachable", true, "");
            action(page, "/home", "Home", true, "");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Stopped => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/home", "Home", true, "");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Session => {}
    }
    let pending = view.start_unacked
        || view.revoke_unacked
        || matches!(view.happening, "Pausing…" | "Stopping…");
    page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
    if pending {
        action(page, "/poll", "Ack", true, "");
    }
    if enrolled && !view.closed && !view.revoke_unacked && view.permitted != "revoked" {
        action(page, "/revoke", "Revoke", true, "");
    }
    if view.happening == "Recording" && !view.start_unacked && !view.demo_fail {
        action(page, "/fail", "Simulate fail", true, "");
        action(
            page,
            &format!("/record?q={}", super::CANARY),
            "Add synthetic sample",
            true,
            "",
        );
    }
    page.push_str("<form class=search method=get action=/inspect>");
    page.push_str("<input type=hidden name=q value=\"");
    page.push_str(&esc(super::CANARY));
    page.push_str("\"><button type=submit>Inspect</button></form>");
    action(page, "/home", "Home", true, "");
    action(page, "/quit", "Quit", !view.closed, "");
    page.push_str("</div></details>");
}

fn facts(view: &View<'_>, page: &mut String) {
    page.push_str("<span hidden id=permitted>");
    page.push_str(&esc(view.permitted));
    page.push_str("</span><span hidden id=happening>");
    page.push_str(&esc(view.happening));
    page.push_str("</span><span hidden id=retained>");
    page.push_str(&esc(&view.retained));
    page.push_str("</span><span hidden id=surface>");
    page.push_str(match screen(view) {
        Screen::Home => "home",
        Screen::Context => "context",
        Screen::Storage => "storage",
        Screen::Stopped => "stopped",
        Screen::Session => "session",
        Screen::Journal => "journal",
        Screen::Forget => "forget",
        Screen::Sources => "sources",
        Screen::Offline => "offline",
        Screen::Settings => "settings",
        Screen::About => "about",
        Screen::Help => "help",
        Screen::Quit => "quit",
        Screen::Update => "update",
        Screen::Shortcuts => "shortcuts",
        Screen::Welcome => "welcome",
        Screen::Account => "account",
        Screen::Privacy => "privacy",
        Screen::Restart => "restart",
        Screen::Search => "search",
        Screen::Sync => "sync",
        Screen::Export => "export",
        Screen::Cache => "cache",
        Screen::Notify => "notify",
        Screen::Interrupted => "interrupted",
        Screen::Unenroll => "unenroll",
        Screen::Battery => "battery",
        Screen::Releases => "releases",
        Screen::Diagnostics => "diagnostics",
        Screen::Backup => "backup",
        Screen::History => "history",
        Screen::Contact => "contact",
        Screen::Disk => "disk",
        Screen::Rate => "rate",
        Screen::Migrate => "migrate",
        Screen::A11y => "a11y",
        Screen::Failed => "failed",
        Screen::Pending => "pending",
        Screen::WhatsNew => "whatsnew",
        Screen::Feedback => "feedback",
        Screen::Reconnect => "reconnect",
        Screen::Crash => "crash",
        Screen::SignOut => "signout",
        Screen::Login => "login",
        Screen::Mic => "mic",
        Screen::Suspend => "suspend",
        Screen::Wipe => "wipe",
        Screen::Quiet => "quiet",
        Screen::Display => "display",
        Screen::Thermal => "thermal",
        Screen::Rename => "rename",
        Screen::ExportDone => "exportdone",
        Screen::Permission => "permission",
        Screen::UpdateInstall => "updateinstall",
        Screen::Share => "share",
        Screen::Archive => "archive",
        Screen::Locked => "locked",
        Screen::SourceGone => "sourcegone",
        Screen::DiagnosticsReport => "diagnosticsdemo",
        Screen::Move => "move",
        Screen::Timezone => "timezone",
        Screen::ExportFailed => "exportfailed",
        Screen::Clipboard => "clipboard",
        Screen::ResetSettings => "resetsettings",
        Screen::Language => "language",
        Screen::Metered => "metered",
        Screen::DeviceBusy => "devicebusy",
        Screen::ClearRecent => "clearrecent",
        Screen::Appearance => "appearance",
        Screen::Vpn => "vpn",
        Screen::FocusAssist => "focusassist",
        Screen::ForgetDevice => "forgetdevice",
        Screen::Locale => "locale",
        Screen::LowMemory => "lowmemory",
        Screen::Sharing => "screensharing",
        Screen::RemoveEnroll => "removeenroll",
        Screen::Scale => "scale",
        Screen::Bluetooth => "bluetooth",
        Screen::ExtDisplay => "extdisplay",
        Screen::PauseAll => "pauseall",
        Screen::Orientation => "orientation",
        Screen::Printer => "printer",
        Screen::Hotspot => "hotspot",
        Screen::ResumeAll => "resumeall",
        Screen::NightLight => "nightlight",
        Screen::InputLanguage => "inputlanguage",
        Screen::PowerSave => "powersave",
        Screen::StopAll => "stopall",
        Screen::FontSize => "fontsize",
        Screen::Contrast => "contrast",
        Screen::Headphones => "headphones",
        Screen::Airplane => "airplane",
    });
    page.push_str("</span>");
}

fn context_body(view: &View<'_>, page: &mut String) {
    if !view.hits.is_empty() {
        page.push_str("<ul class=glance id=journal-rows>");
        for hit in view.hits {
            page.push_str("<li>");
            page.push_str(NOTES);
            page.push_str("<span class=who><b>");
            page.push_str(&esc(hit.text.as_str()));
            page.push_str("</b><small>");
            page.push_str(&esc(&hit.source));
            page.push_str("</small></span><span class=when>");
            page.push_str(&esc(&hit.wall_start));
            page.push_str("</span></li>");
        }
        page.push_str("</ul>");
        return;
    }
    if view.inspected {
        page.push_str("<p class=line>Start a session to write the journal.</p>");
        return;
    }
    if view.recent_cleared {
        page.push_str("<div class=empty>Recent list is empty</div>");
        return;
    }
    page.push_str("<ul class=glance id=samples>");
    sample(page, true, "Tab: fatfish owner contracts", "Chrome", "2m");
    sample(page, false, "Meeting notes — boarding", "Notes", "11m");
    sample(page, true, "PR #57 sparse session shell", "Chrome", "28m");
    page.push_str("</ul><p class=line>Sample rows — not journal evidence.</p>");
}

fn journal_body(view: &View<'_>, page: &mut String) {
    match journal_entry(view) {
        None => {
            page.push_str("<div class=empty>Nothing to show</div>");
        }
        Some((chrome, sample, app, when, title, body)) => {
            page.push_str("<div class=entry>");
            page.push_str("<div class=meta>");
            if chrome {
                page.push_str("<span class=chrome aria-hidden=true></span>");
            } else {
                page.push_str(NOTES);
            }
            page.push_str("<span>");
            page.push_str(&esc(app));
            page.push_str("</span><span>·</span><span>");
            page.push_str(&esc(&when));
            page.push_str("</span>");
            if sample {
                page.push_str("<span class=tag>Sample</span>");
            }
            page.push_str("</div><h2>");
            page.push_str(&esc(&title));
            page.push_str("</h2><p>");
            page.push_str(&esc(&body));
            page.push_str("</p></div>");
        }
    }
}

fn journal_entry(view: &View<'_>) -> Option<(bool, bool, &'static str, String, String, String)> {
    match view.journal_demo {
        JournalDemo::Empty => None,
        JournalDemo::Chrome => Some((
            true,
            true,
            "Chrome",
            "2 minutes ago".into(),
            "Tab: fatfish owner contracts".into(),
            "Inspect hit on the session shell. Open journal from Recent context.".into(),
        )),
        JournalDemo::Notes => Some((
            false,
            true,
            "Notes",
            "11 minutes ago".into(),
            "Meeting notes — boarding".into(),
            "George first boarding ask. Sparse Owner plates; no Kristian wait.".into(),
        )),
        JournalDemo::Live if !view.hits.is_empty() => {
            let hit = &view.hits[0];
            let chrome = hit.source.contains("chrome");
            Some((
                chrome,
                false,
                if chrome { "Chrome" } else { "Notes" },
                hit.wall_start.clone(),
                hit.text.as_str().to_owned(),
                hit.source.clone(),
            ))
        }
        JournalDemo::Live if view.inspected => None,
        JournalDemo::Live => Some((
            true,
            true,
            "Chrome",
            "2 minutes ago".into(),
            "Tab: fatfish owner contracts".into(),
            "Inspect hit on the session shell. Open journal from Recent context.".into(),
        )),
    }
}

fn settings_body(view: &View<'_>, page: &mut String) {
    page.push_str(
        "<div class=pref><span><b>Launch at login</b><small>This Mac only · Demo</small></span>",
    );
    switch(
        page,
        if view.settings_launch {
            "/settings?q=nolaunch"
        } else {
            "/settings?q=launch"
        },
        view.settings_launch,
    );
    page.push_str("</div><div class=pref><span><b>Keep local journal</b><small>Until you forget · Demo</small></span>");
    switch(
        page,
        if view.settings_keep {
            "/settings?q=nokeep"
        } else {
            "/settings?q=keep"
        },
        view.settings_keep,
    );
    page.push_str("</div>");
}

fn about_body(view: &View<'_>, page: &mut String) {
    let stamp = match view.about_demo {
        AboutDemo::Build => "Build · Demo",
        AboutDemo::Channel => "Channel · Demo",
        AboutDemo::Version => "Version · Demo",
    };
    page.push_str("<div class=kv><span class=k>App</span><span>fatfish Owner</span></div>");
    page.push_str("<div class=kv><span class=k>Stamp</span><span>");
    page.push_str(stamp);
    page.push_str("</span></div>");
}

fn help_body(page: &mut String) {
    page.push_str(
        "<div class=pref><span><b>Local docs</b><small>Bundled guide · Demo</small></span></div>",
    );
    page.push_str("<div class=pref><span><b>Mail support</b><small>Demo only · not wired</small></span></div>");
}

fn update_body(view: &View<'_>, page: &mut String) {
    let build = match view.update_demo {
        UpdateDemo::Installing => "0.1.0 → 0.1.1 · Demo",
        UpdateDemo::Current => "0.1.1 · Demo",
        UpdateDemo::Available => "0.1.0 → 0.1.1 · ~12 MB",
    };
    page.push_str("<div class=kv><span class=k>Build</span><span>");
    page.push_str(build);
    page.push_str(
        "</span></div><div class=kv><span class=k>Scope</span><span>Notes · this Mac</span></div>",
    );
}

fn shortcuts_body(view: &View<'_>, page: &mut String) {
    let rows = match view.shortcuts_demo {
        ShortcutsDemo::Sparse => [
            ("New Notes capture", "⌘ N"),
            ("Pause / resume", "Space"),
            ("Stop capture", "⌘ ."),
        ],
        ShortcutsDemo::Capture => [
            ("Pause & forget", "⌘ ⇧ P"),
            ("Open journal", "⌘ J"),
            ("Dismiss plate", "Esc"),
        ],
        ShortcutsDemo::Global => [
            ("Settings · Demo", "⌘ ,"),
            ("This shortcuts sheet", "⌘ /"),
            ("Quit Owner", "⌘ Q"),
        ],
    };
    for (action, keys) in rows {
        page.push_str("<div class=keys><span>");
        page.push_str(action);
        page.push_str("</span><span>");
        for key in keys.split(' ') {
            page.push_str("<kbd>");
            page.push_str(key);
            page.push_str("</kbd> ");
        }
        page.push_str("</span></div>");
    }
}

fn welcome_body(view: &View<'_>, page: &mut String) {
    if welcome_kind(view) != WelcomeDemo::Welcome {
        return;
    }
    page.push_str(
        "<div class=pref><span><b>Notes only</b><small>One source · Demo</small></span></div>",
    );
    page.push_str(
        "<div class=pref><span><b>Local journal</b><small>Stays on this Mac</small></span></div>",
    );
}

fn kv(page: &mut String, key: &str, value: &str) {
    page.push_str("<div class=kv><span class=k>");
    page.push_str(key);
    page.push_str("</span><span>");
    page.push_str(value);
    page.push_str("</span></div>");
}

fn account_body(view: &View<'_>, page: &mut String) {
    match view.account_demo {
        AccountDemo::SignedOut => {
            kv(page, "Account", "None · Demo");
            kv(page, "Device", "This Mac · offline stamp");
            kv(page, "Scope", "Notes · not linked");
        }
        AccountDemo::ThisMac => {
            kv(page, "Account", "Personal Team · Demo");
            kv(page, "Device", "MacBook · this Mac");
            kv(page, "Channel", "Notes · local");
        }
    }
}

fn privacy_body(view: &View<'_>, page: &mut String) {
    kv(page, "Leaves this Mac", "Never · Demo");
    match view.privacy_demo {
        PrivacyDemo::Cleared => {
            kv(page, "Sources", "Notes · still enrolled");
            kv(page, "Journal", "Empty · Demo");
        }
        PrivacyDemo::Local => {
            kv(page, "Sources", "Notes only");
            kv(page, "Retention", "Until you Forget");
        }
    }
}

fn search_body(view: &View<'_>, page: &mut String) {
    page.push_str("<div class=box>");
    match view.search_demo {
        SearchDemo::EmptyQuery => page.push_str("<span class=ph>Search Notes…</span>"),
        SearchDemo::NoMatches => page.push_str("invoice"),
    }
    page.push_str("</div><p class=line>");
    page.push_str(match view.search_demo {
        SearchDemo::EmptyQuery => "Try a word from a recent Notes capture.",
        SearchDemo::NoMatches => "Notes-only · this Mac · not a live index.",
    });
    page.push_str("</p>");
}

fn sync_body(view: &View<'_>, page: &mut String) {
    match view.sync_demo {
        SyncDemo::Syncing => {
            kv(page, "Channel", "Notes · local");
            kv(page, "Last sync", "Now · Demo");
            kv(page, "Queue", "3 entries");
        }
        SyncDemo::Offline => {
            kv(page, "Channel", "Notes · local");
            kv(page, "Last sync", "Yesterday · Demo");
            kv(page, "Queue", "Held · Demo");
        }
        SyncDemo::Current => {
            kv(page, "Channel", "Notes · local");
            kv(page, "Last sync", "Just now · Demo");
            kv(page, "Queue", "Empty");
        }
    }
}

fn export_body(view: &View<'_>, page: &mut String) {
    kv(page, "Format", "JSON · Demo");
    match view.export_demo {
        ExportDemo::Exporting => {
            kv(page, "Scope", "Notes · this Mac");
            kv(page, "Size", "~240 KB · Demo");
        }
        ExportDemo::Exported => {
            kv(page, "Scope", "Notes · this Mac");
            kv(page, "File", "journal-demo.json");
        }
        ExportDemo::Ready => {
            kv(page, "Scope", "Notes · this Mac");
            kv(page, "Leaves Mac", "Never · Demo");
        }
    }
}

fn notify_body(view: &View<'_>, page: &mut String) {
    match view.notify_demo {
        NotifyDemo::Alerts => {
            kv(page, "Pause failed", "On · Demo");
            kv(page, "Stop complete", "On · Demo");
            kv(page, "Capture start", "Off");
        }
        NotifyDemo::Muted => {
            kv(page, "Pause failed", "Off");
            kv(page, "Stop complete", "Off");
            kv(page, "Capture start", "Off");
        }
        NotifyDemo::Quiet => {
            kv(page, "Pause failed", "On · Demo");
            kv(page, "Stop complete", "Off");
            kv(page, "Capture start", "Off");
        }
    }
}

fn diagnostics_body(view: &View<'_>, page: &mut String) {
    match view.diagnostics_demo {
        DiagnosticsDemo::Running => {
            kv(page, "Source", "Notes · local");
            kv(page, "Owner path", "Checking…");
            kv(page, "Journal", "Held · Demo");
        }
        DiagnosticsDemo::Pass => {
            kv(page, "Source", "Notes · enrolled");
            kv(page, "Owner path", "Reachable · Demo");
            kv(page, "Journal", "Writable · Demo");
        }
        DiagnosticsDemo::Ready => {
            kv(page, "Source", "Notes · local");
            kv(page, "Owner path", "Idle");
            kv(page, "Leaves Mac", "Never · Demo");
        }
    }
}

fn failed_body(view: &View<'_>, page: &mut String) {
    match failed_kind(view) {
        FailedDemo::Retrying => {
            kv(page, "Recorder", "Restarting…");
            kv(page, "Session", "Still open");
            kv(page, "Enroll", "Unchanged");
        }
        FailedDemo::Live => {
            kv(page, "Recorder", "Failed · retry available");
            kv(page, "Session", "Live");
            kv(page, "Enroll", "Unchanged");
        }
        FailedDemo::Stopped => {
            kv(page, "Recorder", "Idle");
            kv(page, "Session", "Ended");
            kv(page, "Enroll", "Unchanged");
        }
        FailedDemo::Failed => {
            kv(page, "Recorder", "Failed");
            kv(page, "Session", "Open · not writing");
            kv(page, "Enroll", "Unchanged");
        }
    }
}

fn backup_body(view: &View<'_>, page: &mut String) {
    if view.live_capture() {
        kv(page, "Scope", "Notes · live");
        kv(page, "Last backup", "7d ago · Demo");
        kv(page, "Hint", "Capture stops before copy");
    } else if view.backup_demo == BackupDemo::Backing {
        kv(page, "Scope", "Notes · local");
        kv(page, "Target", "Owner backup · Demo");
        kv(page, "Size", "~240 KB · Demo");
    } else if view.backup_demo == BackupDemo::Done {
        kv(page, "Scope", "Notes · this Mac");
        kv(page, "Last backup", "Just now · Demo");
        kv(page, "Leaves Mac", "Never · Demo");
    } else {
        kv(page, "Scope", "Notes · local");
        kv(page, "Last backup", "7d ago · Demo");
        kv(page, "Leaves Mac", "Never · Demo");
    }
}

fn history_body(view: &View<'_>, page: &mut String) {
    match history_kind(view) {
        HistoryDemo::Enroll => {
            kv(page, "Sessions", "None yet");
            kv(page, "Source", "Notes · not enrolled");
            kv(page, "Hint", "History fills after Stop");
        }
        HistoryDemo::Empty => {
            kv(page, "Sessions", "None yet");
            kv(page, "Source", "Notes · local");
            kv(page, "Retention", "This Mac only");
        }
    }
    page.push_str("<div class=empty><b>No sessions yet</b><br>Notes sessions will list here after Stop.</div>");
}

fn contact_body(view: &View<'_>, page: &mut String) {
    match view.contact_demo {
        ContactDemo::Compose => {
            kv(page, "Topic", "Notes Owner · Demo");
            kv(page, "Include diagnostics", "Off");
            kv(page, "Sends", "Never yet · Demo");
        }
        ContactDemo::Sent => {
            kv(page, "Topic", "Notes Owner · Demo");
            kv(page, "Include diagnostics", "Off");
            kv(page, "Ticket", "demo-000 · fiction");
        }
        ContactDemo::Ready => {
            kv(page, "Channel", "Mail · Demo");
            kv(page, "Scope", "Notes · this Mac");
            kv(page, "Telemetry", "Off");
        }
    }
}

fn disk_body(view: &View<'_>, page: &mut String) {
    if view.live_capture() {
        kv(page, "Scope", "Notes · live");
        kv(page, "Free space", "~180 MB · Demo");
        kv(page, "Hint", "Capture stops before trim");
    } else if view.disk_demo == DiskDemo::Freeing {
        kv(page, "Scope", "Notes · local");
        kv(page, "Free space", "Working… · Demo");
        kv(page, "Journal", "Held · Demo");
    } else if view.disk_demo == DiskDemo::Freed {
        kv(page, "Scope", "Notes · this Mac");
        kv(page, "Free space", "~1.2 GB · Demo");
        kv(page, "Leaves Mac", "Never · Demo");
    } else {
        kv(page, "Scope", "Notes · local");
        kv(page, "Free space", "~180 MB · Demo");
        kv(page, "Leaves Mac", "Never · Demo");
    }
}

fn rate_body(view: &View<'_>, page: &mut String) {
    match view.rate_demo {
        RateDemo::Waiting => {
            kv(page, "Scope", "Notes · local");
            kv(page, "Window", "~30s · Demo");
            kv(page, "Queue", "Held · Demo");
        }
        RateDemo::Clear => {
            kv(page, "Scope", "Notes · this Mac");
            kv(page, "Window", "Open · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
        RateDemo::Limited => {
            kv(page, "Scope", "Notes · local");
            kv(page, "Window", "~30s · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
    }
}

fn migrate_body(view: &View<'_>, page: &mut String) {
    match view.migrate_demo {
        MigrateDemo::Ready => {
            kv(page, "Scope", "Notes · local");
            kv(page, "From", "v0 · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
        MigrateDemo::Migrating => {
            kv(page, "Scope", "Notes · local");
            kv(page, "From", "v0 · Demo");
            kv(page, "To", "v1 · Demo");
        }
        MigrateDemo::Migrated => {
            kv(page, "Scope", "Notes · this Mac");
            kv(page, "Layout", "v1 · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
    }
}

fn a11y_body(view: &View<'_>, page: &mut String) {
    match view.a11y_demo {
        A11yDemo::Motion => {
            kv(page, "Focus ring", "Visible · Demo");
            kv(page, "Motion", "Reduced · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
        A11yDemo::Contrast => {
            kv(page, "Focus ring", "Strong · Demo");
            kv(page, "Contrast", "High · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
        A11yDemo::Tips => {
            kv(page, "Focus ring", "Visible · Demo");
            kv(page, "Motion", "System · Demo");
            kv(page, "Leaves Mac", "Never · Demo");
        }
    }
}
fn pending_body(view: &View<'_>, page: &mut String) {
    let notes = match view.pending_demo {
        PendingDemo::Confirmed => "Enrolled",
        PendingDemo::Cancelled => "Not enrolled",
        PendingDemo::Pending => "Requested · not confirmed",
    };
    page.push_str("<div class=src>");
    page.push_str(NOTES);
    page.push_str("<span>Notes<small>");
    page.push_str(notes);
    page.push_str("</small></span></div>");
    page.push_str("<div class=\"src dim\">");
    page.push_str("<span class=chrome aria-hidden=true></span>");
    page.push_str("<span>Chrome<small>Design only · not granted</small></span></div>");
}

fn whatsnew_body(view: &View<'_>, page: &mut String) {
    if view.whatsnew_demo == WhatsNewDemo::Dismissed {
        kv(page, "Version", "0.1.1 · Demo");
        kv(page, "Feed", "Fiction · Demo");
        return;
    }
    page.push_str(
        "<div class=pref><span><b>0.1.1 · Demo</b><small>Sparse Owner plates · Pause/Stop stay live</small></span></div>",
    );
    page.push_str(
        "<div class=pref><span><b>Notes enroll</b><small>Requested ≠ confirmed · Chrome design-only</small></span></div>",
    );
    page.push_str(
        "<div class=pref><span><b>Size · Demo</b><small>~12 MB · fiction</small></span></div>",
    );
}

fn feedback_body(page: &mut String) {
    kv(page, "Channel", "In-app · Demo");
    kv(page, "Leaves Mac", "Never · Demo");
    kv(page, "Telemetry", "Off");
}

fn switch(page: &mut String, href: &str, on: bool) {
    page.push_str("<form method=post action=\"");
    page.push_str(href);
    page.push_str("\"><button type=submit class=\"sw");
    if on {
        page.push_str(" on");
    }
    page.push_str("\" role=switch aria-checked=");
    page.push_str(if on { "true" } else { "false" });
    page.push_str("><i></i></button></form>");
}

fn paused_stop(view: &View<'_>, page: &mut String) {
    if view.happening == "Paused" {
        action(page, "/stop", "Stop", !view.stop_completed, "danger");
    }
}

fn recording_controls(view: &View<'_>, page: &mut String) {
    if matches!(view.happening, "Recording" | "Pause failed") {
        action(page, "/pause", "Pause", true, "quiet");
        action(page, "/stop", "Stop", !view.stop_completed, "danger");
    }
}

fn unenroll_body(page: &mut String) {
    page.push_str("<div class=src>");
    page.push_str(NOTES);
    page.push_str("<span>Notes<small>Enrolled</small></span></div>");
    page.push_str("<div class=\"src dim\">");
    page.push_str("<span class=chrome aria-hidden=true></span>");
    page.push_str("<span>Chrome<small>Design only · not granted</small></span></div>");
}

fn sources_body(enrolled: bool, source: &str, page: &mut String) {
    if !enrolled {
        page.push_str("<p class=line>Enroll Notes to begin a session.</p>");
        return;
    }
    page.push_str("<div class=src>");
    page.push_str(NOTES);
    page.push_str("<span>");
    page.push_str(&esc(source));
    page.push_str("<small>Enrolled</small></span></div>");
    page.push_str("<div class=\"src dim\">");
    page.push_str("<span class=chrome aria-hidden=true></span>");
    page.push_str("<span>Chrome<small>Design only · not granted</small></span></div>");
}

fn sample(page: &mut String, chrome: bool, blurb: &str, app: &str, when: &str) {
    page.push_str("<li>");
    if chrome {
        page.push_str("<span class=chrome aria-hidden=true></span>");
    } else {
        page.push_str(NOTES);
    }
    page.push_str("<span class=who><b>");
    page.push_str(&esc(blurb));
    page.push_str("</b><small>");
    page.push_str(app);
    page.push_str(" · Sample</small></span><span class=when>");
    page.push_str(when);
    page.push_str("</span></li>");
}

fn chip(page: &mut String, tone: Tone, label: &str) {
    page.push_str("<span class=\"chip ");
    page.push_str(match tone {
        Tone::Ok => "ok",
        Tone::Warn => "warn",
        Tone::Danger => "danger",
        Tone::Muted => "muted",
    });
    page.push_str("\"><i></i><span id=badge>");
    page.push_str(&esc(label));
    page.push_str("</span></span>");
}

fn action(page: &mut String, href: &str, label: &str, enabled: bool, class: &str) {
    if enabled {
        page.push_str("<form method=post action=\"");
        page.push_str(href);
        page.push_str("\">");
    }
    page.push_str("<button type=submit");
    if !class.is_empty() {
        page.push_str(" class=");
        page.push_str(class);
    }
    if !enabled {
        page.push_str(" disabled");
    }
    page.push('>');
    page.push_str(label);
    page.push_str("</button>");
    if enabled {
        page.push_str("</form>");
    }
}

fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    Ok,
    Redirect,
    Forbidden,
    Close,
}

const MAX_REQUEST: usize = 4096;

pub fn serve(session: &mut super::OwnerPanel, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|_| "bind_failed")?;
    for incoming in listener.incoming() {
        let mut stream = incoming.map_err(|_| "accept_failed")?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let req = read_request(&mut stream);
        let (method, route, query) = routed_request(&req);
        let status = dispatch(session, method, route, &query, header(&req, "Origin"), port);
        match status {
            Status::Forbidden => {
                let _ = stream.write_all(
                    b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                );
            }
            Status::Redirect | Status::Close => {
                let _ = stream.write_all(
                    b"HTTP/1.1 303 See Other\r\nLocation: /\r\nConnection: close\r\n\r\n",
                );
            }
            Status::Ok => {
                let body = page(session, route, &query);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        }
        if status == Status::Close {
            break;
        }
    }
    Ok(())
}

pub(crate) fn page(session: &super::OwnerPanel, route: &str, query: &str) -> String {
    if route == "/get" {
        super::install::render(super::install::phase(query))
    } else {
        render(&session.view())
    }
}

pub(crate) fn dispatch(
    session: &mut super::OwnerPanel,
    method: &str,
    route: &str,
    query: &str,
    origin: Option<&str>,
    port: u16,
) -> Status {
    if method == "POST" {
        if !local_origin(origin, port) {
            return Status::Forbidden;
        }
        if route == "/close" {
            if session.view().quit_demo != super::QuitDemo::Confirm {
                let _ = session.command("quit", "");
                return Status::Redirect;
            }
            let _ = session.command("close", "");
            return Status::Close;
        }
        let arg = routed_arg(method, route, query);
        let _ = session.command(route.trim_start_matches('/'), &arg);
        if route == "/quit" && session.view().closed {
            return Status::Close;
        }
        return Status::Redirect;
    }
    if route == "/inspect" {
        let q = form_q(query);
        let _ = session.command("inspect", &q);
    } else if matches!(
        route,
        "/home"
            | "/context"
            | "/storage"
            | "/session"
            | "/journal"
            | "/sources"
            | "/offline"
            | "/denied"
            | "/unreachable"
            | "/forget-confirm"
            | "/cancel"
            | "/settings"
            | "/about"
            | "/help"
            | "/quit"
            | "/update"
            | "/shortcuts"
            | "/welcome"
            | "/account"
            | "/privacy"
            | "/restart"
            | "/search"
            | "/sync"
            | "/export"
            | "/cache"
            | "/notify"
            | "/interrupt"
            | "/unenroll"
            | "/battery"
            | "/releases"
            | "/diagnostics"
            | "/backup"
            | "/history"
            | "/contact"
            | "/disk"
            | "/rate"
            | "/migrate"
            | "/a11y"
            | "/failed"
            | "/pending"
            | "/whatsnew"
            | "/feedback"
            | "/reconnect"
            | "/crash"
            | "/signout"
            | "/login"
            | "/mic"
            | "/suspend"
            | "/wipe"
            | "/quiet"
            | "/display"
            | "/thermal"
            | "/rename"
            | "/exportdone"
            | "/permission"
            | "/updateinstall"
            | "/share"
            | "/archive"
            | "/locked"
            | "/sourcegone"
            | "/diagnosticsdemo"
            | "/move"
            | "/timezone"
            | "/exportfailed"
            | "/clipboard"
            | "/resetsettings"
            | "/language"
            | "/metered"
            | "/devicebusy"
            | "/clearrecent"
            | "/appearance"
            | "/vpn"
            | "/focusassist"
            | "/forgetdevice"
            | "/locale"
            | "/lowmemory"
            | "/screensharing"
            | "/removeenroll"
            | "/scale"
            | "/bluetooth"
            | "/extdisplay"
            | "/pauseall"
            | "/orientation"
            | "/printer"
            | "/hotspot"
            | "/resumeall"
            | "/nightlight"
            | "/inputlanguage"
            | "/powersave"
            | "/stopall"
            | "/fontsize"
            | "/contrast"
            | "/headphones"
            | "/airplane"
    ) {
        let arg = routed_arg(method, route, query);
        let _ = session.command(route.trim_start_matches('/'), &arg);
    }
    Status::Ok
}

fn local_origin(origin: Option<&str>, port: u16) -> bool {
    let Some(origin) = origin else {
        return false;
    };
    let rest = origin
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| origin.strip_prefix("http://localhost:"))
        .or_else(|| origin.strip_prefix("http://[::1]:"));
    rest.is_some_and(|value| value.parse::<u16>() == Ok(port))
}

fn header<'a>(req: &'a str, name: &str) -> Option<&'a str> {
    req.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn read_request(stream: &mut impl Read) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    while buf.len() < MAX_REQUEST {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n.min(MAX_REQUEST - buf.len())]),
        }
        let Some(head) = header_end(&buf) else {
            continue;
        };
        if let Some(want) = declared_body_len(&buf[..head]) {
            let need = head + want.min(MAX_REQUEST - head);
            while buf.len() < need {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n.min(need - buf.len())]),
                }
            }
            buf.truncate(need.min(buf.len()));
        }
        break;
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
pub(crate) fn read_chunks(chunks: &[&[u8]]) -> String {
    struct Seq<'a> {
        chunks: &'a [&'a [u8]],
        i: usize,
    }
    impl Read for Seq<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(chunk) = self.chunks.get(self.i) else {
                return Ok(0);
            };
            self.i += 1;
            let n = chunk.len().min(buf.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        }
    }
    read_request(&mut Seq { chunks, i: 0 })
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn declared_body_len(headers: &[u8]) -> Option<usize> {
    header(std::str::from_utf8(headers).ok()?, "Content-Length")?
        .parse()
        .ok()
}

pub(crate) fn routed_request(req: &str) -> (&str, &str, String) {
    let start = req.split("\r\n").next().unwrap_or("");
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    (method, route, posted_query(method, query, req))
}

fn posted_query(method: &str, query: &str, req: &str) -> String {
    if method != "POST" {
        return query.to_string();
    }
    let body = form_urlencoded_body(req);
    if body.is_empty() {
        query.to_string()
    } else if query.is_empty() {
        body.to_string()
    } else {
        format!("{body}&{query}")
    }
}

fn form_urlencoded_body(req: &str) -> &str {
    let media = header(req, "Content-Type")
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .unwrap_or("");
    if !media.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        return "";
    }
    req.split_once("\r\n\r\n")
        .map(|(_, body)| body.trim_end_matches(['\0', '\r', '\n']))
        .unwrap_or("")
}

fn form_q(query: &str) -> String {
    query
        .split('&')
        .find_map(|part| part.strip_prefix("q="))
        .map(percent_decode)
        .unwrap_or_else(|| super::CANARY.to_string())
}

fn execute_on_go(route: &str) -> bool {
    matches!(
        route,
        "/cache"
            | "/restart"
            | "/backup"
            | "/disk"
            | "/interrupt"
            | "/unenroll"
            | "/crash"
            | "/signout"
            | "/suspend"
            | "/wipe"
            | "/rename"
            | "/archive"
            | "/locked"
            | "/move"
            | "/resetsettings"
            | "/clearrecent"
            | "/forgetdevice"
            | "/removeenroll"
            | "/pauseall"
            | "/resumeall"
            | "/stopall"
            | "/quit"
    )
}

fn execute_on_get(route: &str) -> bool {
    execute_on_go(route)
        || matches!(
            route,
            "/failed"
                | "/pending"
                | "/whatsnew"
                | "/feedback"
                | "/reconnect"
                | "/login"
                | "/mic"
                | "/quiet"
                | "/display"
                | "/thermal"
                | "/exportdone"
                | "/permission"
                | "/updateinstall"
                | "/share"
                | "/archive"
                | "/locked"
                | "/sourcegone"
                | "/diagnosticsdemo"
                | "/move"
                | "/timezone"
                | "/exportfailed"
                | "/clipboard"
                | "/resetsettings"
                | "/language"
                | "/metered"
                | "/devicebusy"
                | "/clearrecent"
                | "/appearance"
                | "/vpn"
                | "/focusassist"
                | "/forgetdevice"
                | "/locale"
                | "/lowmemory"
                | "/screensharing"
                | "/removeenroll"
                | "/scale"
                | "/bluetooth"
                | "/extdisplay"
                | "/pauseall"
                | "/orientation"
                | "/printer"
                | "/hotspot"
                | "/resumeall"
                | "/nightlight"
                | "/inputlanguage"
                | "/powersave"
                | "/stopall"
                | "/fontsize"
                | "/contrast"
                | "/headphones"
                | "/airplane"
        )
}

fn routed_arg(method: &str, route: &str, query: &str) -> String {
    if route == "/record" {
        return form_q(query);
    }
    if !matches!(
        route,
        "/journal"
            | "/settings"
            | "/about"
            | "/help"
            | "/denied"
            | "/update"
            | "/shortcuts"
            | "/welcome"
            | "/account"
            | "/privacy"
            | "/restart"
            | "/search"
            | "/sync"
            | "/export"
            | "/cache"
            | "/notify"
            | "/backup"
            | "/disk"
            | "/interrupt"
            | "/unenroll"
            | "/diagnostics"
            | "/history"
            | "/contact"
            | "/rate"
            | "/migrate"
            | "/a11y"
            | "/failed"
            | "/pending"
            | "/whatsnew"
            | "/feedback"
            | "/reconnect"
            | "/crash"
            | "/signout"
            | "/login"
            | "/mic"
            | "/suspend"
            | "/wipe"
            | "/quiet"
            | "/display"
            | "/thermal"
            | "/rename"
            | "/exportdone"
            | "/permission"
            | "/updateinstall"
            | "/share"
            | "/archive"
            | "/locked"
            | "/sourcegone"
            | "/diagnosticsdemo"
            | "/move"
            | "/timezone"
            | "/exportfailed"
            | "/clipboard"
            | "/resetsettings"
            | "/language"
            | "/metered"
            | "/devicebusy"
            | "/clearrecent"
            | "/appearance"
            | "/vpn"
            | "/focusassist"
            | "/forgetdevice"
            | "/locale"
            | "/lowmemory"
            | "/screensharing"
            | "/removeenroll"
            | "/scale"
            | "/bluetooth"
            | "/extdisplay"
            | "/pauseall"
            | "/orientation"
            | "/printer"
            | "/hotspot"
            | "/resumeall"
            | "/nightlight"
            | "/inputlanguage"
            | "/powersave"
            | "/stopall"
            | "/fontsize"
            | "/contrast"
            | "/headphones"
            | "/airplane"
            | "/quit"
    ) {
        return String::new();
    }
    if method != "POST" && execute_on_get(route) {
        return String::new();
    }
    form_arg(query)
}

fn form_arg(query: &str) -> String {
    query
        .split('&')
        .find_map(|part| part.strip_prefix("q="))
        .map(percent_decode)
        .unwrap_or_default()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex(hi), hex(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_plus_and_hex() {
        assert_eq!(percent_decode("C%2B%2B"), "C++");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("%20ok"), " ok");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn local_origin_accepts_loopback_only() {
        assert!(local_origin(Some("http://127.0.0.1:17463"), 17463));
        assert!(local_origin(Some("http://localhost:17463"), 17463));
        assert!(local_origin(Some("http://[::1]:17463"), 17463));
        assert!(!local_origin(None, 17463));
        assert!(!local_origin(Some("https://evil.example"), 17463));
        assert!(!local_origin(Some("http://127.0.0.1:9"), 17463));
        assert!(!local_origin(Some("http://127.0.0.1:17463.evil"), 17463));
        assert!(!local_origin(Some("null"), 17463));
    }

    #[test]
    fn get_does_not_forward_execute_go() {
        assert_eq!(routed_arg("GET", "/cache", "q=go"), "");
        assert_eq!(routed_arg("GET", "/restart", "q=go"), "");
        assert_eq!(routed_arg("GET", "/backup", "q=go"), "");
        assert_eq!(routed_arg("GET", "/disk", "q=go"), "");
        assert_eq!(routed_arg("GET", "/interrupt", "q=go"), "");
        assert_eq!(routed_arg("GET", "/unenroll", "q=go"), "");
        assert_eq!(routed_arg("POST", "/cache", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/restart", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/backup", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/disk", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/interrupt", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/unenroll", "q=go"), "go");
        assert_eq!(routed_arg("GET", "/sync", "q=syncing"), "syncing");
        assert_eq!(routed_arg("GET", "/search", "q=empty"), "empty");
        assert_eq!(routed_arg("GET", "/rate", "q=waiting"), "waiting");
        assert_eq!(routed_arg("GET", "/migrate", "q=ready"), "ready");
        assert_eq!(routed_arg("GET", "/a11y", "q=motion"), "motion");
        assert_eq!(routed_arg("GET", "/failed", "q=retry"), "");
        assert_eq!(routed_arg("GET", "/failed", "q=retrying"), "");
        assert_eq!(routed_arg("GET", "/failed", "q=go"), "");
        assert_eq!(routed_arg("GET", "/pending", "q=confirmed"), "");
        assert_eq!(routed_arg("GET", "/pending", "q=go"), "");
        assert_eq!(routed_arg("GET", "/whatsnew", "q=dismissed"), "");
        assert_eq!(routed_arg("GET", "/whatsnew", "q=go"), "");
        assert_eq!(routed_arg("GET", "/feedback", "q=sent"), "");
        assert_eq!(routed_arg("GET", "/feedback", "q=go"), "");
        assert_eq!(routed_arg("POST", "/failed", "q=retry"), "retry");
        assert_eq!(routed_arg("POST", "/failed", "q=retrying"), "retrying");
        assert_eq!(routed_arg("POST", "/failed", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/pending", "q=confirmed"), "confirmed");
        assert_eq!(routed_arg("POST", "/whatsnew", "q=dismissed"), "dismissed");
        assert_eq!(routed_arg("POST", "/feedback", "q=sent"), "sent");
        assert_eq!(routed_arg("GET", "/reconnect", "q=go"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=go"), "");
        assert_eq!(routed_arg("GET", "/signout", "q=go"), "");
        assert_eq!(routed_arg("GET", "/login", "q=go"), "");
        assert_eq!(routed_arg("GET", "/login", "q=on"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=resumed"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=started"), "");
        assert_eq!(routed_arg("POST", "/reconnect", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/crash", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/signout", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/login", "q=on"), "on");
        assert_eq!(routed_arg("POST", "/crash", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/crash", "q=again"), "again");
        assert_eq!(routed_arg("POST", "/crash", "q=resumed"), "resumed");
        assert_eq!(routed_arg("POST", "/crash", "q=started"), "started");
        assert_eq!(routed_arg("GET", "/mic", "q=go"), "");
        assert_eq!(routed_arg("GET", "/mic", "q=unmute"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=go"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=resumed"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=started"), "");
        assert_eq!(routed_arg("GET", "/wipe", "q=go"), "");
        assert_eq!(routed_arg("GET", "/quiet", "q=go"), "");
        assert_eq!(routed_arg("GET", "/quiet", "q=off"), "");
        assert_eq!(routed_arg("POST", "/mic", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/mic", "q=unmute"), "unmute");
        assert_eq!(routed_arg("POST", "/suspend", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/suspend", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/suspend", "q=again"), "again");
        assert_eq!(routed_arg("POST", "/suspend", "q=resumed"), "resumed");
        assert_eq!(routed_arg("POST", "/suspend", "q=started"), "started");
        assert_eq!(routed_arg("POST", "/wipe", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/quiet", "q=on"), "on");
        assert_eq!(routed_arg("GET", "/display", "q=go"), "");
        assert_eq!(routed_arg("GET", "/display", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/thermal", "q=go"), "");
        assert_eq!(routed_arg("GET", "/thermal", "q=noted"), "");
        assert_eq!(routed_arg("GET", "/rename", "q=go"), "");
        assert_eq!(routed_arg("GET", "/rename", "q=Desk+Mac"), "");
        assert_eq!(routed_arg("GET", "/exportdone", "q=go"), "");
        assert_eq!(routed_arg("GET", "/exportdone", "q=saved"), "");
        assert_eq!(routed_arg("POST", "/display", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/thermal", "q=noted"), "noted");
        assert_eq!(routed_arg("POST", "/rename", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/rename", "q=Desk+Mac"), "Desk Mac");
        assert_eq!(routed_arg("POST", "/exportdone", "q=saved"), "saved");
        assert_eq!(routed_arg("GET", "/permission", "q=go"), "");
        assert_eq!(routed_arg("GET", "/updateinstall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/updateinstall", "q=done"), "");
        assert_eq!(routed_arg("GET", "/share", "q=go"), "");
        assert_eq!(routed_arg("GET", "/share", "q=copied"), "");
        assert_eq!(routed_arg("GET", "/archive", "q=go"), "");
        assert_eq!(routed_arg("GET", "/archive", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/permission", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/updateinstall", "q=done"), "done");
        assert_eq!(routed_arg("POST", "/share", "q=copied"), "copied");
        assert_eq!(routed_arg("POST", "/archive", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/archive", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/locked", "q=go"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=again"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=resumed"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=started"), "");
        assert_eq!(routed_arg("GET", "/sourcegone", "q=go"), "");
        assert_eq!(routed_arg("GET", "/sourcegone", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/diagnosticsdemo", "q=go"), "");
        assert_eq!(routed_arg("GET", "/diagnosticsdemo", "q=sent"), "");
        assert_eq!(routed_arg("GET", "/move", "q=go"), "");
        assert_eq!(routed_arg("GET", "/move", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/locked", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/locked", "q=again"), "again");
        assert_eq!(routed_arg("POST", "/locked", "q=resumed"), "resumed");
        assert_eq!(routed_arg("POST", "/locked", "q=started"), "started");
        assert_eq!(routed_arg("POST", "/locked", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/sourcegone", "q=stop"), "stop");
        assert_eq!(routed_arg("POST", "/diagnosticsdemo", "q=sent"), "sent");
        assert_eq!(routed_arg("POST", "/move", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/move", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/timezone", "q=go"), "");
        assert_eq!(routed_arg("GET", "/timezone", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/timezone", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/exportfailed", "q=go"), "");
        assert_eq!(routed_arg("GET", "/exportfailed", "q=retry"), "");
        assert_eq!(routed_arg("GET", "/clipboard", "q=go"), "");
        assert_eq!(routed_arg("GET", "/clipboard", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/resetsettings", "q=go"), "");
        assert_eq!(routed_arg("GET", "/resetsettings", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/timezone", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/exportfailed", "q=retry"), "retry");
        assert_eq!(routed_arg("POST", "/clipboard", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/resetsettings", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/resetsettings", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/language", "q=go"), "");
        assert_eq!(routed_arg("GET", "/language", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/language", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/metered", "q=go"), "");
        assert_eq!(routed_arg("GET", "/metered", "q=anyway"), "");
        assert_eq!(routed_arg("GET", "/devicebusy", "q=go"), "");
        assert_eq!(routed_arg("GET", "/devicebusy", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/clearrecent", "q=go"), "");
        assert_eq!(routed_arg("GET", "/clearrecent", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/language", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/metered", "q=anyway"), "anyway");
        assert_eq!(routed_arg("POST", "/devicebusy", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/clearrecent", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/clearrecent", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/appearance", "q=go"), "");
        assert_eq!(routed_arg("GET", "/appearance", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/appearance", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/vpn", "q=go"), "");
        assert_eq!(routed_arg("GET", "/vpn", "q=more"), "");
        assert_eq!(routed_arg("GET", "/focusassist", "q=go"), "");
        assert_eq!(routed_arg("GET", "/focusassist", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/forgetdevice", "q=go"), "");
        assert_eq!(routed_arg("GET", "/forgetdevice", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/appearance", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/vpn", "q=more"), "more");
        assert_eq!(routed_arg("POST", "/focusassist", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/forgetdevice", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/forgetdevice", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/locale", "q=go"), "");
        assert_eq!(routed_arg("GET", "/locale", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/locale", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/lowmemory", "q=go"), "");
        assert_eq!(routed_arg("GET", "/lowmemory", "q=free"), "");
        assert_eq!(routed_arg("GET", "/screensharing", "q=go"), "");
        assert_eq!(routed_arg("GET", "/screensharing", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/removeenroll", "q=go"), "");
        assert_eq!(routed_arg("GET", "/removeenroll", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/locale", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/lowmemory", "q=free"), "free");
        assert_eq!(routed_arg("POST", "/screensharing", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/removeenroll", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/removeenroll", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/scale", "q=go"), "");
        assert_eq!(routed_arg("GET", "/scale", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/scale", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/bluetooth", "q=go"), "");
        assert_eq!(routed_arg("GET", "/bluetooth", "q=switched"), "");
        assert_eq!(routed_arg("GET", "/extdisplay", "q=go"), "");
        assert_eq!(routed_arg("GET", "/extdisplay", "q=arranged"), "");
        assert_eq!(routed_arg("GET", "/pauseall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/pauseall", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/pauseall", "q=paused"), "");
        assert_eq!(routed_arg("POST", "/scale", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/bluetooth", "q=switched"), "switched");
        assert_eq!(routed_arg("POST", "/extdisplay", "q=arranged"), "arranged");
        assert_eq!(routed_arg("POST", "/pauseall", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/pauseall", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/orientation", "q=go"), "");
        assert_eq!(routed_arg("GET", "/orientation", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/orientation", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/printer", "q=go"), "");
        assert_eq!(routed_arg("GET", "/printer", "q=printed"), "");
        assert_eq!(routed_arg("GET", "/hotspot", "q=go"), "");
        assert_eq!(routed_arg("GET", "/hotspot", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=again"), "");
        assert_eq!(routed_arg("POST", "/orientation", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/printer", "q=printed"), "printed");
        assert_eq!(routed_arg("POST", "/hotspot", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/resumeall", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/resumeall", "q=ask"), "ask");
        assert_eq!(routed_arg("POST", "/resumeall", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/resumeall", "q=again"), "again");
        assert_eq!(routed_arg("GET", "/nightlight", "q=go"), "");
        assert_eq!(routed_arg("GET", "/nightlight", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/inputlanguage", "q=go"), "");
        assert_eq!(routed_arg("GET", "/inputlanguage", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/inputlanguage", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/powersave", "q=go"), "");
        assert_eq!(routed_arg("GET", "/powersave", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/stopall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/stopall", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/stopall", "q=stopped"), "");
        assert_eq!(routed_arg("POST", "/nightlight", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/inputlanguage", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/powersave", "q=kept"), "kept");
        assert_eq!(routed_arg("POST", "/stopall", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/stopall", "q=ask"), "ask");
        assert_eq!(routed_arg("POST", "/stopall", "q=stopped"), "stopped");
        assert_eq!(routed_arg("GET", "/fontsize", "q=go"), "");
        assert_eq!(routed_arg("GET", "/fontsize", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/fontsize", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/contrast", "q=go"), "");
        assert_eq!(routed_arg("GET", "/contrast", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/contrast", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/headphones", "q=go"), "");
        assert_eq!(routed_arg("GET", "/headphones", "q=switched"), "");
        assert_eq!(routed_arg("GET", "/airplane", "q=go"), "");
        assert_eq!(routed_arg("GET", "/airplane", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/quit", "q=go"), "");
        assert_eq!(routed_arg("GET", "/quit", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/quit", "q=quit"), "");
        assert_eq!(routed_arg("POST", "/fontsize", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/contrast", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/headphones", "q=switched"), "switched");
        assert_eq!(routed_arg("POST", "/airplane", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/quit", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/quit", "q=ask"), "ask");
        assert_eq!(routed_arg("POST", "/quit", "q=quit"), "quit");
    }

    #[test]
    fn post_rename_reads_form_body_q() {
        let enter = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17508\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        let (method, route, query) = routed_request(enter);
        assert_eq!(method, "POST");
        assert_eq!(route, "/rename");
        assert_eq!(routed_arg(method, route, &query), "Office Pi");

        let charset = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Content-Type: application/x-www-form-urlencoded; charset=UTF-8\r\n",
            "\r\n",
            "q=Lab+NUC",
        );
        assert_eq!(
            routed_arg("POST", "/rename", &routed_request(charset).2),
            "Lab NUC"
        );

        let confirm = "POST /rename?q=go HTTP/1.1\r\n\r\n";
        assert_eq!(
            routed_arg("POST", "/rename", &routed_request(confirm).2),
            "go"
        );

        let both = concat!(
            "POST /rename?q=Desk+Mac HTTP/1.1\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        assert_eq!(
            routed_arg("POST", "/rename", &routed_request(both).2),
            "Office Pi"
        );

        let get = concat!(
            "GET /rename HTTP/1.1\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        assert_eq!(routed_arg("GET", "/rename", &routed_request(get).2), "");

        let other = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Content-Type: text/plain\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        assert_eq!(routed_arg("POST", "/rename", &routed_request(other).2), "");
    }

    #[test]
    fn read_request_joins_split_content_length_body() {
        let head = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17509\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 11\r\n",
            "\r\n",
        );
        let joined = read_chunks(&[head.as_bytes(), b"q=Office+Pi"]);
        let (method, route, query) = routed_request(&joined);
        assert_eq!((method, route), ("POST", "/rename"));
        assert_eq!(routed_arg(method, route, &query), "Office Pi");

        let joined = read_chunks(&[
            b"POST /rename HTTP/1.1\r\nOrigin: http://127.0.0.1:17509\r\n",
            b"Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 11\r\n\r\n",
            b"q=Office+Pi",
        ]);
        let (method, route, query) = routed_request(&joined);
        assert_eq!(routed_arg(method, route, &query), "Office Pi");
    }
}
