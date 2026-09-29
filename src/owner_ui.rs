//! Thin owner chrome over [`crate::owner::OwnerControls`].
//! Happening is the confirmed phrase. Start/pause/revoke stay requested until poll.

mod html;
mod install;
#[cfg(test)]
mod rehearsal_tests;

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::owner::{
    Confirmed, Enrollment, JournalAvailability, OwnerControls, RehearsalConfig, SessionLife,
};
use crate::runtime::PauseFailure;
use crate::storage::VerifiedCipher;

pub use html::serve;

const BUNDLE: &str = "com.fixture.notes";
const CANARY: &str = "bra63ownercanary";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Last {
    None,
    Start,
    Pause,
    Stop,
    Revoke,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Glance {
    Home,
    Session,
    Context,
    Storage,
    Stopped,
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
    ScreenSharing,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OfflineKind {
    Offline,
    Denied,
    Unreachable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum JournalDemo {
    Live,
    Chrome,
    Notes,
    Empty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AboutDemo {
    Version,
    Build,
    Channel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HelpDemo {
    Sparse,
    Docs,
    Mail,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeniedDemo {
    Denied,
    Opening,
    Granted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UpdateDemo {
    Available,
    Installing,
    Current,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShortcutsDemo {
    Sparse,
    Capture,
    Global,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WelcomeDemo {
    Welcome,
    Enrolling,
    Ready,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccountDemo {
    ThisMac,
    SignedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrivacyDemo {
    Local,
    Cleared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SearchDemo {
    NoMatches,
    EmptyQuery,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SyncDemo {
    Current,
    Syncing,
    Offline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExportDemo {
    Ready,
    Exporting,
    Exported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotifyDemo {
    Quiet,
    Alerts,
    Muted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiagnosticsDemo {
    Ready,
    Running,
    Pass,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackupDemo {
    Due,
    Backing,
    Done,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoryDemo {
    Empty,
    Enroll,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContactDemo {
    Ready,
    Compose,
    Sent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiskDemo {
    Low,
    Freeing,
    Freed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RateDemo {
    Limited,
    Waiting,
    Clear,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MigrateDemo {
    Ready,
    Migrating,
    Migrated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum A11yDemo {
    Tips,
    Motion,
    Contrast,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FailedDemo {
    Failed,
    Retrying,
    Live,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PendingDemo {
    Pending,
    Confirmed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WhatsNewDemo {
    Notes,
    Dismissed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FeedbackDemo {
    Compose,
    Sent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReconnectDemo {
    Waiting,
    Recording,
    Restored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CrashDemo {
    Offer,
    Resumed,
    Started,
    DiscardConfirm,
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SignOutDemo {
    Confirm,
    SigningOut,
    SignedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MicDemo {
    Muted,
    Recording,
    Unmuted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SuspendDemo {
    Offer,
    Resumed,
    Started,
    DiscardConfirm,
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WipeDemo {
    Confirm,
    Wiping,
    Wiped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DisplayDemo {
    Idle,
    Recording,
    Kept,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ThermalDemo {
    Warn,
    Noted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RenameDemo {
    Edit,
    Confirm,
    Done,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExportDoneDemo {
    Ready,
    Saved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UpdateInstallDemo {
    Installing,
    Ready,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShareDemo {
    Link,
    Copied,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ArchiveDemo {
    Request,
    Confirm,
    Archived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LockedDemo {
    Offer,
    Resume,
    Again,
    DiscardConfirm,
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceGoneDemo {
    Default,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiagnosticsReportDemo {
    Idle,
    Copied,
    Sent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MoveDemo {
    Request,
    Confirm,
    Moved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TimezoneDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExportFailedDemo {
    Idle,
    Retried,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClipboardDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResetSettingsDemo {
    Request,
    Confirm,
    Reset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LanguageDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MeteredDemo {
    Idle,
    Anyway,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeviceBusyDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClearRecentDemo {
    Request,
    Confirm,
    Cleared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AppearanceDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VpnDemo {
    Idle,
    More,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FocusAssistDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ForgetDeviceDemo {
    Request,
    Confirm,
    Forgotten,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LocaleDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LowMemoryDemo {
    Idle,
    Freed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScreenSharingDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RemoveEnrollDemo {
    Request,
    Confirm,
    Removed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScaleDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BluetoothDemo {
    Idle,
    Switched,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExtDisplayDemo {
    Idle,
    Arranged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PauseAllDemo {
    Request,
    Confirm,
    Paused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrientationDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrinterDemo {
    Idle,
    Printed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HotspotDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResumeAllDemo {
    Request,
    Confirm,
    Resumed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NightLightDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InputLanguageDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PowerSaveDemo {
    Idle,
    Kept,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StopAllDemo {
    Request,
    Confirm,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FontSizeDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContrastDemo {
    Idle,
    Recording,
    Kept,
    StopFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HeadphonesDemo {
    Idle,
    Switched,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AirplaneDemo {
    Idle,
    Opened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QuitDemo {
    Request,
    Confirm,
    Quit,
}

pub struct Hit {
    pub source: String,
    pub wall_start: String,
    pub wall_end: String,
    pub text: Zeroizing<String>,
    pub truncated: bool,
}

pub struct View<'a> {
    pub permitted: &'static str,
    pub happening: &'static str,
    pub retained: String,
    pub journal_available: bool,
    pub failure: Option<&'static str>,
    pub closed: bool,
    pub stop_completed: bool,
    pub start_unacked: bool,
    pub revoke_unacked: bool,
    pub demo_fail: bool,
    pub(crate) glance: Glance,
    pub forgotten: bool,
    pub inspected: bool,
    pub forget_unacked: bool,
    pub(crate) offline_kind: OfflineKind,
    pub(crate) journal_demo: JournalDemo,
    pub(crate) settings_launch: bool,
    pub(crate) settings_keep: bool,
    pub(crate) about_demo: AboutDemo,
    pub(crate) help_demo: HelpDemo,
    pub(crate) denied_demo: DeniedDemo,
    pub(crate) update_demo: UpdateDemo,
    pub(crate) shortcuts_demo: ShortcutsDemo,
    pub(crate) welcome_demo: WelcomeDemo,
    pub(crate) account_demo: AccountDemo,
    pub(crate) privacy_demo: PrivacyDemo,
    pub(crate) search_demo: SearchDemo,
    pub(crate) restarting: bool,
    pub(crate) sync_demo: SyncDemo,
    pub(crate) export_demo: ExportDemo,
    pub(crate) notify_demo: NotifyDemo,
    pub(crate) clearing: bool,
    pub(crate) diagnostics_demo: DiagnosticsDemo,
    pub(crate) backup_demo: BackupDemo,
    pub(crate) history_demo: HistoryDemo,
    pub(crate) contact_demo: ContactDemo,
    pub(crate) disk_demo: DiskDemo,
    pub(crate) rate_demo: RateDemo,
    pub(crate) migrate_demo: MigrateDemo,
    pub(crate) a11y_demo: A11yDemo,
    pub(crate) failed_demo: FailedDemo,
    pub(crate) pending_demo: PendingDemo,
    pub(crate) whatsnew_demo: WhatsNewDemo,
    pub(crate) feedback_demo: FeedbackDemo,
    pub(crate) reconnect_demo: ReconnectDemo,
    pub(crate) crash_demo: CrashDemo,
    pub(crate) signout_demo: SignOutDemo,
    pub(crate) login_on: bool,
    pub(crate) login_saved: bool,
    pub(crate) mic_demo: MicDemo,
    pub(crate) suspend_demo: SuspendDemo,
    pub(crate) wipe_demo: WipeDemo,
    pub(crate) quiet_on: bool,
    pub(crate) quiet_saved: bool,
    pub(crate) display_demo: DisplayDemo,
    pub(crate) thermal_demo: ThermalDemo,
    pub(crate) rename_demo: RenameDemo,
    pub(crate) export_done_demo: ExportDoneDemo,
    pub(crate) update_install_demo: UpdateInstallDemo,
    pub(crate) share_demo: ShareDemo,
    pub(crate) archive_demo: ArchiveDemo,
    pub(crate) locked_demo: LockedDemo,
    pub(crate) source_gone_demo: SourceGoneDemo,
    pub(crate) diagnostics_report_demo: DiagnosticsReportDemo,
    pub(crate) move_demo: MoveDemo,
    pub(crate) timezone_demo: TimezoneDemo,
    pub(crate) export_failed_demo: ExportFailedDemo,
    pub(crate) clipboard_demo: ClipboardDemo,
    pub(crate) reset_settings_demo: ResetSettingsDemo,
    pub(crate) language_demo: LanguageDemo,
    pub(crate) metered_demo: MeteredDemo,
    pub(crate) device_busy_demo: DeviceBusyDemo,
    pub(crate) clear_recent_demo: ClearRecentDemo,
    pub(crate) recent_cleared: bool,
    pub(crate) appearance_demo: AppearanceDemo,
    pub(crate) vpn_demo: VpnDemo,
    pub(crate) focus_assist_demo: FocusAssistDemo,
    pub(crate) forget_device_demo: ForgetDeviceDemo,
    pub(crate) device_forgotten: bool,
    pub(crate) locale_demo: LocaleDemo,
    pub(crate) low_memory_demo: LowMemoryDemo,
    pub(crate) screen_sharing_demo: ScreenSharingDemo,
    pub(crate) remove_enroll_demo: RemoveEnrollDemo,
    pub(crate) enroll_removed: bool,
    pub(crate) scale_demo: ScaleDemo,
    pub(crate) bluetooth_demo: BluetoothDemo,
    pub(crate) ext_display_demo: ExtDisplayDemo,
    pub(crate) pause_all_demo: PauseAllDemo,
    pub(crate) orientation_demo: OrientationDemo,
    pub(crate) printer_demo: PrinterDemo,
    pub(crate) hotspot_demo: HotspotDemo,
    pub(crate) resume_all_demo: ResumeAllDemo,
    pub(crate) night_light_demo: NightLightDemo,
    pub(crate) input_language_demo: InputLanguageDemo,
    pub(crate) power_save_demo: PowerSaveDemo,
    pub(crate) stop_all_demo: StopAllDemo,
    pub(crate) font_size_demo: FontSizeDemo,
    pub(crate) contrast_demo: ContrastDemo,
    pub(crate) headphones_demo: HeadphonesDemo,
    pub(crate) airplane_demo: AirplaneDemo,
    pub(crate) quit_demo: QuitDemo,
    pub(crate) device_name: &'a str,
    pub(crate) rename_draft: &'a str,
    pub(crate) journal_path: &'a str,
    pub hits: &'a [Hit],
}

impl View<'_> {
    pub(crate) fn live_capture(&self) -> bool {
        self.start_unacked
            || self.revoke_unacked
            || self.demo_fail
            || !matches!(self.happening, "Idle" | "Paused" | "Stopped")
    }
}

pub struct OwnerPanel {
    controls: Option<OwnerControls>,
    last: Last,
    failure: Option<String>,
    closed: bool,
    blocked: bool,
    stop_completed: bool,
    hits: Vec<Hit>,
    rehearsal: bool,
    demo_fail: bool,
    glance: Glance,
    forgotten: bool,
    inspected: bool,
    forget_unacked: bool,
    offline_kind: OfflineKind,
    journal_demo: JournalDemo,
    settings_launch: bool,
    settings_keep: bool,
    about_demo: AboutDemo,
    help_demo: HelpDemo,
    denied_demo: DeniedDemo,
    update_demo: UpdateDemo,
    shortcuts_demo: ShortcutsDemo,
    welcome_demo: WelcomeDemo,
    account_demo: AccountDemo,
    privacy_demo: PrivacyDemo,
    search_demo: SearchDemo,
    restarting: bool,
    sync_demo: SyncDemo,
    export_demo: ExportDemo,
    notify_demo: NotifyDemo,
    clearing: bool,
    diagnostics_demo: DiagnosticsDemo,
    backup_demo: BackupDemo,
    history_demo: HistoryDemo,
    contact_demo: ContactDemo,
    disk_demo: DiskDemo,
    rate_demo: RateDemo,
    migrate_demo: MigrateDemo,
    a11y_demo: A11yDemo,
    failed_demo: FailedDemo,
    pending_demo: PendingDemo,
    whatsnew_demo: WhatsNewDemo,
    feedback_demo: FeedbackDemo,
    reconnect_demo: ReconnectDemo,
    crash_demo: CrashDemo,
    signout_demo: SignOutDemo,
    login_on: bool,
    login_saved: bool,
    mic_demo: MicDemo,
    suspend_demo: SuspendDemo,
    wipe_demo: WipeDemo,
    quiet_on: bool,
    quiet_saved: bool,
    display_demo: DisplayDemo,
    thermal_demo: ThermalDemo,
    rename_demo: RenameDemo,
    export_done_demo: ExportDoneDemo,
    update_install_demo: UpdateInstallDemo,
    share_demo: ShareDemo,
    archive_demo: ArchiveDemo,
    locked_demo: LockedDemo,
    source_gone_demo: SourceGoneDemo,
    diagnostics_report_demo: DiagnosticsReportDemo,
    move_demo: MoveDemo,
    timezone_demo: TimezoneDemo,
    export_failed_demo: ExportFailedDemo,
    clipboard_demo: ClipboardDemo,
    reset_settings_demo: ResetSettingsDemo,
    language_demo: LanguageDemo,
    metered_demo: MeteredDemo,
    device_busy_demo: DeviceBusyDemo,
    clear_recent_demo: ClearRecentDemo,
    recent_cleared: bool,
    appearance_demo: AppearanceDemo,
    vpn_demo: VpnDemo,
    focus_assist_demo: FocusAssistDemo,
    forget_device_demo: ForgetDeviceDemo,
    device_forgotten: bool,
    locale_demo: LocaleDemo,
    low_memory_demo: LowMemoryDemo,
    screen_sharing_demo: ScreenSharingDemo,
    remove_enroll_demo: RemoveEnrollDemo,
    enroll_removed: bool,
    scale_demo: ScaleDemo,
    bluetooth_demo: BluetoothDemo,
    ext_display_demo: ExtDisplayDemo,
    pause_all_demo: PauseAllDemo,
    orientation_demo: OrientationDemo,
    printer_demo: PrinterDemo,
    hotspot_demo: HotspotDemo,
    resume_all_demo: ResumeAllDemo,
    night_light_demo: NightLightDemo,
    input_language_demo: InputLanguageDemo,
    power_save_demo: PowerSaveDemo,
    stop_all_demo: StopAllDemo,
    font_size_demo: FontSizeDemo,
    contrast_demo: ContrastDemo,
    headphones_demo: HeadphonesDemo,
    airplane_demo: AirplaneDemo,
    quit_demo: QuitDemo,
    device_name: String,
    rename_draft: String,
    journal_path: String,
    forget_return: Glance,
}

impl OwnerPanel {
    pub fn open(library: &Path, directory: &Path) -> Result<Self, String> {
        let cipher = VerifiedCipher::load(library)?;
        let key = random_key()?;
        Self::open_with(&cipher, directory, key.as_ref(), true)
    }

    pub fn open_with_key(
        library: &Path,
        directory: &Path,
        key: &[u8],
        create: bool,
    ) -> Result<Self, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::open_with(&cipher, directory, key, create)
    }

    pub fn open_rehearsal(
        library: &Path,
        directory: &Path,
        key: &[u8],
        create: bool,
        config: RehearsalConfig,
    ) -> Result<Self, String> {
        Self::open_rehearsal_with_ax(library, directory, key, create, config, None)
    }

    pub(crate) fn open_rehearsal_with_ax(
        library: &Path,
        directory: &Path,
        key: &[u8],
        create: bool,
        config: RehearsalConfig,
        ax: Option<crate::runtime::ax::LiveAx>,
    ) -> Result<Self, String> {
        let selected = ax.is_some();
        let controls = match ax {
            #[cfg(target_os = "macos")]
            Some(ax) => {
                OwnerControls::open_rehearsal_with_ax(library, directory, key, create, config, ax)
            }
            #[cfg(not(target_os = "macos"))]
            Some(_) => Err("rehearsal_platform_unavailable".into()),
            None => OwnerControls::open_rehearsal(library, directory, key, create, config),
        }?;
        let mut panel = Self::wrap(controls);
        if !create || selected {
            panel.last = Last::Pause;
            panel.glance = Glance::Session;
        }
        Ok(panel)
    }

    fn open_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
    ) -> Result<Self, String> {
        let mut panel = Self::wrap(OwnerControls::open_with(cipher, directory, key, create)?);
        if !create {
            panel.last = Last::Pause;
            panel.glance = Glance::Session;
        }
        Ok(panel)
    }

    fn wrap(controls: OwnerControls) -> Self {
        let rehearsal = controls.is_rehearsal();
        let journal_path = controls.directory().to_string_lossy().into_owned();
        Self {
            controls: Some(controls),
            last: Last::None,
            failure: None,
            closed: false,
            blocked: false,
            stop_completed: false,
            hits: Vec::new(),
            rehearsal,
            demo_fail: false,
            glance: Glance::Home,
            forgotten: false,
            inspected: false,
            forget_unacked: false,
            offline_kind: OfflineKind::Offline,
            journal_demo: JournalDemo::Live,
            settings_launch: false,
            settings_keep: true,
            about_demo: AboutDemo::Version,
            help_demo: HelpDemo::Sparse,
            denied_demo: DeniedDemo::Denied,
            update_demo: UpdateDemo::Available,
            shortcuts_demo: ShortcutsDemo::Sparse,
            welcome_demo: WelcomeDemo::Welcome,
            account_demo: AccountDemo::ThisMac,
            privacy_demo: PrivacyDemo::Local,
            search_demo: SearchDemo::NoMatches,
            restarting: false,
            sync_demo: SyncDemo::Current,
            export_demo: ExportDemo::Ready,
            notify_demo: NotifyDemo::Quiet,
            clearing: false,
            diagnostics_demo: DiagnosticsDemo::Ready,
            backup_demo: BackupDemo::Due,
            history_demo: HistoryDemo::Empty,
            contact_demo: ContactDemo::Ready,
            disk_demo: DiskDemo::Low,
            rate_demo: RateDemo::Limited,
            migrate_demo: MigrateDemo::Migrated,
            a11y_demo: A11yDemo::Tips,
            failed_demo: FailedDemo::Failed,
            pending_demo: PendingDemo::Pending,
            whatsnew_demo: WhatsNewDemo::Notes,
            feedback_demo: FeedbackDemo::Compose,
            reconnect_demo: ReconnectDemo::Waiting,
            crash_demo: CrashDemo::Offer,
            signout_demo: SignOutDemo::Confirm,
            login_on: false,
            login_saved: false,
            mic_demo: MicDemo::Muted,
            suspend_demo: SuspendDemo::Offer,
            wipe_demo: WipeDemo::Confirm,
            quiet_on: true,
            quiet_saved: false,
            display_demo: DisplayDemo::Idle,
            thermal_demo: ThermalDemo::Warn,
            rename_demo: RenameDemo::Edit,
            export_done_demo: ExportDoneDemo::Ready,
            update_install_demo: UpdateInstallDemo::Installing,
            share_demo: ShareDemo::Link,
            archive_demo: ArchiveDemo::Request,
            locked_demo: LockedDemo::Offer,
            source_gone_demo: SourceGoneDemo::Default,
            diagnostics_report_demo: DiagnosticsReportDemo::Idle,
            move_demo: MoveDemo::Request,
            timezone_demo: TimezoneDemo::Idle,
            export_failed_demo: ExportFailedDemo::Idle,
            clipboard_demo: ClipboardDemo::Idle,
            reset_settings_demo: ResetSettingsDemo::Request,
            language_demo: LanguageDemo::Idle,
            metered_demo: MeteredDemo::Idle,
            device_busy_demo: DeviceBusyDemo::Idle,
            clear_recent_demo: ClearRecentDemo::Request,
            recent_cleared: false,
            appearance_demo: AppearanceDemo::Idle,
            vpn_demo: VpnDemo::Idle,
            focus_assist_demo: FocusAssistDemo::Idle,
            forget_device_demo: ForgetDeviceDemo::Request,
            device_forgotten: false,
            locale_demo: LocaleDemo::Idle,
            low_memory_demo: LowMemoryDemo::Idle,
            screen_sharing_demo: ScreenSharingDemo::Idle,
            remove_enroll_demo: RemoveEnrollDemo::Request,
            enroll_removed: false,
            scale_demo: ScaleDemo::Idle,
            bluetooth_demo: BluetoothDemo::Idle,
            ext_display_demo: ExtDisplayDemo::Idle,
            pause_all_demo: PauseAllDemo::Request,
            orientation_demo: OrientationDemo::Idle,
            printer_demo: PrinterDemo::Idle,
            hotspot_demo: HotspotDemo::Idle,
            resume_all_demo: ResumeAllDemo::Request,
            night_light_demo: NightLightDemo::Idle,
            input_language_demo: InputLanguageDemo::Idle,
            power_save_demo: PowerSaveDemo::Idle,
            stop_all_demo: StopAllDemo::Request,
            font_size_demo: FontSizeDemo::Idle,
            contrast_demo: ContrastDemo::Idle,
            headphones_demo: HeadphonesDemo::Idle,
            airplane_demo: AirplaneDemo::Idle,
            quit_demo: QuitDemo::Request,
            device_name: String::from("Studio NUC"),
            rename_draft: String::from("Studio NUC"),
            journal_path,
            forget_return: Glance::Home,
        }
    }

    pub fn unavailable() -> Self {
        Self {
            controls: None,
            last: Last::None,
            failure: None,
            closed: false,
            blocked: false,
            stop_completed: false,
            hits: Vec::new(),
            rehearsal: false,
            demo_fail: false,
            glance: Glance::Offline,
            forgotten: false,
            inspected: false,
            forget_unacked: false,
            offline_kind: OfflineKind::Offline,
            journal_demo: JournalDemo::Live,
            settings_launch: false,
            settings_keep: true,
            about_demo: AboutDemo::Version,
            help_demo: HelpDemo::Sparse,
            denied_demo: DeniedDemo::Denied,
            update_demo: UpdateDemo::Available,
            shortcuts_demo: ShortcutsDemo::Sparse,
            welcome_demo: WelcomeDemo::Welcome,
            account_demo: AccountDemo::ThisMac,
            privacy_demo: PrivacyDemo::Local,
            search_demo: SearchDemo::NoMatches,
            restarting: false,
            sync_demo: SyncDemo::Current,
            export_demo: ExportDemo::Ready,
            notify_demo: NotifyDemo::Quiet,
            clearing: false,
            diagnostics_demo: DiagnosticsDemo::Ready,
            backup_demo: BackupDemo::Due,
            history_demo: HistoryDemo::Empty,
            contact_demo: ContactDemo::Ready,
            disk_demo: DiskDemo::Low,
            rate_demo: RateDemo::Limited,
            migrate_demo: MigrateDemo::Migrated,
            a11y_demo: A11yDemo::Tips,
            failed_demo: FailedDemo::Failed,
            pending_demo: PendingDemo::Pending,
            whatsnew_demo: WhatsNewDemo::Notes,
            feedback_demo: FeedbackDemo::Compose,
            reconnect_demo: ReconnectDemo::Waiting,
            crash_demo: CrashDemo::Offer,
            signout_demo: SignOutDemo::Confirm,
            login_on: false,
            login_saved: false,
            mic_demo: MicDemo::Muted,
            suspend_demo: SuspendDemo::Offer,
            wipe_demo: WipeDemo::Confirm,
            quiet_on: true,
            quiet_saved: false,
            display_demo: DisplayDemo::Idle,
            thermal_demo: ThermalDemo::Warn,
            rename_demo: RenameDemo::Edit,
            export_done_demo: ExportDoneDemo::Ready,
            update_install_demo: UpdateInstallDemo::Installing,
            share_demo: ShareDemo::Link,
            archive_demo: ArchiveDemo::Request,
            locked_demo: LockedDemo::Offer,
            source_gone_demo: SourceGoneDemo::Default,
            diagnostics_report_demo: DiagnosticsReportDemo::Idle,
            move_demo: MoveDemo::Request,
            timezone_demo: TimezoneDemo::Idle,
            export_failed_demo: ExportFailedDemo::Idle,
            clipboard_demo: ClipboardDemo::Idle,
            reset_settings_demo: ResetSettingsDemo::Request,
            language_demo: LanguageDemo::Idle,
            metered_demo: MeteredDemo::Idle,
            device_busy_demo: DeviceBusyDemo::Idle,
            clear_recent_demo: ClearRecentDemo::Request,
            recent_cleared: false,
            appearance_demo: AppearanceDemo::Idle,
            vpn_demo: VpnDemo::Idle,
            focus_assist_demo: FocusAssistDemo::Idle,
            forget_device_demo: ForgetDeviceDemo::Request,
            device_forgotten: false,
            locale_demo: LocaleDemo::Idle,
            low_memory_demo: LowMemoryDemo::Idle,
            screen_sharing_demo: ScreenSharingDemo::Idle,
            remove_enroll_demo: RemoveEnrollDemo::Request,
            enroll_removed: false,
            scale_demo: ScaleDemo::Idle,
            bluetooth_demo: BluetoothDemo::Idle,
            ext_display_demo: ExtDisplayDemo::Idle,
            pause_all_demo: PauseAllDemo::Request,
            orientation_demo: OrientationDemo::Idle,
            printer_demo: PrinterDemo::Idle,
            hotspot_demo: HotspotDemo::Idle,
            resume_all_demo: ResumeAllDemo::Request,
            night_light_demo: NightLightDemo::Idle,
            input_language_demo: InputLanguageDemo::Idle,
            power_save_demo: PowerSaveDemo::Idle,
            stop_all_demo: StopAllDemo::Request,
            font_size_demo: FontSizeDemo::Idle,
            contrast_demo: ContrastDemo::Idle,
            headphones_demo: HeadphonesDemo::Idle,
            airplane_demo: AirplaneDemo::Idle,
            quit_demo: QuitDemo::Request,
            device_name: String::from("Studio NUC"),
            rename_draft: String::from("Studio NUC"),
            journal_path: String::new(),
            forget_return: Glance::Home,
        }
    }

    pub fn command(&mut self, command: &str, arg: &str) -> Result<(), String> {
        if self.blocked && command != "close" {
            return Err("session_blocked".into());
        }
        if !matches!(command, "pause" | "poll" | "stop" | "close")
            && self
                .controls
                .as_ref()
                .is_some_and(|c| c.check_deadline().is_err())
        {
            self.block_session();
            return Err("rehearsal_deadline".into());
        }
        let result = match command {
            "enroll" => self.enroll(),
            "start" => self.start(),
            "record" => self.record(arg),
            "pause" => self.pause(),
            "poll" => self.poll(),
            "stop" => self.stop(),
            "revoke" => self.revoke(),
            "forget" => self.forget(),
            "inspect" => self.inspect(arg),
            "fail" => self.simulate_fail(),
            "home" => self.go(Glance::Home),
            "context" => self.go(Glance::Context),
            "storage" => self.go(Glance::Storage),
            "session" => self.go(Glance::Session),
            "journal" => self.journal(arg),
            "sources" => self.go(Glance::Sources),
            "offline" => self.offline(OfflineKind::Offline),
            "denied" => self.denied(arg),
            "unreachable" => self.offline(OfflineKind::Unreachable),
            "forget-confirm" => self.forget_confirm(),
            "cancel" => self.cancel_forget(),
            "settings" => self.settings(arg),
            "about" => self.about(arg),
            "help" => self.help(arg),
            "quit" => self.quit(arg),
            "update" => self.update(arg),
            "shortcuts" => self.shortcuts(arg),
            "welcome" => self.welcome(arg),
            "account" => self.account(arg),
            "privacy" => self.privacy(arg),
            "restart" => self.restart(arg),
            "search" => self.search(arg),
            "sync" => self.sync(arg),
            "export" => self.export(arg),
            "cache" => self.cache(arg),
            "notify" => self.notify(arg),
            "interrupt" => self.interrupt(arg),
            "unenroll" => self.unenroll(arg),
            "battery" => self.battery(),
            "releases" => self.releases(),
            "diagnostics" => self.diagnostics(arg),
            "backup" => self.backup(arg),
            "history" => self.history(arg),
            "contact" => self.contact(arg),
            "disk" => self.disk(arg),
            "rate" => self.rate(arg),
            "migrate" => self.migrate(arg),
            "a11y" => self.a11y(arg),
            "failed" => self.failed(arg),
            "pending" => self.pending(arg),
            "whatsnew" => self.whatsnew(arg),
            "feedback" => self.feedback(arg),
            "reconnect" => self.reconnect(arg),
            "crash" => self.crash(arg),
            "signout" => self.signout(arg),
            "login" => self.login(arg),
            "mic" => self.mic(arg),
            "suspend" => self.suspend(arg),
            "wipe" => self.wipe(arg),
            "quiet" => self.quiet(arg),
            "display" => self.display(arg),
            "thermal" => self.thermal(arg),
            "rename" => self.rename(arg),
            "exportdone" => self.export_done(arg),
            "permission" => self.permission(arg),
            "updateinstall" => self.update_install(arg),
            "share" => self.share(arg),
            "archive" => self.archive(arg),
            "locked" => self.locked(arg),
            "sourcegone" => self.source_gone(arg),
            "diagnosticsdemo" => self.diagnostics_report(arg),
            "move" => self.move_journal(arg),
            "timezone" => self.timezone(arg),
            "exportfailed" => self.export_failed(arg),
            "clipboard" => self.clipboard(arg),
            "resetsettings" => self.reset_settings(arg),
            "language" => self.language(arg),
            "metered" => self.metered(arg),
            "devicebusy" => self.device_busy(arg),
            "clearrecent" => self.clear_recent(arg),
            "appearance" => self.appearance(arg),
            "vpn" => self.vpn(arg),
            "focusassist" => self.focus_assist(arg),
            "forgetdevice" => self.forget_device(arg),
            "locale" => self.locale(arg),
            "lowmemory" => self.low_memory(arg),
            "screensharing" => self.screen_sharing(arg),
            "removeenroll" => self.remove_enroll(arg),
            "scale" => self.scale(arg),
            "bluetooth" => self.bluetooth(arg),
            "extdisplay" => self.ext_display(arg),
            "pauseall" => self.pause_all(arg),
            "orientation" => self.orientation(arg),
            "printer" => self.printer(arg),
            "hotspot" => self.hotspot(arg),
            "resumeall" => self.resume_all(arg),
            "nightlight" => self.night_light(arg),
            "inputlanguage" => self.input_language(arg),
            "powersave" => self.power_save(arg),
            "stopall" => self.stop_all(arg),
            "fontsize" => self.font_size(arg),
            "contrast" => self.contrast(arg),
            "headphones" => self.headphones(arg),
            "airplane" => self.airplane(arg),
            "dismiss" => self.dismiss(),
            "close" => self.close(),
            _ => Err("unknown_command".into()),
        };
        if self
            .controls
            .as_ref()
            .is_some_and(|c| c.check_deadline().is_err())
        {
            let preserve_close = command == "close" && result.is_ok();
            self.block_session();
            if !preserve_close {
                return Err("rehearsal_deadline".into());
            }
        }
        result
    }

    pub fn rehearsal_tick(&mut self, native_allowed: impl FnMut() -> bool) -> Value {
        let Some(controls) = self.controls.as_mut() else {
            return Value::Null;
        };
        if !self.rehearsal || self.closed || self.blocked {
            return Value::Null;
        }
        let result = controls.rehearsal_tick(native_allowed);
        let mut report = controls.rehearsal_report();
        if let Err(reason) = result {
            self.block_session();
            report["status"] = json!("BLOCKED");
            report["reason"] = json!(reason);
        } else {
            report["status"] = json!("REHEARSAL_SAMPLE");
        }
        report["journal_open"] = json!(self.controls.is_some());
        report["barrier_confirmed"] = json!(self.stop_completed);
        report
    }

    pub fn block_session(&mut self) -> bool {
        if !self.blocked {
            self.blocked = true;
            self.hits.clear();
            self.last = Last::Stop;
            self.stop_completed = self
                .controls
                .take()
                .is_none_or(|controls| controls.block_session().is_ok());
            self.failure = Some(if self.stop_completed {
                "session_blocked".into()
            } else {
                "stop_not_confirmed".into()
            });
        }
        self.stop_completed
    }

    pub fn view(&self) -> View<'_> {
        let snap = self.controls.as_ref().map(OwnerControls::snapshot);
        let happening = if self.blocked {
            "Blocked"
        } else {
            happening(
                snap.as_ref().map(|s| s.recording.confirmed),
                self.last,
                self.closed,
            )
        };
        View {
            permitted: match snap.as_ref().map(|s| &s.enrollment) {
                None | Some(Enrollment::Absent) => "none",
                Some(Enrollment::Present {
                    grant_active: true,
                    bundle_id,
                    ..
                }) if self.enroll_removed && bundle_id == BUNDLE => "none",
                Some(Enrollment::Present {
                    grant_active: true, ..
                }) => {
                    if self.rehearsal {
                        "TextEdit window"
                    } else {
                        "Notes"
                    }
                }
                Some(Enrollment::Present {
                    grant_active: false,
                    ..
                }) => "revoked",
            },
            happening,
            retained: match snap.as_ref().map(|s| &s.journal) {
                None | Some(JournalAvailability::Unavailable { .. }) => {
                    "journal unavailable".into()
                }
                Some(JournalAvailability::Available { observations, .. }) => {
                    format!("journal available · {observations}")
                }
            },
            journal_available: matches!(
                snap.as_ref().map(|s| &s.journal),
                Some(JournalAvailability::Available { .. })
            ),
            failure: self.failure_label(snap.as_ref().map(|s| s.recording.confirmed)),
            closed: self.closed
                || snap
                    .as_ref()
                    .is_some_and(|s| s.recording.session == SessionLife::Closed),
            stop_completed: self.stop_completed,
            start_unacked: matches!(self.last, Last::Start) && happening == "Recording",
            revoke_unacked: matches!(self.last, Last::Revoke) && !self.blocked,
            demo_fail: self.demo_fail && !self.blocked,
            glance: self.glance,
            forgotten: self.forgotten,
            inspected: self.inspected,
            forget_unacked: self.forget_unacked,
            offline_kind: self.offline_kind,
            journal_demo: self.journal_demo,
            settings_launch: self.settings_launch,
            settings_keep: self.settings_keep,
            about_demo: self.about_demo,
            help_demo: self.help_demo,
            denied_demo: self.denied_demo,
            update_demo: self.update_demo,
            shortcuts_demo: self.shortcuts_demo,
            welcome_demo: self.welcome_demo,
            account_demo: self.account_demo,
            privacy_demo: self.privacy_demo,
            search_demo: self.search_demo,
            restarting: self.restarting,
            sync_demo: self.sync_demo,
            export_demo: self.export_demo,
            notify_demo: self.notify_demo,
            clearing: self.clearing,
            diagnostics_demo: self.diagnostics_demo,
            backup_demo: self.backup_demo,
            history_demo: self.history_demo,
            contact_demo: self.contact_demo,
            disk_demo: self.disk_demo,
            rate_demo: self.rate_demo,
            migrate_demo: self.migrate_demo,
            a11y_demo: self.a11y_demo,
            failed_demo: self.failed_demo,
            pending_demo: self.pending_demo,
            whatsnew_demo: self.whatsnew_demo,
            feedback_demo: self.feedback_demo,
            reconnect_demo: self.reconnect_demo,
            crash_demo: self.crash_demo,
            signout_demo: self.signout_demo,
            login_on: self.login_on,
            login_saved: self.login_saved,
            mic_demo: self.mic_demo,
            suspend_demo: self.suspend_demo,
            wipe_demo: self.wipe_demo,
            quiet_on: self.quiet_on,
            quiet_saved: self.quiet_saved,
            display_demo: self.display_demo,
            thermal_demo: self.thermal_demo,
            rename_demo: self.rename_demo,
            export_done_demo: self.export_done_demo,
            update_install_demo: self.update_install_demo,
            share_demo: self.share_demo,
            archive_demo: self.archive_demo,
            locked_demo: self.locked_demo,
            source_gone_demo: self.source_gone_demo,
            diagnostics_report_demo: self.diagnostics_report_demo,
            move_demo: self.move_demo,
            timezone_demo: self.timezone_demo,
            export_failed_demo: self.export_failed_demo,
            clipboard_demo: self.clipboard_demo,
            reset_settings_demo: self.reset_settings_demo,
            language_demo: self.language_demo,
            metered_demo: self.metered_demo,
            device_busy_demo: self.device_busy_demo,
            clear_recent_demo: self.clear_recent_demo,
            recent_cleared: self.recent_cleared,
            appearance_demo: self.appearance_demo,
            vpn_demo: self.vpn_demo,
            focus_assist_demo: self.focus_assist_demo,
            forget_device_demo: self.forget_device_demo,
            device_forgotten: self.device_forgotten,
            locale_demo: self.locale_demo,
            low_memory_demo: self.low_memory_demo,
            screen_sharing_demo: self.screen_sharing_demo,
            remove_enroll_demo: self.remove_enroll_demo,
            enroll_removed: self.enroll_removed,
            scale_demo: self.scale_demo,
            bluetooth_demo: self.bluetooth_demo,
            ext_display_demo: self.ext_display_demo,
            pause_all_demo: self.pause_all_demo,
            orientation_demo: self.orientation_demo,
            printer_demo: self.printer_demo,
            hotspot_demo: self.hotspot_demo,
            resume_all_demo: self.resume_all_demo,
            night_light_demo: self.night_light_demo,
            input_language_demo: self.input_language_demo,
            power_save_demo: self.power_save_demo,
            stop_all_demo: self.stop_all_demo,
            font_size_demo: self.font_size_demo,
            contrast_demo: self.contrast_demo,
            headphones_demo: self.headphones_demo,
            airplane_demo: self.airplane_demo,
            quit_demo: self.quit_demo,
            device_name: &self.device_name,
            rename_draft: &self.rename_draft,
            journal_path: &self.journal_path,
            hits: &self.hits,
        }
    }

    pub fn html(&self) -> String {
        html::render(&self.view())
    }

    pub fn view_json(&self) -> Value {
        let view = self.view();
        json!({
            "permitted": view.permitted,
            "happening": view.happening,
            "retained": view.retained,
            "failure": view.failure,
            "closed": view.closed,
            "session_blocked": self.blocked,
            "rehearsal": self.rehearsal,
            "journal_open": self.controls.is_some(),
            "stop_completed": view.stop_completed,
            "hits": view.hits.iter().map(|hit| json!({
                "source": hit.source,
                "wall_start": hit.wall_start,
                "wall_end": hit.wall_end,
                "text": hit.text.as_str(),
                "truncated": hit.truncated
            })).collect::<Vec<_>>()
        })
    }

    fn enroll(&mut self) -> Result<(), String> {
        self.require_live()?.enroll_configured()?;
        self.last = Last::None;
        self.forgotten = false;
        self.enroll_removed = false;
        self.failure = None;
        Ok(())
    }

    fn start(&mut self) -> Result<(), String> {
        let enrollment = self.require_live()?.snapshot().enrollment;
        if self.enroll_removed
            && matches!(
                &enrollment,
                Enrollment::Present { bundle_id, .. } if bundle_id == BUNDLE
            )
        {
            return self.fail("not_enrolled");
        }
        if !matches!(
            enrollment,
            Enrollment::Present {
                grant_active: true,
                ..
            }
        ) {
            return self.fail("not_enrolled");
        }
        self.demo_fail = false;
        self.require_live()?.start()?;
        self.last = Last::Start;
        self.glance = Glance::Session;
        self.stop_completed = false;
        self.forgotten = false;
        self.pause_all_demo = PauseAllDemo::Request;
        self.resume_all_demo = ResumeAllDemo::Request;
        self.stop_all_demo = StopAllDemo::Request;
        self.quit_demo = QuitDemo::Request;
        self.failure = None;
        Ok(())
    }

    fn record(&mut self, text: &str) -> Result<(), String> {
        match self.require_live()?.capture_text(text) {
            Ok(()) => {
                if self.last == Last::Start {
                    self.last = Last::None;
                }
                self.failure = None;
                Ok(())
            }
            Err(reason) => self.fail_owned(reason),
        }
    }

    fn pause(&mut self) -> Result<(), String> {
        let from_failed = self.glance == Glance::Failed;
        self.demo_fail = false;
        self.require_live()?.pause()?;
        self.last = Last::Pause;
        self.failure = None;
        if from_failed {
            self.glance = Glance::Session;
        }
        Ok(())
    }

    fn simulate_fail(&mut self) -> Result<(), String> {
        let view = self.view();
        if view.happening != "Recording" || view.start_unacked {
            return self.fail("not_capturing");
        }
        self.demo_fail = true;
        Ok(())
    }

    fn poll(&mut self) -> Result<(), String> {
        let Some(controls) = self.controls.as_mut() else {
            return self.fail("journal_unavailable");
        };
        let snap = controls.poll();
        if self.last == Last::Stop && snap.recording.confirmed == Confirmed::Paused {
            self.stop_completed = true;
        }
        if self.last == Last::Start && snap.recording.confirmed == Confirmed::Running {
            self.last = Last::None;
        }
        if self.last == Last::Revoke {
            self.last = Last::Pause;
            self.glance = Glance::Stopped;
        }
        self.forget_unacked = false;
        if let Confirmed::Failed { reason } = snap.recording.confirmed {
            self.failure = Some(pause_reason(reason).into());
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        let from_failed = self.glance == Glance::Failed;
        self.demo_fail = false;
        let Some(controls) = self.controls.as_mut() else {
            self.last = Last::Stop;
            self.stop_completed = true;
            if from_failed {
                self.failed_demo = FailedDemo::Stopped;
                self.glance = Glance::Failed;
            }
            return Ok(());
        };
        self.last = Last::Stop;
        self.failure = None;
        match controls.stop() {
            Ok(_) => {
                self.stop_completed = true;
                if from_failed {
                    self.failed_demo = FailedDemo::Stopped;
                    self.glance = Glance::Failed;
                }
                Ok(())
            }
            Err(reason) if reason == "pause_pending" => Ok(()),
            Err(reason) => self.fail_owned(reason),
        }
    }

    fn close(&mut self) -> Result<(), String> {
        self.demo_fail = false;
        if self.blocked {
            self.closed = true;
            return if self.stop_completed {
                Ok(())
            } else {
                Err("stop_not_confirmed".into())
            };
        }
        if let Some(controls) = self.controls.as_mut() {
            let snap = controls.close();
            self.closed = true;
            self.last = Last::Stop;
            if snap.recording.confirmed == Confirmed::Paused {
                self.stop_completed = true;
                Ok(())
            } else {
                self.fail("stop_not_confirmed")
            }
        } else {
            self.closed = true;
            self.stop_completed = true;
            Ok(())
        }
    }

    fn revoke(&mut self) -> Result<(), String> {
        self.demo_fail = false;
        self.require_live()?.revoke()?;
        if self.rehearsal {
            self.hits.clear();
            self.last = Last::Pause;
        } else {
            self.last = Last::Revoke;
        }
        self.failure = None;
        Ok(())
    }

    fn forget(&mut self) -> Result<(), String> {
        self.require_live()?.forget_enrolled_source()?;
        self.hits.clear();
        self.forgotten = true;
        self.inspected = true;
        self.forget_unacked = true;
        self.glance = Glance::Forget;
        self.failure = None;
        Ok(())
    }

    fn forget_confirm(&mut self) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.view().live_capture() {
            return Ok(());
        }
        self.forget_return = match self.glance {
            Glance::Forget => Glance::Stopped,
            other => other,
        };
        self.glance = Glance::Forget;
        Ok(())
    }

    fn cancel_forget(&mut self) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.forget_unacked {
            return Ok(());
        }
        self.glance = self.forget_return;
        Ok(())
    }

    fn inspect(&mut self, query: &str) -> Result<(), String> {
        let Some(controls) = self.controls.as_ref() else {
            self.hits.clear();
            return self.fail("journal_unavailable");
        };
        let records = if query.is_empty() {
            controls.inspect()
        } else {
            controls.search(query)
        };
        match records {
            Ok(rows) => {
                self.failure = None;
                self.inspected = true;
                self.journal_demo = JournalDemo::Live;
                if matches!(
                    self.glance,
                    Glance::Context | Glance::Journal | Glance::Home
                ) {
                    self.glance = Glance::Journal;
                }
                self.hits = rows
                    .into_iter()
                    .map(|row| {
                        let mut text = Zeroizing::new(row.text);
                        let truncated = self.rehearsal && text.len() > 512;
                        if truncated {
                            let mut end = 512;
                            while !text.is_char_boundary(end) {
                                end -= 1;
                            }
                            let preview = Zeroizing::new(text[..end].to_owned());
                            text = preview;
                        }
                        Hit {
                            source: row.bundle_id,
                            wall_start: row.wall_start_utc,
                            wall_end: row.wall_end_utc,
                            text,
                            truncated,
                        }
                    })
                    .collect();
                Ok(())
            }
            Err(reason) => {
                self.hits.clear();
                self.fail_owned(reason)
            }
        }
    }

    fn go(&mut self, glance: Glance) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.glance = glance;
        Ok(())
    }

    fn journal(&mut self, arg: &str) -> Result<(), String> {
        self.journal_demo = match arg {
            "chrome" => JournalDemo::Chrome,
            "notes" => JournalDemo::Notes,
            "empty" => JournalDemo::Empty,
            _ => JournalDemo::Live,
        };
        self.go(Glance::Journal)
    }

    fn offline(&mut self, kind: OfflineKind) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.view().live_capture() {
            return Ok(());
        }
        self.offline_kind = kind;
        self.glance = Glance::Offline;
        Ok(())
    }

    fn denied(&mut self, arg: &str) -> Result<(), String> {
        self.offline(OfflineKind::Denied)?;
        if self.glance == Glance::Offline {
            self.denied_demo = match arg {
                "opening" => DeniedDemo::Opening,
                "granted" => DeniedDemo::Granted,
                _ => DeniedDemo::Denied,
            };
        }
        Ok(())
    }

    fn settings(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        match arg {
            "launch" => self.settings_launch = true,
            "nolaunch" => self.settings_launch = false,
            "nokeep" => self.settings_keep = false,
            "keep" => self.settings_keep = true,
            "defaults" => {
                self.settings_launch = false;
                self.settings_keep = true;
            }
            _ => {}
        }
        self.glance = Glance::Settings;
        Ok(())
    }

    fn about(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.about_demo = match arg {
            "build" => AboutDemo::Build,
            "channel" => AboutDemo::Channel,
            _ => AboutDemo::Version,
        };
        self.glance = Glance::About;
        Ok(())
    }

    fn help(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.help_demo = match arg {
            "docs" => HelpDemo::Docs,
            "mail" => HelpDemo::Mail,
            _ => HelpDemo::Sparse,
        };
        self.glance = Glance::Help;
        Ok(())
    }

    fn quit(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Quit, matches!(arg, "quit" | "quitting" | "done")) {
            return Ok(());
        }
        match arg {
            "go" => {
                if self.quit_demo == QuitDemo::Confirm {
                    self.quit_demo = QuitDemo::Quit;
                    self.glance = Glance::Quit;
                    return self.close();
                }
            }
            "ask" | "confirm" => {
                if self.quit_demo != QuitDemo::Quit {
                    self.quit_demo = QuitDemo::Confirm;
                }
            }
            "quit" | "quitting" if !self.view().live_capture() => {
                self.quit_demo = QuitDemo::Quit;
            }
            _ if self.quit_demo != QuitDemo::Quit => {
                self.quit_demo = QuitDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::Quit;
        Ok(())
    }

    fn update(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.update_demo = match arg {
            "installing" => UpdateDemo::Installing,
            "current" => UpdateDemo::Current,
            _ => UpdateDemo::Available,
        };
        self.glance = Glance::Update;
        Ok(())
    }

    fn shortcuts(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.shortcuts_demo = match arg {
            "capture" => ShortcutsDemo::Capture,
            "global" => ShortcutsDemo::Global,
            _ => ShortcutsDemo::Sparse,
        };
        self.glance = Glance::Shortcuts;
        Ok(())
    }

    fn welcome(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.welcome_demo = match arg {
            "enrolling" => WelcomeDemo::Enrolling,
            "ready" => WelcomeDemo::Ready,
            _ => WelcomeDemo::Welcome,
        };
        self.glance = Glance::Welcome;
        Ok(())
    }

    fn account(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.account_demo = match arg {
            "out" => AccountDemo::SignedOut,
            _ => AccountDemo::ThisMac,
        };
        self.glance = Glance::Account;
        Ok(())
    }

    fn privacy(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.privacy_demo = match arg {
            "cleared" => PrivacyDemo::Cleared,
            _ => PrivacyDemo::Local,
        };
        self.glance = Glance::Privacy;
        Ok(())
    }

    fn restart(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if arg == "go" {
            if self.view().live_capture() {
                self.stop()?;
            }
            if self.view().live_capture() {
                self.restarting = false;
                return self.go(Glance::Session);
            }
            self.restarting = true;
        } else {
            self.restarting = false;
        }
        self.glance = Glance::Restart;
        Ok(())
    }

    fn search(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.search_demo = match arg {
            "empty" => SearchDemo::EmptyQuery,
            _ => SearchDemo::NoMatches,
        };
        self.glance = Glance::Search;
        Ok(())
    }

    fn sync(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.sync_demo = match arg {
            "syncing" => SyncDemo::Syncing,
            "offline" => SyncDemo::Offline,
            _ => SyncDemo::Current,
        };
        self.glance = Glance::Sync;
        Ok(())
    }

    fn export(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.export_demo = match arg {
            "exporting" => ExportDemo::Exporting,
            "exported" => ExportDemo::Exported,
            _ => ExportDemo::Ready,
        };
        self.glance = Glance::Export;
        Ok(())
    }

    fn cache(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if arg == "go" {
            if self.view().live_capture() {
                self.stop()?;
            }
            self.clearing = true;
        } else {
            self.clearing = false;
        }
        self.glance = Glance::Cache;
        Ok(())
    }

    fn notify(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.notify_demo = match arg {
            "alerts" => NotifyDemo::Alerts,
            "muted" => NotifyDemo::Muted,
            _ => NotifyDemo::Quiet,
        };
        self.glance = Glance::Notify;
        Ok(())
    }

    fn interrupt(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if arg == "go" && self.view().live_capture() {
            self.stop()?;
        }
        self.glance = Glance::Interrupted;
        Ok(())
    }

    fn unenroll(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if arg == "go" {
            if self.view().live_capture() {
                self.stop()?;
            }
            if self.view().live_capture() {
                self.glance = Glance::Unenroll;
                return Ok(());
            }
            self.revoke()?;
        }
        self.glance = Glance::Unenroll;
        Ok(())
    }

    fn battery(&mut self) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.glance = Glance::Battery;
        Ok(())
    }

    fn releases(&mut self) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.glance = Glance::Releases;
        Ok(())
    }

    fn diagnostics(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.diagnostics_demo = match arg {
            "running" => DiagnosticsDemo::Running,
            "pass" => DiagnosticsDemo::Pass,
            _ => DiagnosticsDemo::Ready,
        };
        self.glance = Glance::Diagnostics;
        Ok(())
    }

    fn backup(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Backup, matches!(arg, "backing" | "done")) {
            return Ok(());
        }
        self.backup_demo = match arg {
            "go" | "backing" => {
                if arg == "go" && self.view().live_capture() {
                    self.stop()?;
                }
                BackupDemo::Backing
            }
            "done" => BackupDemo::Done,
            _ => BackupDemo::Due,
        };
        self.glance = Glance::Backup;
        Ok(())
    }

    fn history(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.history_demo = match arg {
            "enroll" => HistoryDemo::Enroll,
            _ => HistoryDemo::Empty,
        };
        self.glance = Glance::History;
        Ok(())
    }

    fn contact(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.contact_demo = match arg {
            "compose" => ContactDemo::Compose,
            "sent" => ContactDemo::Sent,
            _ => ContactDemo::Ready,
        };
        self.glance = Glance::Contact;
        Ok(())
    }

    fn disk(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Disk, matches!(arg, "freeing" | "freed")) {
            return Ok(());
        }
        self.disk_demo = match arg {
            "go" | "freeing" => {
                if arg == "go" && self.view().live_capture() {
                    self.stop()?;
                }
                DiskDemo::Freeing
            }
            "freed" => DiskDemo::Freed,
            _ => DiskDemo::Low,
        };
        self.glance = Glance::Disk;
        Ok(())
    }

    fn rate(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.rate_demo = match arg {
            "waiting" => RateDemo::Waiting,
            "clear" => RateDemo::Clear,
            _ => RateDemo::Limited,
        };
        self.glance = Glance::Rate;
        Ok(())
    }

    fn migrate(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.migrate_demo = match arg {
            "ready" => MigrateDemo::Ready,
            "migrating" => MigrateDemo::Migrating,
            _ => MigrateDemo::Migrated,
        };
        self.glance = Glance::Migrate;
        Ok(())
    }

    fn a11y(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.a11y_demo = match arg {
            "motion" => A11yDemo::Motion,
            "contrast" => A11yDemo::Contrast,
            _ => A11yDemo::Tips,
        };
        self.glance = Glance::A11y;
        Ok(())
    }

    fn failed(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Failed, arg == "stopped") {
            return Ok(());
        }
        self.failed_demo = match arg {
            "retry" => {
                if !self.view().live_capture()
                    && matches!(self.view().permitted, "Notes" | "TextEdit window")
                {
                    let _ = self.start();
                }
                FailedDemo::Retrying
            }
            "retrying" => FailedDemo::Retrying,
            "live" => FailedDemo::Live,
            "stopped" => FailedDemo::Stopped,
            _ => FailedDemo::Failed,
        };
        self.glance = Glance::Failed;
        Ok(())
    }

    fn pending(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.pending_demo = match arg {
            "confirmed" => {
                if self.controls.is_some() {
                    let _ = self.enroll();
                }
                PendingDemo::Confirmed
            }
            "cancelled" => PendingDemo::Cancelled,
            _ => PendingDemo::Pending,
        };
        self.glance = Glance::Pending;
        Ok(())
    }

    fn whatsnew(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.whatsnew_demo = match arg {
            "dismissed" => WhatsNewDemo::Dismissed,
            _ => WhatsNewDemo::Notes,
        };
        self.glance = Glance::WhatsNew;
        Ok(())
    }

    fn feedback(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        self.feedback_demo = match arg {
            "sent" => FeedbackDemo::Sent,
            _ => FeedbackDemo::Compose,
        };
        self.glance = Glance::Feedback;
        Ok(())
    }

    fn reconnect(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.reconnect_demo = match arg {
            "live" => ReconnectDemo::Recording,
            "restored" | "go" => ReconnectDemo::Restored,
            _ => ReconnectDemo::Waiting,
        };
        self.glance = Glance::Reconnect;
        Ok(())
    }

    fn crash(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "resume" | "again" => {
                let again = arg == "again";
                if !self.view().live_capture() {
                    let _ = self.start();
                }
                self.crash_demo = if again {
                    CrashDemo::Started
                } else {
                    CrashDemo::Resumed
                };
            }
            "resumed" => self.crash_demo = CrashDemo::Resumed,
            "started" => self.crash_demo = CrashDemo::Started,
            "discard" => self.crash_demo = CrashDemo::DiscardConfirm,
            "go" => {
                if self.crash_demo == CrashDemo::DiscardConfirm && !self.view().live_capture() {
                    self.crash_demo = CrashDemo::Discarded;
                } else if !self.view().live_capture() {
                    self.crash_demo = CrashDemo::DiscardConfirm;
                }
            }
            _ => self.crash_demo = CrashDemo::Offer,
        }
        self.glance = Glance::Crash;
        Ok(())
    }

    fn signout(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::SignOut, arg == "signing") {
            return Ok(());
        }
        match arg {
            "go" => {
                if self.view().live_capture() {
                    self.stop()?;
                }
                if self.view().live_capture() {
                    self.glance = Glance::SignOut;
                    return Ok(());
                }
                self.signout_demo = SignOutDemo::SignedOut;
                self.account_demo = AccountDemo::SignedOut;
            }
            "signing" => self.signout_demo = SignOutDemo::SigningOut,
            _ => self.signout_demo = SignOutDemo::Confirm,
        }
        self.glance = Glance::SignOut;
        Ok(())
    }

    fn login(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        match arg {
            "on" => {
                self.login_on = true;
                self.login_saved = false;
            }
            "off" => {
                self.login_on = false;
                self.login_saved = false;
            }
            "done" => self.login_saved = true,
            _ => {}
        }
        self.glance = Glance::Login;
        Ok(())
    }

    fn mic(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.mic_demo = match arg {
            "live" => MicDemo::Recording,
            "unmute" | "unmuted" | "go" => MicDemo::Unmuted,
            _ => MicDemo::Muted,
        };
        self.glance = Glance::Mic;
        Ok(())
    }

    fn suspend(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "resume" | "again" => {
                let again = arg == "again";
                if !self.view().live_capture() {
                    let _ = self.start();
                }
                self.suspend_demo = if again {
                    SuspendDemo::Started
                } else {
                    SuspendDemo::Resumed
                };
            }
            "resumed" => self.suspend_demo = SuspendDemo::Resumed,
            "started" => self.suspend_demo = SuspendDemo::Started,
            "discard" => self.suspend_demo = SuspendDemo::DiscardConfirm,
            "go" => {
                if self.suspend_demo == SuspendDemo::DiscardConfirm && !self.view().live_capture() {
                    self.suspend_demo = SuspendDemo::Discarded;
                } else if !self.view().live_capture() {
                    self.suspend_demo = SuspendDemo::DiscardConfirm;
                }
            }
            _ => self.suspend_demo = SuspendDemo::Offer,
        }
        self.glance = Glance::Suspend;
        Ok(())
    }

    fn wipe(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Wipe, arg == "wiping") {
            return Ok(());
        }
        match arg {
            "go" => {
                if self.view().live_capture() {
                    self.stop()?;
                }
                if self.view().live_capture() {
                    self.glance = Glance::Wipe;
                    return Ok(());
                }
                if let Some(controls) = self.controls.as_mut()
                    && let Err(reason) = controls.forget_enrolled_source()
                {
                    self.wipe_demo = WipeDemo::Confirm;
                    self.glance = Glance::Wipe;
                    return self.fail_owned(reason);
                }
                self.hits.clear();
                self.forgotten = true;
                self.clearing = true;
                self.wipe_demo = WipeDemo::Wiped;
                self.failure = None;
            }
            "wiping" => self.wipe_demo = WipeDemo::Wiping,
            _ => self.wipe_demo = WipeDemo::Confirm,
        }
        self.glance = Glance::Wipe;
        Ok(())
    }

    fn quiet(&mut self, arg: &str) -> Result<(), String> {
        if !self.aux_ok()? {
            return Ok(());
        }
        match arg {
            "on" => {
                self.quiet_on = true;
                self.quiet_saved = false;
            }
            "off" => {
                self.quiet_on = false;
                self.quiet_saved = false;
            }
            "done" => self.quiet_saved = true,
            _ => {}
        }
        self.glance = Glance::Quiet;
        Ok(())
    }

    fn display(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.display_demo = match arg {
            "live" => DisplayDemo::Recording,
            "keep" | "kept" | "go" => DisplayDemo::Kept,
            _ => DisplayDemo::Idle,
        };
        self.glance = Glance::Display;
        Ok(())
    }

    fn thermal(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Thermal, matches!(arg, "noted" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.thermal_demo = match arg {
            "noted" | "done" => ThermalDemo::Noted,
            _ => ThermalDemo::Warn,
        };
        self.glance = Glance::Thermal;
        Ok(())
    }

    fn rename(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::Rename,
            matches!(arg, "renamed" | "renaming" | "done"),
        ) {
            return Ok(());
        }
        match arg {
            "go" => {
                if self.rename_demo == RenameDemo::Confirm {
                    self.device_name = self.rename_draft.clone();
                    self.rename_demo = RenameDemo::Done;
                }
            }
            "renamed" | "done" => self.rename_demo = RenameDemo::Done,
            "renaming" => self.rename_demo = RenameDemo::Confirm,
            "ask" => {
                if !self.rename_draft.is_empty() && self.rename_draft != self.device_name {
                    self.rename_demo = RenameDemo::Confirm;
                } else {
                    self.rename_demo = RenameDemo::Edit;
                }
            }
            "" | "edit" | "cancel" => self.rename_demo = RenameDemo::Edit,
            other => {
                let draft = other.trim();
                if !draft.is_empty() && draft != self.device_name {
                    self.rename_draft = draft.to_string();
                    self.rename_demo = RenameDemo::Confirm;
                } else {
                    self.rename_demo = RenameDemo::Edit;
                }
            }
        }
        self.glance = Glance::Rename;
        Ok(())
    }

    fn export_done(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::ExportDone, matches!(arg, "saved" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.export_done_demo = match arg {
            "saved" | "done" => ExportDoneDemo::Saved,
            _ => ExportDoneDemo::Ready,
        };
        self.glance = Glance::ExportDone;
        Ok(())
    }

    fn permission(&mut self, _arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.glance = Glance::Permission;
        Ok(())
    }

    fn update_install(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::UpdateInstall, matches!(arg, "done" | "ready")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.update_install_demo = match arg {
            "done" | "ready" => UpdateInstallDemo::Ready,
            _ => UpdateInstallDemo::Installing,
        };
        self.glance = Glance::UpdateInstall;
        Ok(())
    }

    fn share(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Share, arg == "copied") {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.share_demo = if arg == "copied" {
            ShareDemo::Copied
        } else {
            ShareDemo::Link
        };
        self.glance = Glance::Share;
        Ok(())
    }

    fn archive(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.archive_demo == ArchiveDemo::Confirm {
                    if self.view().live_capture() {
                        self.stop()?;
                    }
                    if !self.view().live_capture() {
                        self.archive_demo = ArchiveDemo::Archived;
                    }
                }
            }
            "ask" | "confirm" => {
                if self.archive_demo != ArchiveDemo::Archived {
                    self.archive_demo = ArchiveDemo::Confirm;
                }
            }
            "archived" if !self.view().live_capture() => {
                self.archive_demo = ArchiveDemo::Archived;
            }
            _ if self.archive_demo != ArchiveDemo::Archived => {
                self.archive_demo = ArchiveDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::Archive;
        Ok(())
    }

    fn locked(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "resume" | "again" => {
                let again = arg == "again";
                if !self.view().live_capture() {
                    let _ = self.start();
                    let _ = self.poll();
                }
                self.locked_demo = if again {
                    LockedDemo::Again
                } else {
                    LockedDemo::Resume
                };
            }
            "resumed" => self.locked_demo = LockedDemo::Resume,
            "started" => self.locked_demo = LockedDemo::Again,
            "discard" => self.locked_demo = LockedDemo::DiscardConfirm,
            "go" => {
                if self.locked_demo == LockedDemo::DiscardConfirm && !self.view().live_capture() {
                    self.locked_demo = LockedDemo::Discarded;
                } else if !self.view().live_capture() {
                    self.locked_demo = LockedDemo::DiscardConfirm;
                }
            }
            _ if self.locked_demo != LockedDemo::Discarded && !self.view().live_capture() => {
                self.locked_demo = LockedDemo::Offer;
            }
            _ => {}
        }
        self.glance = Glance::Locked;
        Ok(())
    }

    fn source_gone(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.source_gone_demo = if arg == "stop" {
            SourceGoneDemo::StopFocus
        } else {
            SourceGoneDemo::Default
        };
        self.glance = Glance::SourceGone;
        Ok(())
    }

    fn diagnostics_report(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::DiagnosticsReport, matches!(arg, "sent" | "copied")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.diagnostics_report_demo = match arg {
            "sent" => DiagnosticsReportDemo::Sent,
            "copied" => DiagnosticsReportDemo::Copied,
            _ => DiagnosticsReportDemo::Idle,
        };
        self.glance = Glance::DiagnosticsReport;
        Ok(())
    }

    fn move_journal(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.move_demo == MoveDemo::Confirm {
                    if self.view().live_capture() {
                        self.stop()?;
                    }
                    if !self.view().live_capture() {
                        self.move_demo = MoveDemo::Moved;
                    }
                }
            }
            "ask" | "confirm" => {
                if self.move_demo != MoveDemo::Moved {
                    self.move_demo = MoveDemo::Confirm;
                }
            }
            "moved" if !self.view().live_capture() => {
                self.move_demo = MoveDemo::Moved;
            }
            _ if self.move_demo != MoveDemo::Moved => {
                self.move_demo = MoveDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::Move;
        Ok(())
    }

    fn timezone(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.timezone_demo = match arg {
            "live" => TimezoneDemo::Recording,
            "stop" => TimezoneDemo::StopFocus,
            "keep" | "kept" | "go" => TimezoneDemo::Kept,
            _ => TimezoneDemo::Idle,
        };
        self.glance = Glance::Timezone;
        Ok(())
    }

    fn export_failed(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::ExportFailed,
            matches!(arg, "retry" | "retried" | "done"),
        ) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.export_failed_demo = match arg {
            "retry" | "retried" => ExportFailedDemo::Retried,
            _ => ExportFailedDemo::Idle,
        };
        self.glance = Glance::ExportFailed;
        Ok(())
    }

    fn clipboard(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Clipboard, matches!(arg, "opened" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.clipboard_demo = if arg == "opened" {
            ClipboardDemo::Opened
        } else {
            ClipboardDemo::Idle
        };
        self.glance = Glance::Clipboard;
        Ok(())
    }

    fn reset_settings(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.reset_settings_demo == ResetSettingsDemo::Confirm {
                    if self.view().live_capture() {
                        self.stop()?;
                    }
                    if !self.view().live_capture() {
                        self.apply_pref_defaults();
                        self.reset_settings_demo = ResetSettingsDemo::Reset;
                    }
                }
            }
            "ask" | "confirm" => {
                if self.reset_settings_demo != ResetSettingsDemo::Reset {
                    self.reset_settings_demo = ResetSettingsDemo::Confirm;
                }
            }
            _ if self.reset_settings_demo != ResetSettingsDemo::Reset => {
                self.reset_settings_demo = ResetSettingsDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::ResetSettings;
        Ok(())
    }

    fn language(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.language_demo = match arg {
            "live" => LanguageDemo::Recording,
            "stop" => LanguageDemo::StopFocus,
            "keep" | "kept" | "go" => LanguageDemo::Kept,
            _ => LanguageDemo::Idle,
        };
        self.glance = Glance::Language;
        Ok(())
    }

    fn metered(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Metered, matches!(arg, "anyway" | "used" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.metered_demo = if matches!(arg, "anyway" | "used") {
            MeteredDemo::Anyway
        } else {
            MeteredDemo::Idle
        };
        self.glance = Glance::Metered;
        Ok(())
    }

    fn device_busy(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::DeviceBusy, matches!(arg, "opened" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.device_busy_demo = if arg == "opened" {
            DeviceBusyDemo::Opened
        } else {
            DeviceBusyDemo::Idle
        };
        self.glance = Glance::DeviceBusy;
        Ok(())
    }

    fn clear_recent(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.clear_recent_demo == ClearRecentDemo::Confirm {
                    if self.view().live_capture() {
                        self.stop()?;
                    }
                    if !self.view().live_capture() {
                        self.recent_cleared = true;
                        self.clear_recent_demo = ClearRecentDemo::Cleared;
                    }
                }
            }
            "ask" | "confirm" => {
                if self.clear_recent_demo != ClearRecentDemo::Cleared {
                    self.clear_recent_demo = ClearRecentDemo::Confirm;
                }
            }
            _ if self.clear_recent_demo != ClearRecentDemo::Cleared => {
                self.clear_recent_demo = ClearRecentDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::ClearRecent;
        Ok(())
    }

    fn appearance(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.appearance_demo = match arg {
            "live" => AppearanceDemo::Recording,
            "stop" => AppearanceDemo::StopFocus,
            "keep" | "kept" | "go" => AppearanceDemo::Kept,
            _ => AppearanceDemo::Idle,
        };
        self.glance = Glance::Appearance;
        Ok(())
    }

    fn vpn(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Vpn, matches!(arg, "more" | "learn" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.vpn_demo = if matches!(arg, "more" | "learn") {
            VpnDemo::More
        } else {
            VpnDemo::Idle
        };
        self.glance = Glance::Vpn;
        Ok(())
    }

    fn focus_assist(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::FocusAssist, matches!(arg, "opened" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.focus_assist_demo = if arg == "opened" {
            FocusAssistDemo::Opened
        } else {
            FocusAssistDemo::Idle
        };
        self.glance = Glance::FocusAssist;
        Ok(())
    }

    fn forget_device(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.forget_device_demo == ForgetDeviceDemo::Confirm {
                    if self.view().live_capture() {
                        self.stop()?;
                    }
                    if !self.view().live_capture() {
                        self.device_forgotten = true;
                        self.forget_device_demo = ForgetDeviceDemo::Forgotten;
                    }
                }
            }
            "ask" | "confirm" => {
                if self.forget_device_demo != ForgetDeviceDemo::Forgotten {
                    self.forget_device_demo = ForgetDeviceDemo::Confirm;
                }
            }
            _ if self.forget_device_demo != ForgetDeviceDemo::Forgotten => {
                self.forget_device_demo = ForgetDeviceDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::ForgetDevice;
        Ok(())
    }

    fn locale(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.locale_demo = match arg {
            "live" => LocaleDemo::Recording,
            "stop" => LocaleDemo::StopFocus,
            "keep" | "kept" | "go" => LocaleDemo::Kept,
            _ => LocaleDemo::Idle,
        };
        self.glance = Glance::Locale;
        Ok(())
    }

    fn low_memory(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::LowMemory, matches!(arg, "free" | "freed" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.low_memory_demo = if matches!(arg, "free" | "freed") {
            LowMemoryDemo::Freed
        } else {
            LowMemoryDemo::Idle
        };
        self.glance = Glance::LowMemory;
        Ok(())
    }

    fn screen_sharing(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::ScreenSharing, matches!(arg, "opened" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.screen_sharing_demo = if arg == "opened" {
            ScreenSharingDemo::Opened
        } else {
            ScreenSharingDemo::Idle
        };
        self.glance = Glance::ScreenSharing;
        Ok(())
    }

    fn remove_enroll(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.remove_enroll_demo == RemoveEnrollDemo::Confirm {
                    if self.view().live_capture() {
                        self.stop()?;
                    }
                    if !self.view().live_capture() {
                        self.enroll_removed = true;
                        self.remove_enroll_demo = RemoveEnrollDemo::Removed;
                    }
                }
            }
            "ask" | "confirm" => {
                if self.remove_enroll_demo != RemoveEnrollDemo::Removed {
                    self.remove_enroll_demo = RemoveEnrollDemo::Confirm;
                }
            }
            _ if self.remove_enroll_demo != RemoveEnrollDemo::Removed => {
                self.remove_enroll_demo = RemoveEnrollDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::RemoveEnroll;
        Ok(())
    }

    fn scale(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.scale_demo = match arg {
            "live" => ScaleDemo::Recording,
            "stop" => ScaleDemo::StopFocus,
            "keep" | "kept" | "go" => ScaleDemo::Kept,
            _ => ScaleDemo::Idle,
        };
        self.glance = Glance::Scale;
        Ok(())
    }

    fn bluetooth(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::Bluetooth,
            matches!(arg, "switched" | "switch" | "done"),
        ) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.bluetooth_demo = if matches!(arg, "switched" | "switch") {
            BluetoothDemo::Switched
        } else {
            BluetoothDemo::Idle
        };
        self.glance = Glance::Bluetooth;
        Ok(())
    }

    fn ext_display(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::ExtDisplay,
            matches!(arg, "arranged" | "opened" | "done"),
        ) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.ext_display_demo = if matches!(arg, "arranged" | "opened") {
            ExtDisplayDemo::Arranged
        } else {
            ExtDisplayDemo::Idle
        };
        self.glance = Glance::ExtDisplay;
        Ok(())
    }

    fn pause_all(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.pause_all_demo == PauseAllDemo::Confirm {
                    if self.view().live_capture() {
                        self.pause()?;
                    }
                    self.pause_all_demo = PauseAllDemo::Paused;
                }
            }
            "ask" | "confirm" => {
                if self.pause_all_demo != PauseAllDemo::Paused {
                    self.pause_all_demo = PauseAllDemo::Confirm;
                }
            }
            "paused" if !self.view().live_capture() => {
                self.pause_all_demo = PauseAllDemo::Paused;
            }
            _ if self.pause_all_demo != PauseAllDemo::Paused => {
                self.pause_all_demo = PauseAllDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::PauseAll;
        Ok(())
    }

    fn orientation(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.orientation_demo = match arg {
            "live" => OrientationDemo::Recording,
            "stop" => OrientationDemo::StopFocus,
            "keep" | "kept" | "go" => OrientationDemo::Kept,
            _ => OrientationDemo::Idle,
        };
        self.glance = Glance::Orientation;
        Ok(())
    }

    fn printer(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::Printer,
            matches!(arg, "printed" | "print" | "sample" | "done"),
        ) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.printer_demo = if matches!(arg, "printed" | "print" | "sample") {
            PrinterDemo::Printed
        } else {
            PrinterDemo::Idle
        };
        self.glance = Glance::Printer;
        Ok(())
    }

    fn hotspot(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Hotspot, matches!(arg, "opened" | "open" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.hotspot_demo = if matches!(arg, "opened" | "open") {
            HotspotDemo::Opened
        } else {
            HotspotDemo::Idle
        };
        self.glance = Glance::Hotspot;
        Ok(())
    }

    fn resume_all(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.resume_all_demo == ResumeAllDemo::Resumed && !self.view().live_capture() {
            self.resume_all_demo = ResumeAllDemo::Request;
        }
        match arg {
            "go" => {
                if self.resume_all_demo == ResumeAllDemo::Confirm {
                    if !self.view().live_capture() {
                        self.start()?;
                    }
                    self.resume_all_demo = ResumeAllDemo::Resumed;
                }
            }
            "ask" | "confirm" => {
                if self.resume_all_demo != ResumeAllDemo::Resumed {
                    self.resume_all_demo = ResumeAllDemo::Confirm;
                }
            }
            "resumed" if self.view().live_capture() => {
                self.resume_all_demo = ResumeAllDemo::Resumed;
            }
            _ if self.resume_all_demo != ResumeAllDemo::Resumed => {
                self.resume_all_demo = ResumeAllDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::ResumeAll;
        Ok(())
    }

    fn night_light(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::NightLight,
            matches!(arg, "opened" | "open" | "done"),
        ) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.night_light_demo = if matches!(arg, "opened" | "open") {
            NightLightDemo::Opened
        } else {
            NightLightDemo::Idle
        };
        self.glance = Glance::NightLight;
        Ok(())
    }

    fn input_language(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.input_language_demo = match arg {
            "live" => InputLanguageDemo::Recording,
            "stop" => InputLanguageDemo::StopFocus,
            "keep" | "kept" | "go" => InputLanguageDemo::Kept,
            _ => InputLanguageDemo::Idle,
        };
        self.glance = Glance::InputLanguage;
        Ok(())
    }

    fn power_save(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::PowerSave, matches!(arg, "kept" | "keep" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.power_save_demo = if matches!(arg, "kept" | "keep") {
            PowerSaveDemo::Kept
        } else {
            PowerSaveDemo::Idle
        };
        self.glance = Glance::PowerSave;
        Ok(())
    }

    fn stop_all(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        match arg {
            "go" => {
                if self.stop_all_demo == StopAllDemo::Confirm {
                    if self.view().live_capture() || self.view().happening == "Paused" {
                        self.stop()?;
                    }
                    self.stop_all_demo = StopAllDemo::Stopped;
                }
            }
            "ask" | "confirm" => {
                if self.stop_all_demo != StopAllDemo::Stopped || self.view().happening == "Paused" {
                    self.stop_all_demo = StopAllDemo::Confirm;
                }
            }
            "stopped" if self.view().happening == "Paused" => {}
            "stopped" if !self.view().live_capture() => {
                self.stop_all_demo = StopAllDemo::Stopped;
            }
            _ if self.stop_all_demo != StopAllDemo::Stopped => {
                self.stop_all_demo = StopAllDemo::Request;
            }
            _ => {}
        }
        self.glance = Glance::StopAll;
        Ok(())
    }

    fn font_size(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.font_size_demo = match arg {
            "live" => FontSizeDemo::Recording,
            "stop" => FontSizeDemo::StopFocus,
            "keep" | "kept" | "go" => FontSizeDemo::Kept,
            _ => FontSizeDemo::Idle,
        };
        self.glance = Glance::FontSize;
        Ok(())
    }

    fn contrast(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        self.contrast_demo = match arg {
            "live" => ContrastDemo::Recording,
            "stop" => ContrastDemo::StopFocus,
            "keep" | "kept" | "go" => ContrastDemo::Kept,
            _ => ContrastDemo::Idle,
        };
        self.glance = Glance::Contrast;
        Ok(())
    }

    fn headphones(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(
            Glance::Headphones,
            matches!(arg, "switched" | "switch" | "done"),
        ) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.headphones_demo = if matches!(arg, "switched" | "switch") {
            HeadphonesDemo::Switched
        } else {
            HeadphonesDemo::Idle
        };
        self.glance = Glance::Headphones;
        Ok(())
    }

    fn airplane(&mut self, arg: &str) -> Result<(), String> {
        if self.closed {
            return self.fail("session_closed");
        }
        if self.reject_demo_preview(Glance::Airplane, matches!(arg, "opened" | "open" | "done")) {
            return Ok(());
        }
        if !self.aux_ok()? {
            return Ok(());
        }
        self.airplane_demo = if matches!(arg, "opened" | "open") {
            AirplaneDemo::Opened
        } else {
            AirplaneDemo::Idle
        };
        self.glance = Glance::Airplane;
        Ok(())
    }

    fn apply_pref_defaults(&mut self) {
        self.settings_launch = false;
        self.settings_keep = true;
        self.login_on = false;
        self.login_saved = false;
        self.quiet_on = true;
        self.quiet_saved = false;
        self.notify_demo = NotifyDemo::Quiet;
        self.device_name = String::from("Studio NUC");
        self.rename_draft = String::from("Studio NUC");
    }

    fn dismiss(&mut self) -> Result<(), String> {
        self.demo_fail = false;
        Ok(())
    }

    fn aux_ok(&mut self) -> Result<bool, String> {
        if self.closed {
            self.fail("session_closed")?;
        }
        Ok(!self.view().live_capture())
    }

    fn reject_demo_preview(&mut self, glance: Glance, preview: bool) -> bool {
        // Backup backing/done, Disk freeing/freed, Failed stopped, Sign out signing, Wipe wiping,
        // Thermal noted/done, Rename renamed/renaming/done, ExportDone saved/done,
        // UpdateInstall done/ready, Share copied, DiagnosticsReport sent/copied,
        // ExportFailed retry/retried/done, Clipboard opened/done,
        // Metered anyway/used/done, DeviceBusy opened/done,
        // Vpn more/learn/done, FocusAssist opened/done,
        // LowMemory free/freed/done, ScreenSharing opened/done,
        // Bluetooth switched/switch/done, ExtDisplay arranged/opened/done,
        // Printer printed/print/sample/done, Hotspot opened/open/done,
        // NightLight opened/open/done, PowerSave kept/keep/done,
        // Headphones switched/switch/done, Airplane opened/open/done,
        // Quit quit/quitting/done.
        if !preview || !self.view().live_capture() {
            return false;
        }
        self.glance = glance;
        true
    }

    fn require_live(&mut self) -> Result<&mut OwnerControls, String> {
        if self.closed {
            return Err("session_closed".into());
        }
        self.controls
            .as_mut()
            .ok_or_else(|| "journal_unavailable".into())
    }

    #[cfg(test)]
    fn enroll_bundle(&mut self, bundle: &str) -> Result<(), String> {
        self.require_live()?.enroll(bundle)?;
        self.last = Last::None;
        self.forgotten = false;
        if bundle == BUNDLE {
            self.enroll_removed = false;
        }
        self.failure = None;
        Ok(())
    }

    #[cfg(test)]
    fn source_registered(&self, bundle: &str) -> bool {
        self.controls
            .as_ref()
            .and_then(|controls| controls.source_registered(bundle).ok())
            .unwrap_or(false)
    }

    #[cfg(test)]
    fn inject_storage_fault(&mut self, point: &'static str) {
        if let Some(controls) = self.controls.as_mut() {
            controls.inject_storage_fault(point);
        }
    }

    fn fail(&mut self, reason: &'static str) -> Result<(), String> {
        self.failure = Some(reason.into());
        Err(reason.into())
    }

    fn fail_owned(&mut self, reason: String) -> Result<(), String> {
        self.failure = Some(reason.clone());
        Err(reason)
    }

    fn failure_label(&self, confirmed: Option<Confirmed>) -> Option<&'static str> {
        if let Some(Confirmed::Failed { reason }) = confirmed {
            return Some(pause_reason(reason));
        }
        match self.failure.as_deref() {
            Some("not_enrolled") => Some("not_enrolled"),
            Some("capture_text_invalid") => Some("marker_requires_1_to_512_utf8_bytes"),
            Some("journal_unavailable") => Some("journal_unavailable"),
            Some("session_closed") => Some("session_closed"),
            Some("session_blocked") => Some("session_blocked_close_and_reopen"),
            Some("stop_not_confirmed") => Some("stop_not_confirmed"),
            Some("adapter_held") => Some("adapter_unresponsive"),
            Some("pause_pending") => Some("pause_pending"),
            Some("pause_failed") => Some("pause_failed"),
            Some(_) => Some("transition_failed"),
            None => None,
        }
    }

    pub fn exercise(library: &Path, directory: &Path) -> Result<Value, String> {
        Self::exercise_to(library, directory, None)
    }

    pub fn exercise_to(
        library: &Path,
        directory: &Path,
        html_dir: Option<&Path>,
    ) -> Result<Value, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::exercise_with(&cipher, directory, html_dir)
    }

    fn exercise_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        html_dir: Option<&Path>,
    ) -> Result<Value, String> {
        if let Some(dir) = html_dir {
            std::fs::create_dir_all(dir).map_err(|_| "html_directory_unavailable")?;
        }
        let write = |name: &str, session: &OwnerPanel| -> Result<(), String> {
            if let Some(dir) = html_dir {
                std::fs::write(dir.join(name), session.html()).map_err(|_| "html_write_failed")?;
            }
            Ok(())
        };
        let key = random_key()?;
        let mut session = Self::wrap(OwnerControls::open_with(
            cipher,
            directory,
            key.as_ref(),
            true,
        )?);
        write("01-idle.html", &session)?;
        session.command("settings", "")?;
        write("21-settings.html", &session)?;
        session.command("about", "")?;
        write("22-about.html", &session)?;
        session.command("help", "")?;
        write("23-help.html", &session)?;
        session.command("session", "")?;
        write("24-enroll-empty.html", &session)?;
        session.command("journal", "empty")?;
        write("25-timeline-empty.html", &session)?;
        session.command("welcome", "")?;
        write("26-welcome.html", &session)?;
        session.command("update", "")?;
        write("27-update.html", &session)?;
        session.command("shortcuts", "")?;
        write("28-shortcuts.html", &session)?;
        session.command("quit", "")?;
        write("29-quit-idle.html", &session)?;
        session.command("account", "")?;
        write("31-account.html", &session)?;
        session.command("privacy", "")?;
        write("32-privacy.html", &session)?;
        session.command("search", "")?;
        write("33-empty-search.html", &session)?;
        session.command("restart", "")?;
        write("34-restart-idle.html", &session)?;
        session.command("releases", "")?;
        write("36-releases-empty.html", &session)?;
        session.command("battery", "")?;
        write("37-battery-idle.html", &session)?;
        session.command("unenroll", "")?;
        write("38-unenroll-idle.html", &session)?;
        session.command("interrupt", "")?;
        write("39-interrupt-idle.html", &session)?;
        session.command("diagnostics", "")?;
        write("46-diagnostics.html", &session)?;
        session.command("backup", "")?;
        write("47-backup-idle.html", &session)?;
        session.command("history", "")?;
        write("48-history.html", &session)?;
        session.command("contact", "")?;
        write("49-contact.html", &session)?;
        session.command("home", "")?;
        let idle_separated = session.view().permitted == "none"
            && session.view().happening == "Idle"
            && session.view().retained.starts_with("journal available")
            && session.html().contains("id=surface>home")
            && session.html().contains("id=badge>Idle");
        session.command("context", "")?;
        let context_glance = session.html().contains("id=surface>context")
            && session.html().contains("Sample")
            && session.html().contains("Tab: fatfish owner contracts");
        write("13-context.html", &session)?;
        session.command("journal", "chrome")?;
        let journal_sample = session.html().contains("id=surface>journal")
            && session.html().contains("id=badge>Local")
            && session.html().contains("Tab: fatfish owner contracts")
            && session.html().contains("Sample");
        write("15-journal-sample.html", &session)?;
        session.command("storage", "")?;
        let storage_demo = session.html().contains("id=surface>storage")
            && session.html().contains("1.4 / 8 GiB")
            && session.html().contains("30 days")
            && session.html().contains("Demo");
        write("14-storage.html", &session)?;
        session.command("home", "")?;

        session.command("enroll", "")?;
        write("02-enrolled.html", &session)?;
        session.command("sources", "")?;
        let sources_notes = session.html().contains("id=surface>sources")
            && session
                .html()
                .contains("Notes is live. Chrome is design-only until granted.")
            && session.html().contains("Design only · not granted")
            && !session.html().contains("Notes and Chrome enrolled");
        write("18-sources.html", &session)?;
        session.command("home", "")?;
        session.command("start", "")?;
        let starting = session.view().start_unacked && session.view().happening == "Recording";
        write("02b-starting.html", &session)?;
        session.command("poll", "")?;
        session.command("record", CANARY)?;
        write("03-recording.html", &session)?;
        session.command("quit", "")?;
        write("30-quit-recording.html", &session)?;
        session.command("battery", "")?;
        write("40-battery-recording.html", &session)?;
        session.command("unenroll", "")?;
        write("41-unenroll-recording.html", &session)?;
        session.command("backup", "")?;
        write("50-backup-recording.html", &session)?;
        session.command("session", "")?;
        session.command("restart", "")?;
        write("35-restart-recording.html", &session)?;
        session.command("session", "")?;
        session.command("inspect", CANARY)?;
        let inspected = session.hits.len() == 1
            && session.hits[0].source == BUNDLE
            && session.hits[0].text.as_str() == CANARY
            && session.hits[0].wall_start.ends_with('Z')
            && session.hits[0].wall_end.ends_with('Z');
        write("04-inspect.html", &session)?;
        session.command("fail", "")?;
        let failed = session.view().demo_fail
            && session.view().happening == "Recording"
            && session.html().contains("id=badge>Failed: no ack");
        write("03b-pause-failed.html", &session)?;

        session.command("pause", "")?;
        let pausing = session.view().happening == "Pausing…";
        write("05-pausing.html", &session)?;
        session.command("poll", "")?;
        let paused = session.view().happening == "Paused";
        write("06-paused.html", &session)?;

        session.command("revoke", "")?;
        let revoking = session.view().revoke_unacked && session.view().permitted == "revoked";
        write("07a-revoking.html", &session)?;
        session.command("poll", "")?;
        let revoked = session.view().permitted == "revoked"
            && session.view().happening == "Paused"
            && !session.view().revoke_unacked
            && session.html().contains("id=surface>stopped")
            && session.html().contains("id=badge>Stopped");
        write("07-revoked.html", &session)?;
        session.command("forget-confirm", "")?;
        let forget_confirm = session.html().contains("id=surface>forget")
            && session.html().contains("id=badge>Confirm")
            && session.html().contains("Forget forever")
            && session.html().contains("Cancel");
        write("16-forget-confirm.html", &session)?;
        session.command("forget", "")?;
        let forgetting = session.view().forget_unacked
            && session.html().contains("id=badge>Forgetting…")
            && session.hits.is_empty();
        write("17-forgetting.html", &session)?;
        session.command("poll", "")?;
        session.command("inspect", CANARY)?;
        let forgotten = session.hits.is_empty()
            && !session.view().forget_unacked
            && session.html().contains("id=surface>forget")
            && session.html().contains("id=badge>Cleared");
        write("08-forgotten.html", &session)?;
        session.command("home", "")?;
        let returned_home =
            session.html().contains("id=surface>home") && session.html().contains("Enroll sources");
        write("07b-return-home.html", &session)?;
        drop(session);

        let mut session = Self::wrap(OwnerControls::open_with(
            cipher,
            &sibling(directory, "stop"),
            random_key()?.as_ref(),
            true,
        )?);
        session.command("enroll", "")?;
        session.command("start", "")?;
        session.command("stop", "")?;
        let independent_stop =
            session.view().happening == "Stopped" && session.stop_completed && !session.closed;
        write("09-independent-stop.html", &session)?;
        session.command("close", "")?;
        let close_keeps_stop = session.closed && session.stop_completed;
        write("10-closed.html", &session)?;
        let closed_blocks = session.command("start", "").is_err();
        drop(session);

        let mut denied = Self::wrap(OwnerControls::open_with(
            cipher,
            &sibling(directory, "denied"),
            random_key()?.as_ref(),
            true,
        )?);
        let start_blocked = denied.command("start", "") == Err("not_enrolled".into())
            && denied.view().happening == "Idle";
        write("11-not-enrolled.html", &denied)?;
        drop(denied);

        let mut missing = Self::unavailable();
        let journal_missing = missing.command("inspect", CANARY)
            == Err("journal_unavailable".into())
            && missing.view().retained == "journal unavailable"
            && missing.view().happening == "Idle"
            && missing.view().permitted == "none"
            && missing.html().contains("id=surface>offline")
            && missing.html().contains("No connection to the local Owner.");
        write("12-journal-unavailable.html", &missing)?;
        missing.command("denied", "")?;
        let denied_sample = missing.html().contains("id=badge>Denied")
            && missing.html().contains("Sample")
            && missing.html().contains("Notes permission denied");
        write("19-offline-denied.html", &missing)?;
        missing.command("unreachable", "")?;
        write("20-offline-unreachable.html", &missing)?;

        let _ = std::fs::remove_dir_all(directory);
        let _ = std::fs::remove_dir_all(sibling(directory, "stop"));
        let _ = std::fs::remove_dir_all(sibling(directory, "denied"));

        if !(idle_separated
            && inspected
            && starting
            && failed
            && pausing
            && paused
            && context_glance
            && journal_sample
            && storage_demo
            && sources_notes
            && forget_confirm
            && forgetting
            && revoking
            && revoked
            && returned_home
            && forgotten
            && denied_sample
            && independent_stop
            && close_keeps_stop
            && closed_blocks
            && start_blocked
            && journal_missing)
        {
            return Err("owner_ui_oracle_failed".into());
        }
        Ok(json!({
            "milestone": "M1.6",
            "kind": "owner_ui",
            "status": "OWNER_UI_PASS",
            "backend": "owner_controls",
            "permitted_happening_retained_separate": true,
            "search_from_journal": true,
            "pausing_until_ack": true,
            "start_without_enroll_not_success": true,
            "journal_unavailable_not_success": true,
            "independent_stop": true,
            "close_stops": true,
            "capture_enabled": false,
            "native_gates": "NOT_ESTABLISHED",
            "release_approved": false
        }))
    }
}

fn happening(confirmed: Option<Confirmed>, last: Last, closed: bool) -> &'static str {
    match confirmed {
        None => "Idle",
        Some(Confirmed::Running) => "Recording",
        Some(Confirmed::Pausing) => match last {
            Last::Stop => "Stopping…",
            Last::Pause | Last::None | Last::Start | Last::Revoke => "Pausing…",
        },
        Some(Confirmed::Paused) => match (last, closed) {
            (_, true) | (Last::Stop, _) => "Stopped",
            (Last::None, false) => "Idle",
            (Last::Pause | Last::Start | Last::Revoke, false) => "Paused",
        },
        Some(Confirmed::Failed { .. }) => "Pause failed",
    }
}

fn pause_reason(reason: PauseFailure) -> &'static str {
    match reason {
        PauseFailure::NotQuiesced => "pause_not_quiesced",
        PauseFailure::SinkFailed => "pause_persist_failed",
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push("-");
    name.push(suffix);
    path.with_file_name(name)
}

fn random_key() -> Result<Zeroizing<[u8; 32]>, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(key.as_mut_slice()))
        .map_err(|_| "os_randomness_unavailable")?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(name: &str) -> PathBuf {
        fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("fatfish-bra63-ui-{name}-{}", std::process::id()))
    }

    #[test]
    fn owner_ui_shows_pausing_until_ack_and_stop_paths() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = temp("exercise");
        let html = temp("html");
        let _ = fs::remove_dir_all(&directory);
        let _ = fs::remove_dir_all(&html);
        let report = OwnerPanel::exercise_with(&cipher, &directory, Some(&html)).unwrap();
        assert_eq!(report["status"], "OWNER_UI_PASS");
        assert_eq!(report["backend"], "owner_controls");
        let starting = fs::read_to_string(html.join("02b-starting.html")).unwrap();
        assert!(starting.contains("id=badge>Starting…"));
        assert!(starting.contains("id=happening>Recording"));
        assert!(starting.contains("Requested — waiting for barrier ack."));
        assert!(!starting.contains("id=badge>Capturing"));
        let pausing = fs::read_to_string(html.join("05-pausing.html")).unwrap();
        assert!(pausing.contains("id=happening>Pausing…"));
        assert!(pausing.contains("id=badge>Pause requested"));
        assert!(!happening_is(&pausing, "Paused"));
        let paused = fs::read_to_string(html.join("06-paused.html")).unwrap();
        assert!(paused.contains("id=happening>Paused"));
        assert!(paused.contains("id=badge>Paused"));
        assert!(!happening_is(&paused, "Pausing…"));
        assert!(paused.contains("<form method=post action=\"/start\">"));
        let revoking = fs::read_to_string(html.join("07a-revoking.html")).unwrap();
        assert!(revoking.contains("id=badge>Revoking…"));
        assert!(!revoking.contains("<form method=post action=\"/enroll\">"));
        let revoked = fs::read_to_string(html.join("07-revoked.html")).unwrap();
        assert!(revoked.contains("<form method=post action=\"/home\">"));
        assert!(revoked.contains("id=badge>Stopped"));
        assert!(revoked.contains("Forget journal"));
        assert!(revoked.contains("id=surface>stopped"));
        let home = fs::read_to_string(html.join("01-idle.html")).unwrap();
        assert!(home.contains("id=surface>home"));
        assert!(home.contains("id=badge>Idle"));
        assert!(home.contains("Enroll sources"));
        let context = fs::read_to_string(html.join("13-context.html")).unwrap();
        assert!(context.contains("id=surface>context"));
        assert!(context.contains("Sample"));
        assert!(context.contains("Tab: fatfish owner contracts"));
        let storage = fs::read_to_string(html.join("14-storage.html")).unwrap();
        assert!(storage.contains("id=surface>storage"));
        assert!(storage.contains("1.4 / 8 GiB"));
        assert!(storage.contains("30 days"));
        assert!(storage.contains("Demo"));
        assert!(storage.contains("disabled"));
        let returned = fs::read_to_string(html.join("07b-return-home.html")).unwrap();
        assert!(returned.contains("id=surface>home"));
        assert!(returned.contains("Enroll sources"));
        let confirm = fs::read_to_string(html.join("16-forget-confirm.html")).unwrap();
        assert!(confirm.contains("id=surface>forget"));
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("Forget forever"));
        assert!(confirm.contains("Clears local journal captures."));
        assert!(!confirm.contains("Clears enrollment"));
        let forgetting = fs::read_to_string(html.join("17-forgetting.html")).unwrap();
        assert!(forgetting.contains("id=badge>Forgetting…"));
        assert!(forgetting.contains("Requested — waiting to clear local journal."));
        let cleared = fs::read_to_string(html.join("08-forgotten.html")).unwrap();
        assert!(cleared.contains("id=badge>Cleared"));
        assert!(cleared.contains("id=surface>forget"));
        assert!(cleared.contains("Journal data cleared."));
        assert!(!cleared.contains("Enrollment and journal are gone"));
        assert!(!cleared.contains("You are idle"));
        let journal = fs::read_to_string(html.join("15-journal-sample.html")).unwrap();
        assert!(journal.contains("id=surface>journal"));
        assert!(journal.contains("Sample"));
        assert!(journal.contains("Tab: fatfish owner contracts"));
        let sources = fs::read_to_string(html.join("18-sources.html")).unwrap();
        assert!(sources.contains("id=surface>sources"));
        assert!(sources.contains("Design only · not granted"));
        let offline = fs::read_to_string(html.join("12-journal-unavailable.html")).unwrap();
        assert!(offline.contains("id=surface>offline"));
        assert!(offline.contains("No connection to the local Owner."));
        let denied = fs::read_to_string(html.join("19-offline-denied.html")).unwrap();
        assert!(denied.contains("id=badge>Denied"));
        assert!(denied.contains("Sample"));
        let enrolled = fs::read_to_string(html.join("02-enrolled.html")).unwrap();
        assert!(enrolled.contains("id=badge>Ready"));
        assert!(enrolled.contains("<form method=post action=\"/start\">"));
        let capturing = fs::read_to_string(html.join("03-recording.html")).unwrap();
        assert!(capturing.contains("id=badge>Capturing"));
        assert!(capturing.contains("<form method=post action=\"/pause\">"));
        assert!(capturing.contains("<details class=demo>"));
        assert!(capturing.contains("Simulate fail"));
        assert!(
            !capturing[..capturing.find("<details class=demo>").unwrap()].contains("Simulate fail")
        );
        let failed = fs::read_to_string(html.join("03b-pause-failed.html")).unwrap();
        assert!(failed.contains("id=badge>Failed: no ack"));
        assert!(failed.contains("id=happening>Recording"));
        assert!(failed.contains("No ack. Still capturing."));
        assert!(failed.contains("Retry pause"));
        assert!(!failed[..failed.find("<details class=demo>").unwrap()].contains("Simulate fail"));
        let inspect = fs::read_to_string(html.join("04-inspect.html")).unwrap();
        assert!(inspect.contains(CANARY));
        assert!(inspect.contains(BUNDLE));
        let missing = fs::read_to_string(html.join("12-journal-unavailable.html")).unwrap();
        assert!(missing.contains("journal unavailable"));
        assert!(!missing.contains("journal available · 0"));
        if let Ok(out) = std::env::var("FATFISH_OWNER_UI_HTML") {
            let out = PathBuf::from(out);
            let _ = fs::create_dir_all(&out);
            for name in [
                "01-idle.html",
                "02-enrolled.html",
                "02b-starting.html",
                "03-recording.html",
                "03b-pause-failed.html",
                "04-inspect.html",
                "05-pausing.html",
                "06-paused.html",
                "07a-revoking.html",
                "07-revoked.html",
                "07b-return-home.html",
                "08-forgotten.html",
                "13-context.html",
                "14-storage.html",
                "15-journal-sample.html",
                "16-forget-confirm.html",
                "17-forgetting.html",
                "18-sources.html",
                "19-offline-denied.html",
                "20-offline-unreachable.html",
                "09-independent-stop.html",
                "10-closed.html",
                "11-not-enrolled.html",
                "12-journal-unavailable.html",
                "21-settings.html",
                "22-about.html",
                "23-help.html",
                "24-enroll-empty.html",
                "25-timeline-empty.html",
                "26-welcome.html",
                "27-update.html",
                "28-shortcuts.html",
                "29-quit-idle.html",
                "30-quit-recording.html",
                "31-account.html",
                "32-privacy.html",
                "33-empty-search.html",
                "34-restart-idle.html",
                "35-restart-recording.html",
                "36-releases-empty.html",
                "37-battery-idle.html",
                "38-unenroll-idle.html",
                "39-interrupt-idle.html",
                "40-battery-recording.html",
                "41-unenroll-recording.html",
                "46-diagnostics.html",
                "47-backup-idle.html",
                "48-history.html",
                "49-contact.html",
                "50-backup-recording.html",
            ] {
                let _ = fs::copy(html.join(name), out.join(name));
            }
        }
        let _ = fs::remove_dir_all(&html);
        assert!(!directory.exists());
        crate::Report::emit(report);
    }

    fn happening_is(html: &str, label: &str) -> bool {
        html.contains(&format!("id=happening>{label}<"))
    }

    fn permission_line(html: &str) -> &str {
        html.split_once("<p class=line>")
            .and_then(|(_, rest)| rest.split_once("</p>"))
            .map(|(line, _)| line)
            .unwrap()
    }

    fn panel(name: &str) -> (OwnerPanel, PathBuf) {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = temp(name);
        let _ = fs::remove_dir_all(&directory);
        let key = random_key().unwrap();
        let session = OwnerPanel::wrap(
            OwnerControls::open_with(&cipher, &directory, key.as_ref(), true).unwrap(),
        );
        (session, directory)
    }

    #[test]
    fn foreign_origin_post_cannot_forget_enroll_or_start() {
        let (mut session, directory) = panel("csrf");
        let port = 17463;
        let local = Some("http://127.0.0.1:17463");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/enroll", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().permitted, "none");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/start", "", None, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Idle");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/enroll", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/start", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/record",
                "q=bra63ownercanary",
                evil,
                port
            ),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/record",
                "q=bra63ownercanary",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(
                &mut session,
                "GET",
                "/inspect",
                "q=bra63%6Fwnercanary",
                None,
                port
            ),
            html::Status::Ok
        );
        assert_eq!(session.hits.len(), 1);
        assert!(session.view().retained.contains("journal available · 1"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/forget", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forget", "", None, port),
            html::Status::Forbidden
        );
        assert_eq!(session.hits.len(), 1);
        assert!(session.view().retained.contains("journal available · 1"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/home", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/context", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/storage", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forget-confirm", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forget-confirm", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.hits.len(), 1);
        assert_eq!(session.view().happening, "Recording");
        assert!(session.html().contains("id=surface>session"));
        assert!(
            session
                .html()
                .contains("<form method=post action=\"/pause\">")
        );
        assert!(
            session
                .html()
                .contains("<form method=post action=\"/stop\">")
        );
        assert!(!session.html().contains("id=badge>Confirm"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forget", "", local, port),
            html::Status::Redirect
        );
        assert!(session.view().forget_unacked);
        session.command("inspect", CANARY).unwrap();
        assert!(session.hits.is_empty());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn adjacent_owner_surfaces_use_existing_commands() {
        let (mut session, directory) = panel("adjacent");
        let port = 17465;
        let local = Some("http://127.0.0.1:17465");
        assert!(session.html().contains("id=surface>home"));
        assert!(session.html().contains("Enroll sources"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/context", "", local, port),
            html::Status::Redirect
        );
        assert!(session.html().contains("id=samples"));
        assert!(
            session
                .html()
                .contains("Sample rows — not journal evidence.")
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/inspect", "q=", None, port),
            html::Status::Ok
        );
        assert!(session.html().contains("id=surface>journal"));
        assert!(session.html().contains("Nothing to inspect yet."));
        assert!(!session.html().contains("id=samples"));
        assert!(!session.html().contains("Sample"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/storage", "", local, port),
            html::Status::Redirect
        );
        let storage = session.html();
        assert!(storage.contains("1.4 / 8 GiB"));
        assert!(storage.contains("30 days"));
        assert!(storage.contains("Demo"));
        assert!(storage.contains("Manage storage"));
        assert!(storage.contains("disabled"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/home", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/enroll", "", local, port),
            html::Status::Redirect
        );
        assert!(session.html().contains("id=surface>home"));
        assert!(session.html().contains("id=badge>Ready"));
        assert!(session.html().contains("Notes"));
        assert!(!session.html().contains("Chrome"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sources", "", local, port),
            html::Status::Redirect
        );
        let sources = session.html();
        assert!(sources.contains("id=surface>sources"));
        assert!(sources.contains("Design only · not granted"));
        assert!(!sources.contains("Notes and Chrome enrolled"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/start", "", local, port),
            html::Status::Redirect
        );
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("context", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "GET", "/inspect", "q=", None, port),
            html::Status::Ok
        );
        let journal = session.html();
        assert!(journal.contains("id=surface>journal"));
        assert!(journal.contains(CANARY));
        assert!(!journal.contains("Sample"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn forget_from_paused_does_not_overclaim_enrollment() {
        let (mut session, directory) = panel("forget-paused");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().permitted, "Notes");
        session.command("forget-confirm", "").unwrap();
        let confirm = session.html();
        assert!(confirm.contains("Clears local journal captures."));
        assert!(!confirm.contains("Clears enrollment"));
        session.command("forget", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(session.hits.is_empty());
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Paused");
        let cleared = session.html();
        assert!(cleared.contains("id=badge>Cleared"));
        assert!(cleared.contains("Journal data cleared. Enrollment remains."));
        assert!(!cleared.contains("Enrollment and journal are gone"));
        assert!(!cleared.contains("You are idle"));
        assert!(cleared.contains("<form method=post action=\"/stop\">"));
        session.command("home", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Paused");
        let home = session.html();
        assert!(home.contains("id=badge>Paused"));
        assert!(home.contains("<form method=post action=\"/start\">"));
        assert!(home.contains("<form method=post action=\"/stop\">"));
        assert!(!home.contains("id=badge>Idle"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn offline_does_not_mask_live_recording_controls() {
        let (mut session, directory) = panel("offline-live");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        let capturing = session.html();
        assert!(capturing.contains("<form method=post action=\"/pause\">"));
        assert!(capturing.contains("<form method=post action=\"/stop\">"));
        for command in ["offline", "denied", "unreachable"] {
            session.command(command, "").unwrap();
            assert_eq!(session.view().happening, "Recording");
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
            assert!(!html.contains("id=surface>offline"), "{command}");
            assert!(!html.contains("id=badge>Offline"), "{command}");
            assert!(!html.contains("id=badge>Denied"), "{command}");
            assert!(!html.contains("id=badge>Unreachable"), "{command}");
        }
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore-plates");
        let port = 17467;
        let local = Some("http://127.0.0.1:17467");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        let settings = session.html();
        assert!(settings.contains("id=surface>settings"));
        assert!(settings.contains("Local prefs"));
        assert!(settings.contains("Launch at login"));
        assert!(settings.contains("This Mac only · Demo"));
        assert!(!settings.contains("launchd"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "q=launch", local, port),
            html::Status::Redirect
        );
        assert!(
            session
                .html()
                .contains("Demo only — launch-at-login is not a live pref.")
        );

        assert_eq!(
            html::dispatch(&mut session, "POST", "/about", "", local, port),
            html::Status::Redirect
        );
        let about = session.html();
        assert!(about.contains("id=surface>about"));
        assert!(about.contains("0.1.0 · Demo"));
        assert!(about.contains("fatfish Owner"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/help", "", local, port),
            html::Status::Redirect
        );
        let help = session.html();
        assert!(help.contains("id=surface>help"));
        assert!(help.contains("Demo only · not wired"));
        assert!(help.contains("Open docs"));
        assert!(help.contains("disabled"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/journal", "q=empty", local, port),
            html::Status::Redirect
        );
        let timeline = session.html();
        assert!(timeline.contains("id=surface>journal"));
        assert!(!timeline.contains("id=surface>context"));
        assert!(timeline.contains("Capture timeline"));
        assert!(timeline.contains("Nothing to show"));
        assert!(timeline.contains("No journal rows on this Mac right now."));

        session.command("session", "").unwrap();
        let enroll = session.html();
        assert!(enroll.contains("id=title>Enroll"));
        assert!(enroll.contains("None enrolled"));
        assert!(enroll.contains("Enroll Notes"));
        assert!(enroll.contains("Nothing enrolled"));
        assert!(enroll.contains("Chrome stays design-only"));
        assert!(!enroll.contains("Enroll Chrome"));

        session.command("home", "").unwrap();
        session.command("denied", "").unwrap();
        let denied = session.html();
        assert!(denied.contains("id=title>Permission denied"));
        assert!(denied.contains("Denied · Sample"));
        assert!(denied.contains("Notes permission denied"));
        assert!(denied.contains("not a live gate"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        let capturing = session.html();
        assert!(capturing.contains("id=title>Capturing"));
        assert!(capturing.contains("id=badge>Capturing"));
        assert!(capturing.contains("id=capture-strip"));
        let strip = capturing
            .split("id=capture-strip")
            .nth(1)
            .and_then(|rest| rest.split("</div>").next())
            .unwrap();
        assert!(strip.contains("Notes"));
        assert!(strip.contains("04:12"));
        assert!(!strip.contains("Chrome"));
        assert!(capturing.contains("<form method=post action=\"/pause\">"));
        assert!(capturing.contains("<form method=post action=\"/stop\">"));

        for command in [
            "settings",
            "about",
            "help",
            "denied",
            "offline",
            "update",
            "shortcuts",
            "welcome",
            "account",
            "privacy",
            "search",
        ] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(html.contains("id=title>Capturing"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }

        session.command("fail", "").unwrap();
        let failed = session.html();
        assert!(failed.contains("id=badge>Failed: no ack"));
        assert!(failed.contains("Capture may still be live."));
        assert!(failed.contains("Retry pause"));
        assert!(failed.contains("<form method=post action=\"/stop\">"));
        assert!(failed.contains("id=happening>Recording"));
        session.command("dismiss", "").unwrap();
        assert!(!session.view().demo_fail);
        assert!(session.html().contains("id=title>Capturing"));
        assert!(
            session
                .html()
                .contains("<form method=post action=\"/stop\">")
        );

        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("forget-confirm", "").unwrap();
        let confirm = session.html();
        assert!(confirm.contains("Forget while paused"));
        assert!(confirm.contains("Clears local journal captures."));
        assert!(!confirm.contains("Clears enrollment"));
        assert!(confirm.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore5_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore5-plates");
        let port = 17468;
        let local = Some("http://127.0.0.1:17468");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "", local, port),
            html::Status::Redirect
        );
        let idle = session.html();
        assert!(idle.contains("id=surface>quit"));
        assert!(idle.contains("id=title>Quit"));
        assert!(idle.contains("id=badge>Request"));
        assert!(idle.contains("Quit fatfish Owner"));
        assert!(idle.contains("enroll and journal stay"));
        assert!(idle.contains("Quit"));
        assert!(!idle.contains("id=title>Quit Owner?"));
        assert!(!idle.contains("Stop &amp; quit") && !idle.contains("Stop & quit"));
        assert!(!idle.contains("id=title>Sign out"));
        assert!(!idle.contains("id=title>Stop all"));
        assert!(!idle.contains("id=title>Pause all"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/update", "", local, port),
            html::Status::Redirect
        );
        let update = session.html();
        assert!(update.contains("id=surface>update"));
        assert!(update.contains("Update · Demo"));
        assert!(update.contains("~12 MB"));
        assert!(update.contains("Demo-tagged — not a live release"));
        assert!(update.contains("Install Demo"));
        assert!(!update.contains("sparkle") && !update.contains("appcast"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/shortcuts", "", local, port),
            html::Status::Redirect
        );
        let keys = session.html();
        assert!(keys.contains("id=surface>shortcuts"));
        assert!(keys.contains("Sparse · Demo"));
        assert!(keys.contains("Demo fiction"));
        assert!(keys.contains("Pause / resume"));
        assert!(keys.contains("Space"));
        assert!(!keys.contains("onkeydown") && !keys.contains("addEventListener"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/welcome", "", local, port),
            html::Status::Redirect
        );
        let welcome = session.html();
        assert!(welcome.contains("id=surface>welcome"));
        assert!(welcome.contains("Notes-only Owner"));
        assert!(welcome.contains("Enroll Notes"));
        assert!(welcome.contains("Skip for now"));
        assert!(!welcome.contains("Enroll Chrome"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/enroll", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().glance, Glance::Welcome);
        let ready = session.html();
        assert!(ready.contains("Notes ready"));
        assert!(ready.contains("<form method=post action=\"/start\">"));

        session.command("home", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/close", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        let live_quit = session.html();
        assert!(live_quit.contains("id=surface>quit"));
        assert!(live_quit.contains("Pause and Stop stay available until you confirm"));
        assert!(live_quit.contains("<form method=post action=\"/pause\">"));
        assert!(live_quit.contains("<form method=post action=\"/stop\">"));
        let live_quit_actions = &live_quit[..live_quit.find("<details class=demo>").unwrap()];
        assert!(live_quit_actions.contains(">Pause<"));
        assert!(live_quit_actions.contains(">Stop<"));
        assert!(live_quit_actions.contains(">Quit<"));
        assert!(
            !live_quit_actions.contains("Quit &amp; stop")
                && !live_quit_actions.contains("Quit & stop")
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        let back = session.html();
        assert!(back.contains("id=surface>session"));
        assert!(back.contains("<form method=post action=\"/pause\">"));
        assert!(back.contains("<form method=post action=\"/stop\">"));

        session.command("quit", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(
            confirm_actions.contains("Quit &amp; stop") || confirm_actions.contains("Quit & stop")
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", local, port),
            html::Status::Close
        );
        assert!(session.view().closed);
        assert!(session.view().stop_completed);
        let quitting = session.html();
        assert!(quitting.contains("id=surface>quit"));
        assert!(quitting.contains("Owner UI is closed"));
        assert!(!quitting.contains("id=badge>Capturing"));
        assert!(!quitting.contains("id=badge>Recording"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore6_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore6-plates");
        let port = 17469;
        let local = Some("http://127.0.0.1:17469");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/account", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/account", "", local, port),
            html::Status::Redirect
        );
        let account = session.html();
        assert!(account.contains("id=surface>account"));
        assert!(account.contains("id=title>Account / device"));
        assert!(account.contains("This Mac · Demo"));
        assert!(account.contains("Personal Team · Demo"));
        assert!(account.contains("Demo-tagged — not a live identity"));
        assert!(account.contains("Notes · local"));
        let account_actions = &account[..account.find("<details class=demo>").unwrap()];
        assert!(account_actions.contains(">Done<"));
        assert!(account_actions.contains("class=primary"));
        assert!(!account_actions.contains(">Close<"));
        assert_eq!(account_actions.matches("class=primary").count(), 1);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/account", "q=out", local, port),
            html::Status::Redirect
        );
        let signed = session.html();
        assert!(signed.contains("Signed out · Demo"));
        assert!(signed.contains("Sign in Demo"));
        assert!(signed.contains("not a live identity") || signed.contains("Demo fiction"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/privacy", "", local, port),
            html::Status::Redirect
        );
        let privacy = session.html();
        assert!(privacy.contains("id=surface>privacy"));
        assert!(privacy.contains("id=title>Privacy summary"));
        assert!(privacy.contains("Local · Demo"));
        assert!(privacy.contains("Leaves this Mac"));
        assert!(privacy.contains("Never · Demo"));
        assert!(privacy.contains("Notes only"));
        assert!(privacy.contains("Until you Forget"));
        let privacy_actions = &privacy[..privacy.find("<details class=demo>").unwrap()];
        assert!(privacy_actions.contains(">Done<"));
        assert_eq!(privacy_actions.matches("class=primary").count(), 1);
        assert!(!privacy_actions.contains(">Close<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/search", "", local, port),
            html::Status::Redirect
        );
        let search = session.html();
        assert!(search.contains("id=surface>search"));
        assert!(search.contains("id=title>Search"));
        assert!(search.contains("No matches"));
        assert!(search.contains("invoice"));
        assert!(search.contains("Demo fiction"));
        assert!(search.contains("not a live index"));
        assert!(search.contains("Clear search"));
        assert!(!search.contains("oninput") && !search.contains("addEventListener"));
        let search_actions = &search[..search.find("<details class=demo>").unwrap()];
        assert!(!search_actions.contains(">Close<"));
        assert!(!search_actions.contains("action=\"/inspect\""));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/restart", "", local, port),
            html::Status::Redirect
        );
        let idle = session.html();
        assert!(idle.contains("id=surface>restart"));
        assert!(idle.contains("id=title>Restart Owner?"));
        assert!(idle.contains("Restart Owner? Local journal stays on this Mac."));
        assert!(idle.contains("Restart"));
        assert!(!idle.contains("Restart &amp; stop") && !idle.contains("Restart & stop"));
        assert!(!idle.contains("Capture will stop before Owner restarts"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/restart", "q=go", local, port),
            html::Status::Ok
        );
        let idle_get = session.html();
        assert!(idle_get.contains("id=surface>restart"));
        assert!(idle_get.contains("id=badge>Confirm"));
        assert!(!idle_get.contains("id=badge>Restarting…"));
        assert!(idle_get.contains("Restart Owner? Local journal stays on this Mac."));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/restart", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
        }
        for origin in [None, evil] {
            assert_eq!(
                html::dispatch(&mut session, "POST", "/restart", "q=go", origin, port),
                html::Status::Forbidden
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
        }
        let sneak = session.html();
        assert!(sneak.contains("id=surface>restart"));
        assert!(sneak.contains("id=badge>Recording"));
        assert!(sneak.contains("Capture will stop before Owner restarts"));
        assert!(!sneak.contains("id=badge>Restarting…"));
        for route in ["/quit", "/close", "/stop", "/cache", "/disk"] {
            assert_eq!(
                html::dispatch(&mut session, "GET", route, "q=go", None, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording", "{route}");
            assert!(!session.view().stop_completed, "{route}");
        }
        session.command("session", "").unwrap();
        for command in ["account", "privacy", "search"] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/restart", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        let live = session.html();
        assert!(live.contains("id=surface>restart"));
        assert!(live.contains("Capture will stop before Owner restarts"));
        assert!(live.contains("Restart &amp; stop") || live.contains("Restart & stop"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(!live_actions.contains(">Restart<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        let back = session.html();
        assert!(back.contains("id=surface>session"));
        assert!(back.contains("<form method=post action=\"/pause\">"));
        assert!(back.contains("<form method=post action=\"/stop\">"));

        session.command("restart", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/restart", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert!(session.view().stop_completed);
        assert_ne!(session.view().happening, "Recording");
        let restarting = session.html();
        assert!(restarting.contains("id=surface>restart"));
        assert!(restarting.contains("Restarting…"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore7_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore7-plates");
        let port = 17470;
        let local = Some("http://127.0.0.1:17470");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/sync", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sync", "", local, port),
            html::Status::Redirect
        );
        let sync = session.html();
        assert!(sync.contains("id=surface>sync"));
        assert!(sync.contains("id=title>Sync status"));
        assert!(sync.contains("Up to date · Demo"));
        assert!(sync.contains("not a live sync"));
        assert!(sync.contains("Notes · local"));
        assert!(sync.contains("Just now · Demo"));
        assert!(sync.contains("Sync now Demo"));
        assert!(!sync.contains("icloud") && !sync.contains("cloud sync api"));
        let sync_actions = &sync[..sync.find("<details class=demo>").unwrap()];
        assert!(sync_actions.contains("class=primary"));
        assert_eq!(sync_actions.matches("class=primary").count(), 1);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/export", "", local, port),
            html::Status::Redirect
        );
        let export = session.html();
        assert!(export.contains("id=surface>export"));
        assert!(export.contains("id=title>Export journal"));
        assert!(export.contains("Ready · Demo"));
        assert!(export.contains("Leaves Mac"));
        assert!(export.contains("Never · Demo"));
        assert!(export.contains("local file only"));
        assert!(export.contains("Export Demo"));
        assert!(!export.contains("multipart") && !export.contains("Content-Disposition"));
        let export_actions = &export[..export.find("<details class=demo>").unwrap()];
        assert!(export_actions.contains("class=primary"));
        assert!(!export_actions.contains("action=\"/inspect\""));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/notify", "", local, port),
            html::Status::Redirect
        );
        let notify = session.html();
        assert!(notify.contains("id=surface>notify"));
        assert!(notify.contains("id=title>Notification prefs"));
        assert!(notify.contains("Quiet · Demo"));
        assert!(notify.contains("Demo fiction"));
        assert!(notify.contains("Pause failed"));
        assert!(notify.contains("Stop complete"));
        assert!(notify.contains("Capture start"));
        assert!(!notify.contains("UNUserNotification") && !notify.contains("NSUserNotification"));
        let notify_actions = &notify[..notify.find("<details class=demo>").unwrap()];
        assert!(notify_actions.contains(">Done<"));
        assert!(notify_actions.contains("class=primary"));
        assert_eq!(notify_actions.matches("class=primary").count(), 1);
        assert!(!notify_actions.contains(">Close<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/cache", "", local, port),
            html::Status::Redirect
        );
        let idle = session.html();
        assert!(idle.contains("id=surface>cache"));
        assert!(idle.contains("id=title>Clear cache?"));
        assert!(idle.contains("Clear Owner cache? Notes journal stays on this Mac."));
        assert!(idle.contains("journal not forgotten"));
        assert!(idle.contains("Clear cache"));
        assert!(!idle.contains("Clear &amp; stop") && !idle.contains("Clear & stop"));
        assert!(!idle.contains("Capture will stop before Owner clears cache"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/cache", "q=go", local, port),
            html::Status::Ok
        );
        assert!(!session.view().clearing);
        let idle_get = session.html();
        assert!(idle_get.contains("id=surface>cache"));
        assert!(idle_get.contains("id=badge>Confirm"));
        assert!(!idle_get.contains("id=badge>Clearing…"));
        assert!(idle_get.contains("Clear Owner cache? Notes journal stays on this Mac."));
        let idle_get_actions = &idle_get[..idle_get.find("<details class=demo>").unwrap()];
        assert!(!idle_get_actions.contains("Clearing…"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/cache", "q=go", evil, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let sneak = session.html();
        assert!(sneak.contains("id=surface>cache"));
        assert!(sneak.contains("Capture will stop before Owner clears cache"));
        assert!(sneak.contains("Clear &amp; stop") || sneak.contains("Clear & stop"));
        assert!(!sneak.contains("Clearing…"));
        session.command("session", "").unwrap();
        for command in ["sync", "export", "notify"] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/cache", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        let live = session.html();
        assert!(live.contains("id=surface>cache"));
        assert!(live.contains("Capture will stop before Owner clears cache"));
        assert!(live.contains("Clear &amp; stop") || live.contains("Clear & stop"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(!live_actions.contains(">Clear cache<"));
        assert!(
            live_actions.contains("<form method=post action=\"/session\">")
                || live.contains("<form method=post action=\"/session\">")
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        let back = session.html();
        assert!(back.contains("id=surface>session"));
        assert!(back.contains("<form method=post action=\"/pause\">"));
        assert!(back.contains("<form method=post action=\"/stop\">"));

        session.command("cache", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/cache", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert!(session.view().stop_completed);
        assert!(!session.view().forgotten);
        assert_ne!(session.view().happening, "Recording");
        let clearing = session.html();
        assert!(clearing.contains("id=surface>cache"));
        assert!(clearing.contains("Clearing…"));
        assert!(clearing.contains("Demo fiction"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore10_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore10-plates");
        let port = 17472;
        let local = Some("http://127.0.0.1:17472");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "", local, port),
            html::Status::Redirect
        );
        let failed = session.html();
        assert!(failed.contains("id=surface>failed"));
        assert!(failed.contains("id=title>Capture failed"));
        assert!(failed.contains("id=badge>Failed"));
        assert!(failed.contains("Recorder failed. Retry to resume, or Stop."));
        assert!(failed.contains("Enrollment stays as-is."));
        assert!(failed.contains("Open · not writing"));
        assert!(failed.contains("Unchanged"));
        assert!(failed.contains("Retry"));
        assert!(failed.contains("<form method=post action=\"/stop\">"));
        let failed_actions = &failed[..failed.find("<details class=demo>").unwrap()];
        assert!(failed_actions.contains("class=primary"));
        assert_eq!(failed_actions.matches("class=primary").count(), 1);
        assert!(!failed_actions.contains("Retry pause"));

        assert_eq!(
            html::dispatch(&mut session, "GET", "/pending", "q=confirmed", None, port),
            html::Status::Ok
        );
        assert_ne!(session.view().permitted, "Notes");
        assert_eq!(session.view().glance, Glance::Pending);
        let pending_get = session.html();
        assert!(pending_get.contains("id=badge>Pending"));
        assert!(!pending_get.contains("Notes ready"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/pending", "", local, port),
            html::Status::Redirect
        );
        let pending = session.html();
        assert!(pending.contains("id=surface>pending"));
        assert!(pending.contains("id=title>Enroll pending"));
        assert!(pending.contains("id=badge>Pending"));
        assert!(pending.contains("Requested ≠ confirmed"));
        assert!(pending.contains("Requested · not confirmed"));
        assert!(pending.contains("Design only · not granted"));
        assert!(pending.contains("Cancel"));
        let pending_actions = &pending[..pending.find("<details class=demo>").unwrap()];
        assert!(!pending_actions.contains("Start capture"));
        assert!(!pending_actions.contains("action=\"/start\""));
        assert!(!pending_actions.contains("class=primary"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/pending", "q=confirmed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().permitted, "Notes");
        let confirmed = session.html();
        assert!(confirmed.contains("Notes ready"));
        assert!(confirmed.contains("<form method=post action=\"/start\">"));
        session.command("pending", "").unwrap();
        let still_pending = session.html();
        let still_actions = &still_pending[..still_pending.find("<details class=demo>").unwrap()];
        assert!(!still_actions.contains("Start capture"));
        assert!(!still_actions.contains("action=\"/start\""));

        session.command("home", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "GET", "/failed", "q=retry", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().start_unacked);
        assert_eq!(session.view().glance, Glance::Failed);
        let idle_get = session.html();
        assert!(idle_get.contains("id=badge>Failed"));
        assert!(!idle_get.contains("id=badge>Retrying…"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/whatsnew", "", local, port),
            html::Status::Redirect
        );
        let whatsnew = session.html();
        assert!(whatsnew.contains("id=surface>whatsnew"));
        assert!(whatsnew.contains("id=title>What's new"));
        assert!(whatsnew.contains("What's new · Demo"));
        assert!(whatsnew.contains("not a live feed"));
        assert!(whatsnew.contains("0.1.1 · Demo"));
        assert!(whatsnew.contains("~12 MB"));
        assert!(whatsnew.contains("Requested ≠ confirmed"));
        let whatsnew_actions = &whatsnew[..whatsnew.find("<details class=demo>").unwrap()];
        assert!(whatsnew_actions.contains(">Done<"));
        assert!(whatsnew_actions.contains("class=primary"));
        assert_eq!(whatsnew_actions.matches("class=primary").count(), 1);
        assert!(!whatsnew_actions.contains(">Close<"));

        assert_eq!(
            html::dispatch(&mut session, "GET", "/whatsnew", "q=dismissed", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().whatsnew_demo, WhatsNewDemo::Notes);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/feedback", "", local, port),
            html::Status::Redirect
        );
        let feedback = session.html();
        assert!(feedback.contains("id=surface>feedback"));
        assert!(feedback.contains("id=title>Send feedback"));
        assert!(feedback.contains("Feedback · Demo"));
        assert!(feedback.contains("Leaves Mac"));
        assert!(feedback.contains("Never · Demo"));
        assert!(feedback.contains("Telemetry"));
        assert!(feedback.contains("Off"));
        assert!(feedback.contains("In-app · Demo"));
        assert!(feedback.contains("Send (Demo)"));
        assert!(!feedback.contains("id=surface>contact"));
        assert!(!feedback.contains("Contact support"));
        assert!(!feedback.contains("mailto:") && !feedback.contains("smtp"));
        let feedback_actions = &feedback[..feedback.find("<details class=demo>").unwrap()];
        assert!(feedback_actions.contains("class=primary"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/feedback", "q=sent", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().feedback_demo, FeedbackDemo::Compose);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/feedback", "q=sent", local, port),
            html::Status::Redirect
        );
        let sent = session.html();
        assert!(sent.contains("Sent · Demo"));
        assert!(sent.contains("no mail ticket") || sent.contains("distinct from Contact"));
        assert!(!sent.contains("mailto:") && !sent.contains("smtp"));
        assert_eq!(session.view().permitted, "Notes");

        session.command("home", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for command in ["pending", "whatsnew", "feedback"] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }
        for route in ["/failed", "/pending", "/whatsnew", "/feedback"] {
            assert_eq!(
                html::dispatch(&mut session, "GET", route, "q=retry", None, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording", "{route}");
            assert!(!session.view().stop_completed, "{route}");
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().permitted, "Notes");
        let live = session.html();
        assert!(live.contains("id=surface>failed"));
        assert!(live.contains("Capture may still be live."));
        assert!(live.contains("Retry"));
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains("class=primary"));
        assert!(!live_actions.contains("Retry pause"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stop", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert!(session.view().stop_completed);
        assert_eq!(session.view().permitted, "Notes");
        assert_ne!(session.view().happening, "Recording");
        let stopped = session.html();
        assert!(stopped.contains("id=surface>failed"));
        assert!(stopped.contains("Enrollment was not cleared") || stopped.contains("Unchanged"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore10_cannot_stop_recording() {
        let (mut session, directory) = panel("explore10-get-stop");
        let port = 17473;
        let local = Some("http://127.0.0.1:17473");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        for route in [
            "/failed",
            "/pending",
            "/whatsnew",
            "/feedback",
            "/stop",
            "/restart",
            "/cache",
            "/backup",
            "/disk",
            "/interrupt",
            "/unenroll",
            "/quit",
            "/close",
        ] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let failed = session.html();
        assert!(failed.contains("id=surface>failed"));
        assert!(failed.contains("Capture may still be live."));
        assert!(failed.contains("Retry"));
        assert!(failed.contains("<form method=post action=\"/pause\">"));
        assert!(failed.contains("<form method=post action=\"/stop\">"));
        assert!(!failed.contains("mailto:") && !failed.contains("smtp"));

        session.command("session", "").unwrap();
        for command in ["pending", "whatsnew", "feedback"] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/feedback", "q=sent", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().feedback_demo, FeedbackDemo::Compose);
        assert!(!session.html().contains("mailto:"));
        assert_eq!(session.view().permitted, "Notes");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stale_failed_stopped_cannot_mask_recording() {
        let (mut session, directory) = panel("failed-stale-stopped");
        let port = 17474;
        let local = Some("http://127.0.0.1:17474");
        let evil = Some("https://evil.example");
        session.command("failed", "").unwrap();
        let idle = session.html();
        assert!(idle.contains("id=surface>failed"));
        assert!(idle.contains("id=badge>Failed"));
        assert!(idle.contains("/failed?q=stopped"));
        session.command("failed", "stopped").unwrap();
        assert_eq!(session.view().failed_demo, FailedDemo::Stopped);
        let stopped = session.html();
        assert!(stopped.contains("id=badge>Stopped"));
        assert!(stopped.contains(">Ended<"));
        let stopped_actions = &stopped[..stopped.find("<details class=demo>").unwrap()];
        assert!(stopped_actions.contains(">Done<"));
        assert!(!stopped_actions.contains("<form method=post action=\"/pause\">"));
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().failed_demo, FailedDemo::Stopped);
        session.command("failed", "stopped").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().failed_demo, FailedDemo::Stopped);
        assert_eq!(session.view().glance, Glance::Failed);
        let leftover = session.html();
        assert!(leftover.contains("id=surface>failed"));
        assert!(leftover.contains("Capture may still be live."));
        assert!(leftover.contains("id=badge>Failed"));
        assert!(!leftover.contains("id=badge>Stopped"));
        assert!(!leftover.contains(">Ended<"));
        let leftover_actions = &leftover[..leftover.find("<details class=demo>").unwrap()];
        assert!(leftover_actions.contains("Retry"));
        assert!(leftover_actions.contains("<form method=post action=\"/pause\">"));
        assert!(leftover_actions.contains("<form method=post action=\"/stop\">"));
        assert!(!leftover_actions.contains(">Done<"));
        session.command("failed", "").unwrap();
        assert_eq!(session.view().failed_demo, FailedDemo::Failed);
        session.command("failed", "stopped").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().failed_demo, FailedDemo::Stopped);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/failed", "q=stopped", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().failed_demo, FailedDemo::Stopped);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=stopped", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=stopped", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert!(!session.view().closed);
        assert_ne!(session.view().failed_demo, FailedDemo::Stopped);
        let shown = session.html();
        assert!(shown.contains("id=surface>failed"));
        assert!(shown.contains("Capture may still be live."));
        assert!(shown.contains("Retry"));
        let actions = &shown[..shown.find("<details class=demo>").unwrap()];
        assert!(actions.contains("<form method=post action=\"/pause\">"));
        assert!(actions.contains("<form method=post action=\"/stop\">"));
        assert!(!shown.contains("id=badge>Stopped"));
        assert!(!shown.contains(">Ended<"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_failed_retrying_cannot_start_capture() {
        let (mut session, directory) = panel("failed-demo-retrying");
        let port = 17475;
        let local = Some("http://127.0.0.1:17475");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());

        assert_eq!(
            html::dispatch(&mut session, "GET", "/failed", "q=retrying", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().failed_demo, FailedDemo::Failed);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=retrying", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Idle");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=retrying", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().failed_demo, FailedDemo::Retrying);
        assert_eq!(session.view().glance, Glance::Failed);
        let retrying = session.html();
        assert!(retrying.contains("id=surface>failed"));
        assert!(retrying.contains("id=badge>Retrying…"));
        assert!(retrying.contains("Restarting…"));
        let retrying_actions = &retrying[..retrying.find("<details class=demo>").unwrap()];
        assert!(!retrying_actions.contains("<form method=post action=\"/pause\">"));
        assert!(!retrying_actions.contains("<form method=post action=\"/start\">"));

        session.command("failed", "").unwrap();
        session.command("failed", "retrying").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().failed_demo, FailedDemo::Retrying);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=retry", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=retrying", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().failed_demo, FailedDemo::Retrying);
        let paused = session.html();
        assert!(paused.contains("id=badge>Retrying…"));
        let paused_actions = &paused[..paused.find("<details class=demo>").unwrap()];
        assert!(!paused_actions.contains("<form method=post action=\"/start\">"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/failed", "q=retry", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_cache_cannot_stop_recording() {
        let (mut session, directory) = panel("cache-get-stop");
        let port = 17471;
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/cache", "q=go", None, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert!(!session.view().closed);
        assert!(!session.view().clearing);
        let shown = session.html();
        assert!(shown.contains("id=surface>cache"));
        assert!(shown.contains("Capture will stop before Owner clears cache"));
        assert!(shown.contains("Clear &amp; stop") || shown.contains("Clear & stop"));
        assert!(!shown.contains("Clearing…"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore11_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore11-plates");
        let port = 17473;
        let local = Some("http://127.0.0.1:17473");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/releases", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/releases", "", local, port),
            html::Status::Redirect
        );
        let releases = session.html();
        assert!(releases.contains("id=surface>releases"));
        assert!(releases.contains("id=title>Release notes"));
        assert!(releases.contains("Empty · Demo"));
        assert!(releases.contains("No release notes yet"));
        assert!(releases.contains("not What's new with content"));
        assert!(releases.contains("Nothing here yet"));
        assert!(!releases.contains("id=title>What's new"));
        assert!(!releases.contains("0.1.1") && !releases.contains("~12 MB"));
        let releases_actions = &releases[..releases.find("<details class=demo>").unwrap()];
        assert!(releases_actions.contains(">Done<"));
        assert!(releases_actions.contains("class=primary"));
        assert_eq!(releases_actions.matches("class=primary").count(), 1);
        assert!(!releases_actions.contains(">Close<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/battery", "", local, port),
            html::Status::Redirect
        );
        let battery = session.html();
        assert!(battery.contains("id=surface>battery"));
        assert!(battery.contains("id=title>Low battery"));
        assert!(battery.contains("Low · Demo"));
        assert!(battery.contains("Pause recommended"));
        assert!(battery.contains("Linux-friendly fiction"));
        assert!(battery.contains("Enroll"));
        assert!(battery.contains("Unchanged"));
        let battery_actions = &battery[..battery.find("<details class=demo>").unwrap()];
        assert!(battery_actions.contains("Pause recommended"));
        assert!(battery_actions.contains(">Dismiss<"));
        assert!(!battery_actions.contains(">Pause<"));
        assert!(!battery_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/unenroll", "", local, port),
            html::Status::Redirect
        );
        let unenroll = session.html();
        assert!(unenroll.contains("id=surface>unenroll"));
        assert!(unenroll.contains("id=title>Unenroll Notes?"));
        assert!(unenroll.contains("id=badge>Confirm"));
        assert!(
            unenroll.contains("Requested ≠ confirmed")
                || unenroll.contains("Requested &ne; confirmed")
        );
        assert!(unenroll.contains("Journal stays unless you Forget"));
        assert!(unenroll.contains("Design only · not granted"));
        assert!(unenroll.contains(">Unenroll<"));
        assert!(!unenroll.contains("Unenroll &amp; stop") && !unenroll.contains("Unenroll & stop"));
        assert!(
            !unenroll.contains("enrollment was cleared")
                && !unenroll.contains("Enrollment cleared")
        );

        assert_eq!(
            html::dispatch(&mut session, "POST", "/interrupt", "", local, port),
            html::Status::Redirect
        );
        let interrupted = session.html();
        assert!(interrupted.contains("id=surface>interrupted"));
        assert!(interrupted.contains("id=title>Recording interrupted"));
        assert!(interrupted.contains("id=badge>Interrupted"));
        assert!(interrupted.contains("Capture stopped unexpectedly"));
        assert!(interrupted.contains("enrollment was not cleared"));
        assert!(interrupted.contains("Partials may remain"));
        assert!(interrupted.contains("Unchanged"));
        assert!(
            !interrupted.contains("enroll cleared") && !interrupted.contains("Enrollment cleared")
        );
        assert!(!session.view().closed);
        let interrupted_actions = &interrupted[..interrupted.find("<details class=demo>").unwrap()];
        assert!(interrupted_actions.contains(">Resume<"));
        assert!(interrupted_actions.contains("Start again"));
        assert!(interrupted_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().permitted, "Notes");

        assert_eq!(
            html::dispatch(&mut session, "GET", "/unenroll", "q=go", evil, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().stop_completed);
        let sneak = session.html();
        assert!(sneak.contains("id=surface>unenroll"));
        assert!(sneak.contains("id=badge>Recording"));
        assert!(sneak.contains("Capture will stop before Notes unenrolls"));
        assert!(sneak.contains("Unenroll &amp; stop") || sneak.contains("Unenroll & stop"));
        assert!(!sneak.contains("id=badge>Requested"));

        assert_eq!(
            html::dispatch(&mut session, "GET", "/interrupt", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert!(session.html().contains("id=surface>session"));

        assert_eq!(
            html::dispatch(&mut session, "GET", "/stop", "", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/unenroll", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().permitted, "Notes");

        session.command("session", "").unwrap();
        session.command("releases", "").unwrap();
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/battery", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        let live_battery = session.html();
        assert!(live_battery.contains("id=surface>battery"));
        let live_battery_actions =
            &live_battery[..live_battery.find("<details class=demo>").unwrap()];
        assert!(live_battery_actions.contains("Pause recommended"));
        assert!(live_battery_actions.contains(">Pause<"));
        assert!(live_battery_actions.contains(">Stop<"));
        assert!(live_battery_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_battery_actions.contains("<form method=post action=\"/stop\">"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/unenroll", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().permitted, "Notes");
        let live = session.html();
        assert!(live.contains("id=surface>unenroll"));
        assert!(live.contains("Capture will stop before Notes unenrolls"));
        assert!(live.contains("Unenroll &amp; stop") || live.contains("Unenroll & stop"));
        assert!(!live.contains("enrollment was cleared"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(!live_actions.contains(">Unenroll<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        let back = session.html();
        assert!(back.contains("id=surface>session"));
        assert!(back.contains("<form method=post action=\"/pause\">"));
        assert!(back.contains("<form method=post action=\"/stop\">"));

        session.command("unenroll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/unenroll", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert!(session.view().stop_completed);
        assert_eq!(session.view().permitted, "revoked");
        assert!(session.view().revoke_unacked);
        let requested = session.html();
        assert!(requested.contains("id=surface>unenroll"));
        assert!(requested.contains("Requested"));
        assert!(requested.contains("Journal stays unless you Forget"));
        assert!(
            !requested.contains("journal forgotten") && !requested.contains("Journal forgotten")
        );

        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore8_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore8-plates");
        let port = 17471;
        let local = Some("http://127.0.0.1:17471");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/diagnostics", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/diagnostics", "", local, port),
            html::Status::Redirect
        );
        let diagnostics = session.html();
        assert!(diagnostics.contains("id=surface>diagnostics"));
        assert!(diagnostics.contains("id=title>Diagnostics"));
        assert!(diagnostics.contains("Ready · Demo"));
        assert!(diagnostics.contains("Demo fiction diagnostics"));
        assert!(diagnostics.contains("Leaves Mac"));
        assert!(diagnostics.contains("Never · Demo"));
        assert!(diagnostics.contains("Run Demo"));
        assert!(!diagnostics.contains("multipart") && !diagnostics.contains("application/json"));
        let diagnostics_actions = &diagnostics[..diagnostics.find("<details class=demo>").unwrap()];
        assert!(diagnostics_actions.contains("class=primary"));
        assert_eq!(diagnostics_actions.matches("class=primary").count(), 1);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/backup", "", local, port),
            html::Status::Redirect
        );
        let backup = session.html();
        assert!(backup.contains("id=surface>backup"));
        assert!(backup.contains("id=title>Backup reminder"));
        assert!(backup.contains("Due · Demo"));
        assert!(backup.contains("Demo fiction reminder"));
        assert!(backup.contains("Leaves Mac"));
        assert!(backup.contains("Never · Demo"));
        assert!(backup.contains("Backup Demo"));
        assert!(!backup.contains("Backup &amp; stop") && !backup.contains("Backup & stop"));
        assert!(!backup.contains("icloud") && !backup.contains("off-Mac"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/backup", "q=go", local, port),
            html::Status::Ok
        );
        let idle_get = session.html();
        assert!(idle_get.contains("id=surface>backup"));
        assert!(idle_get.contains("id=badge>Due · Demo"));
        assert!(!idle_get.contains("id=badge>Backing up… · Demo"));
        let idle_get_actions = &idle_get[..idle_get.find("<details class=demo>").unwrap()];
        assert!(!idle_get_actions.contains("Backing up…"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/history", "", local, port),
            html::Status::Redirect
        );
        let history = session.html();
        assert!(history.contains("id=surface>history"));
        assert!(history.contains("id=title>Session history"));
        assert!(history.contains("Empty · Demo"));
        assert!(history.contains("No sessions yet"));
        assert!(history.contains("Notes sessions will list here after Stop"));
        assert!(!history.contains("id=surface>context"));
        assert!(!history.contains("Capture timeline"));
        assert!(!history.contains("Nothing captured yet on this Mac"));
        assert!(!history.contains("No journal rows on this Mac right now"));
        let history_actions = &history[..history.find("<details class=demo>").unwrap()];
        assert!(history_actions.contains("Start capture"));
        assert!(history_actions.contains("disabled"));
        assert!(!history_actions.contains("<form method=post action=\"/start\">"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/contact", "", local, port),
            html::Status::Redirect
        );
        let contact = session.html();
        assert!(contact.contains("id=surface>contact"));
        assert!(contact.contains("id=title>Contact support"));
        assert!(contact.contains("Support · Demo"));
        assert!(contact.contains("distinct from Help"));
        assert!(contact.contains("Telemetry"));
        assert!(contact.contains("Off"));
        assert!(contact.contains("Compose Demo"));
        assert!(!contact.contains("id=surface>help"));
        assert!(!contact.contains("mailto:") && !contact.contains("smtp"));
        assert!(!contact.contains("Open docs"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/contact", "q=sent", local, port),
            html::Status::Redirect
        );
        let sent = session.html();
        assert!(sent.contains("Sent · Demo"));
        assert!(sent.contains("no live mail"));
        assert!(sent.contains("demo-000"));

        let mut missing = OwnerPanel::unavailable();
        missing.command("history", "").unwrap();
        let unavailable = missing.html();
        assert!(unavailable.contains("id=surface>history"));
        assert!(unavailable.contains("Start capture"));
        let unavailable_actions = &unavailable[..unavailable.find("<details class=demo>").unwrap()];
        assert!(unavailable_actions.contains("disabled"));
        assert!(!unavailable_actions.contains("<form method=post action=\"/start\">"));
        missing.command("history", "enroll").unwrap();
        let enroll_first = missing.html();
        assert!(enroll_first.contains("Enroll Notes"));
        let enroll_actions = &enroll_first[..enroll_first.find("<details class=demo>").unwrap()];
        assert!(enroll_actions.contains("disabled"));
        assert!(!enroll_actions.contains("<form method=post action=\"/enroll\">"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("history", "").unwrap();
        let enrolled_history = session.html();
        assert!(enrolled_history.contains("id=surface>history"));
        assert!(enrolled_history.contains("Start capture"));
        assert!(enrolled_history.contains("<form method=post action=\"/start\">"));
        assert!(!enrolled_history.contains("Capture timeline"));

        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for command in ["diagnostics", "history", "contact"] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/backup", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        let live = session.html();
        assert!(live.contains("id=surface>backup"));
        assert!(live.contains("Still capturing") || live.contains("Backup stops capture first"));
        assert!(live.contains("Backup &amp; stop") || live.contains("Backup & stop"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(!live_actions.contains(">Backup Demo<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        let back = session.html();
        assert!(back.contains("id=surface>session"));
        assert!(back.contains("<form method=post action=\"/pause\">"));
        assert!(back.contains("<form method=post action=\"/stop\">"));

        session.command("backup", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "GET", "/backup", "q=go", evil, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let sneak = session.html();
        assert!(sneak.contains("id=surface>backup"));
        assert!(sneak.contains("Still capturing") || sneak.contains("Backup stops capture first"));
        assert!(sneak.contains("Backup &amp; stop") || sneak.contains("Backup & stop"));
        assert!(!sneak.contains("Backing up…"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/backup", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert!(session.view().stop_completed);
        assert_ne!(session.view().happening, "Recording");
        let backing = session.html();
        assert!(backing.contains("id=surface>backup"));
        assert!(backing.contains("Backing up…"));
        assert!(backing.contains("Demo fiction"));
        assert!(!backing.contains("icloud"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_destructive_cannot_stop_recording() {
        let (mut session, directory) = panel("explore11-get-stop");
        let port = 17472;
        let local = Some("http://127.0.0.1:17472");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for (route, query) in [
            ("/unenroll", "q=go"),
            ("/interrupt", "q=go"),
            ("/restart", "q=go"),
            ("/stop", ""),
        ] {
            assert_eq!(
                html::dispatch(&mut session, "GET", route, query, local, port),
                html::Status::Ok,
                "{route}"
            );
            assert_eq!(session.view().happening, "Recording", "{route}");
            assert!(!session.view().stop_completed, "{route}");
            assert_eq!(session.view().permitted, "Notes", "{route}");
        }
        assert_eq!(
            html::dispatch(&mut session, "POST", "/interrupt", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(session.view().stop_completed);
        assert_ne!(session.view().happening, "Recording");
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().closed);
        let stopped = session.html();
        assert!(stopped.contains("id=surface>interrupted"));
        assert!(stopped.contains("enrollment was not cleared"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_backup_cannot_stop_recording() {
        let (mut session, directory) = panel("backup-get-stop");
        let port = 17475;
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/backup", "q=go", None, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert!(!session.view().closed);
        assert_ne!(session.view().backup_demo, BackupDemo::Backing);
        let shown = session.html();
        assert!(shown.contains("id=surface>backup"));
        assert!(shown.contains("Still capturing") || shown.contains("Backup stops capture first"));
        assert!(shown.contains("Backup &amp; stop") || shown.contains("Backup & stop"));
        assert!(!shown.contains("Backing up…"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stale_backup_backing_cannot_mask_recording() {
        let (mut session, directory) = panel("backup-stale-backing");
        let port = 17476;
        let local = Some("http://127.0.0.1:17476");
        let evil = Some("https://evil.example");
        session.command("backup", "").unwrap();
        let idle = session.html();
        assert!(idle.contains("id=surface>backup"));
        assert!(idle.contains("Due · Demo"));
        assert!(idle.contains("/backup?q=backing"));
        session.command("backup", "backing").unwrap();
        assert_eq!(session.view().backup_demo, BackupDemo::Backing);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().backup_demo, BackupDemo::Backing);
        session.command("backup", "backing").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().backup_demo, BackupDemo::Backing);
        let leftover = session.html();
        assert!(leftover.contains("id=surface>backup"));
        assert!(
            leftover.contains("Still capturing") || leftover.contains("Backup stops capture first")
        );
        let leftover_actions = &leftover[..leftover.find("<details class=demo>").unwrap()];
        assert!(leftover_actions.contains("<form method=post action=\"/pause\">"));
        assert!(leftover_actions.contains("<form method=post action=\"/stop\">"));
        assert!(!leftover_actions.contains("Waiting…"));
        assert!(!leftover.contains("Backing up…"));
        session.command("backup", "").unwrap();
        assert_eq!(session.view().backup_demo, BackupDemo::Due);
        session.command("backup", "backing").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().backup_demo, BackupDemo::Backing);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/backup", "q=backing", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().backup_demo, BackupDemo::Backing);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/backup", "q=backing", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/backup", "q=backing", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert!(!session.view().closed);
        assert_ne!(session.view().backup_demo, BackupDemo::Backing);
        let shown = session.html();
        assert!(shown.contains("id=surface>backup"));
        assert!(shown.contains("Still capturing") || shown.contains("Backup stops capture first"));
        assert!(shown.contains("Backup &amp; stop") || shown.contains("Backup & stop"));
        let actions = &shown[..shown.find("<details class=demo>").unwrap()];
        assert!(actions.contains("<form method=post action=\"/pause\">"));
        assert!(actions.contains("<form method=post action=\"/stop\">"));
        assert!(!actions.contains("Waiting…"));
        assert!(!shown.contains("Backing up…"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/backup", "q=done", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().backup_demo, BackupDemo::Done);
        let after_done = session.html();
        let after_actions = &after_done[..after_done.find("<details class=demo>").unwrap()];
        assert!(after_actions.contains("<form method=post action=\"/pause\">"));
        assert!(after_actions.contains("<form method=post action=\"/stop\">"));
        assert!(!after_done.contains("Backed up · Demo"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore9_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore9-plates");
        let port = 17472;
        let local = Some("http://127.0.0.1:17472");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "", local, port),
            html::Status::Redirect
        );
        let disk = session.html();
        assert!(disk.contains("id=surface>disk"));
        assert!(disk.contains("id=title>Disk full"));
        assert!(!disk.contains("Disk full warn") && !disk.contains("warn."));
        assert!(disk.contains("Disk low · Demo"));
        assert!(disk.contains("Demo fiction warning"));
        assert!(disk.contains("Leaves Mac"));
        assert!(disk.contains("Never · Demo"));
        assert!(disk.contains("~180 MB"));
        assert!(disk.contains("Free space Demo"));
        assert!(!disk.contains("Free &amp; stop") && !disk.contains("Free & stop"));
        assert!(!disk.contains("unlink") && !disk.contains("diskutil"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/disk", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().disk_demo, DiskDemo::Low);
        let idle_get = session.html();
        assert!(idle_get.contains("id=title>Disk full"));
        let idle_get_actions = &idle_get[..idle_get.find("<details class=demo>").unwrap()];
        assert!(idle_get_actions.contains("Free space Demo"));
        assert!(!idle_get_actions.contains("Freeing…"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/rate", "", local, port),
            html::Status::Redirect
        );
        let rate = session.html();
        assert!(rate.contains("id=surface>rate"));
        assert!(rate.contains("id=title>Rate limit"));
        assert!(rate.contains("Limited · Demo"));
        assert!(rate.contains("Demo fiction throttle"));
        assert!(rate.contains("~30s"));
        assert!(rate.contains("Wait Demo"));
        assert!(!rate.contains("token bucket") && !rate.contains("429"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/migrate", "", local, port),
            html::Status::Redirect
        );
        let migrate = session.html();
        assert!(migrate.contains("id=surface>migrate"));
        assert!(migrate.contains("id=title>Migration done"));
        assert!(migrate.contains("Migrated · Demo"));
        assert!(migrate.contains("not a live migrate"));
        assert!(migrate.contains("v1 · Demo"));
        let migrate_actions = &migrate[..migrate.find("<details class=demo>").unwrap()];
        assert!(migrate_actions.contains(">Done<"));
        assert!(migrate_actions.contains("class=primary"));
        assert_eq!(migrate_actions.matches("class=primary").count(), 1);
        assert!(!migrate_actions.contains(">Close<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/a11y", "", local, port),
            html::Status::Redirect
        );
        let a11y = session.html();
        assert!(a11y.contains("id=surface>a11y"));
        assert!(a11y.contains("id=title>Accessibility tips"));
        assert!(a11y.contains("Tips · Demo"));
        assert!(a11y.contains("this Mac"));
        assert!(a11y.contains("no live prefs"));
        assert!(a11y.contains("Apply Demo"));
        assert!(!a11y.contains("AXIdentifier") && !a11y.contains("FATFISH_LIVE_AX"));
        assert!(!a11y.contains("linux fake") && !a11y.contains("Needs Accessibility"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/disk", "q=go", evil, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let sneak = session.html();
        assert!(sneak.contains("id=surface>disk"));
        assert!(sneak.contains("id=title>Disk full"));
        assert!(sneak.contains("Free &amp; stop") || sneak.contains("Free & stop"));
        assert!(!sneak.contains("Freeing…"));
        session.command("session", "").unwrap();
        for command in ["rate", "migrate", "a11y"] {
            session.command(command, "").unwrap();
            let html = session.html();
            assert!(html.contains("id=surface>session"), "{command}");
            assert!(
                html.contains("<form method=post action=\"/pause\">"),
                "{command}"
            );
            assert!(
                html.contains("<form method=post action=\"/stop\">"),
                "{command}"
            );
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        let live = session.html();
        assert!(live.contains("id=surface>disk"));
        assert!(live.contains("id=title>Disk full"));
        assert!(
            live.contains("Still capturing") || live.contains("Free space stops capture first")
        );
        assert!(live.contains("Free &amp; stop") || live.contains("Free & stop"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(!live_actions.contains(">Free space Demo<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        let back = session.html();
        assert!(back.contains("id=surface>session"));
        assert!(back.contains("<form method=post action=\"/pause\">"));
        assert!(back.contains("<form method=post action=\"/stop\">"));

        session.command("disk", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert!(session.view().stop_completed);
        assert!(session.view().journal_available);
        assert_ne!(session.view().happening, "Recording");
        let freeing = session.html();
        assert!(freeing.contains("id=surface>disk"));
        assert!(freeing.contains("Freeing…"));
        assert!(freeing.contains("Demo fiction"));
        assert!(!freeing.contains("unlink"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_disk_cannot_stop_recording() {
        let (mut session, directory) = panel("disk-get-stop");
        let port = 17473;
        let local = Some("http://127.0.0.1:17473");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/disk", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().disk_demo, DiskDemo::Low);
        }
        for origin in [None, evil] {
            assert_eq!(
                html::dispatch(&mut session, "POST", "/disk", "q=go", origin, port),
                html::Status::Forbidden
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
        }
        for route in ["/rate", "/migrate", "/a11y"] {
            assert_eq!(
                html::dispatch(&mut session, "GET", route, "q=go", None, port),
                html::Status::Ok,
                "{route}"
            );
            assert_eq!(session.view().happening, "Recording", "{route}");
            assert!(!session.view().stop_completed, "{route}");
        }
        assert!(!session.view().closed);
        let shown = session.html();
        assert!(shown.contains("id=surface>disk"));
        assert!(shown.contains("id=title>Disk full"));
        assert!(shown.contains("Free &amp; stop") || shown.contains("Free & stop"));
        assert!(shown.contains("<form method=post action=\"/disk?q=go\">"));
        assert!(!shown.contains("Freeing…"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stale_disk_freeing_cannot_mask_recording() {
        let (mut session, directory) = panel("disk-stale-freeing");
        let port = 17477;
        let local = Some("http://127.0.0.1:17477");
        let evil = Some("https://evil.example");
        session.command("disk", "").unwrap();
        let idle = session.html();
        assert!(idle.contains("id=surface>disk"));
        assert!(idle.contains("Disk low · Demo"));
        assert!(idle.contains("/disk?q=freeing"));
        session.command("disk", "freeing").unwrap();
        assert_eq!(session.view().disk_demo, DiskDemo::Freeing);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().disk_demo, DiskDemo::Freeing);
        session.command("disk", "freeing").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().disk_demo, DiskDemo::Freeing);
        let leftover = session.html();
        assert!(leftover.contains("id=surface>disk"));
        assert!(
            leftover.contains("Still capturing")
                || leftover.contains("Free space stops capture first")
        );
        let leftover_actions = &leftover[..leftover.find("<details class=demo>").unwrap()];
        assert!(leftover_actions.contains("<form method=post action=\"/pause\">"));
        assert!(leftover_actions.contains("<form method=post action=\"/stop\">"));
        assert!(!leftover_actions.contains("Waiting…"));
        assert!(!leftover.contains("Freeing…"));
        session.command("disk", "").unwrap();
        assert_eq!(session.view().disk_demo, DiskDemo::Low);
        session.command("disk", "freeing").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().disk_demo, DiskDemo::Freeing);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/disk", "q=freeing", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().disk_demo, DiskDemo::Freeing);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "q=freeing", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "q=freeing", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert!(!session.view().closed);
        assert_ne!(session.view().disk_demo, DiskDemo::Freeing);
        let shown = session.html();
        assert!(shown.contains("id=surface>disk"));
        assert!(
            shown.contains("Still capturing") || shown.contains("Free space stops capture first")
        );
        assert!(shown.contains("Free &amp; stop") || shown.contains("Free & stop"));
        let actions = &shown[..shown.find("<details class=demo>").unwrap()];
        assert!(actions.contains("<form method=post action=\"/pause\">"));
        assert!(actions.contains("<form method=post action=\"/stop\">"));
        assert!(!actions.contains("Waiting…"));
        assert!(!shown.contains("Freeing…"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/disk", "q=freed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().disk_demo, DiskDemo::Freed);
        let after_freed = session.html();
        let after_actions = &after_freed[..after_freed.find("<details class=demo>").unwrap()];
        assert!(after_actions.contains("<form method=post action=\"/pause\">"));
        assert!(after_actions.contains("<form method=post action=\"/stop\">"));
        assert!(!after_freed.contains("Space freed · Demo"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore12_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore12-plates");
        let port = 17480;
        let local = Some("http://127.0.0.1:17480");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/reconnect", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/reconnect", "", local, port),
            html::Status::Redirect
        );
        let reconnect = session.html();
        assert!(reconnect.contains("id=surface>reconnect"));
        assert!(reconnect.contains("id=title>Reconnecting"));
        assert!(reconnect.contains("id=badge>Waiting"));
        assert!(reconnect.contains("Brief network interruption"));
        let reconnect_actions = &reconnect[..reconnect.find("<details class=demo>").unwrap()];
        assert!(reconnect_actions.contains(">Dismiss<"));
        assert!(!reconnect_actions.contains(">Pause<"));
        assert!(!reconnect_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "", local, port),
            html::Status::Redirect
        );
        let crash = session.html();
        assert!(crash.contains("id=surface>crash"));
        assert!(crash.contains("id=title>Crash recovered"));
        assert!(crash.contains("id=badge>Recoverable"));
        assert!(crash.contains("Last session can be restored"));
        let crash_actions = &crash[..crash.find("<details class=demo>").unwrap()];
        assert!(crash_actions.contains(">Resume<"));
        assert!(crash_actions.contains("Start again"));
        assert!(crash_actions.contains(">Discard<"));
        assert!(crash_actions.contains("/crash?q=resume"));
        assert!(crash_actions.contains("/crash?q=again"));
        assert_eq!(crash_actions.matches("class=primary").count(), 1);
        assert!(!crash_actions.contains("action=\"/start\""));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=discard", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().crash_demo, CrashDemo::DiscardConfirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm discard"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        assert!(!session.view().forgotten);
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Discard<"));
        assert!(confirm_actions.contains(">Cancel<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/signout", "", local, port),
            html::Status::Redirect
        );
        let signout = session.html();
        assert!(signout.contains("id=surface>signout"));
        assert!(signout.contains("id=title>Sign out"));
        assert!(signout.contains("id=badge>Confirm"));
        assert!(signout.contains("Local journal stays"));
        let signout_actions = &signout[..signout.find("<details class=demo>").unwrap()];
        assert!(signout_actions.contains(">Sign out<"));
        assert!(signout_actions.contains(">Cancel<"));
        assert!(!signout_actions.contains("Sign out &amp; stop"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/login", "", local, port),
            html::Status::Redirect
        );
        let login = session.html();
        assert!(login.contains("id=surface>login"));
        assert!(login.contains("id=title>Open at login"));
        assert!(login.contains("id=badge>Demo"));
        assert!(login.contains("Launch Owner at login"));
        assert!(login.contains("no live login-item"));
        let login_actions = &login[..login.find("<details class=demo>").unwrap()];
        assert!(login_actions.contains(">Done<"));
        assert_eq!(login_actions.matches("class=primary").count(), 1);

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("login", "").unwrap();
        let login_live = session.html();
        assert!(login_live.contains("id=surface>session"));
        assert!(login_live.contains("<form method=post action=\"/pause\">"));
        assert!(login_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn reconnecting_keeps_pause_stop_while_recording() {
        let (mut session, directory) = panel("explore12-reconnect");
        let port = 17481;
        let local = Some("http://127.0.0.1:17481");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/reconnect", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>reconnect"));
        assert!(live.contains("id=badge>Recording"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/reconnect", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().reconnect_demo, ReconnectDemo::Restored);
        let restored = session.html();
        let restored_actions = &restored[..restored.find("<details class=demo>").unwrap()];
        assert!(restored_actions.contains(">Pause<"));
        assert!(restored_actions.contains(">Stop<"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn crash_discard_does_not_forget() {
        let (mut session, directory) = panel("explore12-crash-discard");
        let port = 17482;
        let local = Some("http://127.0.0.1:17482");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().crash_demo, CrashDemo::DiscardConfirm);
        assert!(!session.view().forgotten);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().crash_demo, CrashDemo::Discarded);
        assert!(!session.view().forgotten);
        assert!(!session.view().forget_unacked);
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert!(!session.view().revoke_unacked);
        let discarded = session.html();
        assert!(discarded.contains("Journal and enroll stay"));
        assert!(!discarded.contains("Forget forever"));
        session.command("crash", "").unwrap();
        session.command("enroll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=resume", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().crash_demo, CrashDemo::Resumed);
        assert_eq!(session.view().happening, "Recording");
        session.command("poll", "").unwrap();
        let resumed = session.html();
        assert!(resumed.contains("Last session restored"));
        assert!(resumed.contains("<form method=post action=\"/pause\">"));
        session.command("stop", "").unwrap();
        session.command("crash", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=again", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().crash_demo, CrashDemo::Started);
        assert_ne!(session.view().crash_demo, CrashDemo::Resumed);
        let started = session.html();
        assert!(started.contains("Earlier crash snapshot was left alone"));
        assert!(!started.contains("Last session restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_crash_resume_again_cannot_start_capture() {
        let (mut session, directory) = panel("crash-demo-resume-again");
        let port = 17486;
        let local = Some("http://127.0.0.1:17486");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());

        session.command("crash", "").unwrap();
        let offer = session.html();
        let demo = &offer[offer.find("<details class=demo>").unwrap()..];
        assert!(demo.contains("/crash?q=resumed"));
        assert!(demo.contains("/crash?q=started"));
        assert!(demo.contains(">Resumed<"));
        assert!(demo.contains("Started again"));
        assert!(!demo.contains("/crash?q=resume\""));
        assert!(!demo.contains("/crash?q=again\""));

        for q in ["resume", "again", "resumed", "started"] {
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "GET",
                    "/crash",
                    &format!("q={q}"),
                    local,
                    port
                ),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Idle");
            assert!(!session.view().start_unacked);
            assert!(!session.view().live_capture());
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=resumed", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Idle");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=resumed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().crash_demo, CrashDemo::Resumed);
        assert_eq!(session.view().glance, Glance::Crash);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=started", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().crash_demo, CrashDemo::Started);

        session.command("crash", "").unwrap();
        session.command("crash", "resumed").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().crash_demo, CrashDemo::Resumed);
        session.command("crash", "started").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().crash_demo, CrashDemo::Started);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=resume", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=resumed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().crash_demo, CrashDemo::Resumed);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=started", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().crash_demo, CrashDemo::Started);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/crash", "q=again", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn sign_out_post_only() {
        let (mut session, directory) = panel("explore12-signout");
        let port = 17483;
        let local = Some("http://127.0.0.1:17483");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/signout", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>signout"));
        assert!(shown.contains("Sign out &amp; stop") || shown.contains("Sign out & stop"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/signout", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/signout", "q=signing", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().signout_demo, SignOutDemo::SigningOut);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/signout", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(session.view().stop_completed);
        assert_ne!(session.view().happening, "Recording");
        assert_eq!(session.view().signout_demo, SignOutDemo::SignedOut);
        assert!(!session.view().forgotten);
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_open_at_login_cannot_mask_recording() {
        let (mut session, directory) = panel("explore12-login-mask");
        let port = 17484;
        let local = Some("http://127.0.0.1:17484");
        session.command("login", "on").unwrap();
        assert!(session.view().login_on);
        assert_eq!(session.view().glance, Glance::Login);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("login", "off").unwrap();
        assert!(session.view().login_on);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>login"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/login", "q=off", local, port),
            html::Status::Ok
        );
        assert!(session.view().login_on);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/login", "q=off", local, port),
            html::Status::Redirect
        );
        assert!(session.view().login_on);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore12_cannot_stop_recording() {
        let (mut session, directory) = panel("explore12-get-stop");
        let port = 17485;
        let local = Some("http://127.0.0.1:17485");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/reconnect", "/crash", "/signout", "/login"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert!(!session.view().forgotten, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().crash_demo, CrashDemo::Offer);
        assert_eq!(session.view().signout_demo, SignOutDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore13_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore13-plates");
        let port = 17487;
        let local = Some("http://127.0.0.1:17487");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/mic", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/mic", "", local, port),
            html::Status::Redirect
        );
        let mic = session.html();
        assert!(mic.contains("id=surface>mic"));
        assert!(mic.contains("id=title>Mic muted"));
        assert!(mic.contains("id=badge>Muted"));
        assert!(mic.contains("No audio is being captured"));
        let mic_actions = &mic[..mic.find("<details class=demo>").unwrap()];
        assert!(mic_actions.contains(">Unmute<"));
        assert!(mic_actions.contains(">Dismiss<"));
        assert!(!mic_actions.contains(">Pause<"));
        assert!(!mic_actions.contains(">Stop<"));
        assert!(mic_actions.contains("/mic?q=unmute"));
        assert!(!mic_actions.contains("action=\"/start\""));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "", local, port),
            html::Status::Redirect
        );
        let suspend = session.html();
        assert!(suspend.contains("id=surface>suspend"));
        assert!(suspend.contains("id=title>Suspend recovered"));
        assert!(suspend.contains("id=badge>Recoverable"));
        assert!(suspend.contains("Last session can be restored"));
        let suspend_actions = &suspend[..suspend.find("<details class=demo>").unwrap()];
        assert!(suspend_actions.contains(">Resume<"));
        assert!(suspend_actions.contains("Start again"));
        assert!(suspend_actions.contains(">Discard<"));
        assert!(suspend_actions.contains("/suspend?q=resume"));
        assert!(suspend_actions.contains("/suspend?q=again"));
        assert_eq!(suspend_actions.matches("class=primary").count(), 1);
        assert!(!suspend_actions.contains("action=\"/start\""));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=discard", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().suspend_demo, SuspendDemo::DiscardConfirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm discard"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        assert!(!session.view().forgotten);
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Discard<"));
        assert!(confirm_actions.contains(">Cancel<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/wipe", "", local, port),
            html::Status::Redirect
        );
        let wipe = session.html();
        assert!(wipe.contains("id=surface>wipe"));
        assert!(wipe.contains("id=title>Wipe local data"));
        assert!(wipe.contains("id=badge>Confirm"));
        assert!(wipe.contains("journal and cache"));
        assert!(wipe.contains("Clears on confirm"));
        assert!(!wipe.contains("Cleared on this device"));
        assert!(!wipe.contains("enroll revoked"));
        assert!(!wipe.contains("Forget forever"));
        let wipe_actions = &wipe[..wipe.find("<details class=demo>").unwrap()];
        assert!(wipe_actions.contains(">Wipe<"));
        assert!(wipe_actions.contains(">Cancel<"));
        assert!(!wipe_actions.contains("Wipe &amp; stop"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/quiet", "", local, port),
            html::Status::Redirect
        );
        let quiet = session.html();
        assert!(quiet.contains("id=surface>quiet"));
        assert!(quiet.contains("id=title>Quiet hours"));
        assert!(quiet.contains("id=badge>Demo"));
        assert!(quiet.contains("Mute Owner alerts overnight"));
        assert!(quiet.contains("no live quiet-hours"));
        let quiet_actions = &quiet[..quiet.find("<details class=demo>").unwrap()];
        assert!(quiet_actions.contains(">Done<"));
        assert_eq!(quiet_actions.matches("class=primary").count(), 1);

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("quiet", "").unwrap();
        let quiet_live = session.html();
        assert!(quiet_live.contains("id=surface>session"));
        assert!(quiet_live.contains("<form method=post action=\"/pause\">"));
        assert!(quiet_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn mic_muted_keeps_pause_stop_while_recording() {
        let (mut session, directory) = panel("explore13-mic");
        let port = 17488;
        let local = Some("http://127.0.0.1:17488");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/mic", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>mic"));
        assert!(live.contains("id=badge>Recording"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains(">Unmute<"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/mic", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().mic_demo, MicDemo::Unmuted);
        let dismissed = session.html();
        let dismissed_actions = &dismissed[..dismissed.find("<details class=demo>").unwrap()];
        assert!(dismissed_actions.contains(">Pause<"));
        assert!(dismissed_actions.contains(">Stop<"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn suspend_discard_does_not_forget() {
        let (mut session, directory) = panel("explore13-suspend-discard");
        let port = 17489;
        let local = Some("http://127.0.0.1:17489");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().suspend_demo, SuspendDemo::DiscardConfirm);
        assert!(!session.view().forgotten);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().suspend_demo, SuspendDemo::Discarded);
        assert!(!session.view().forgotten);
        assert!(!session.view().forget_unacked);
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert!(!session.view().revoke_unacked);
        let discarded = session.html();
        assert!(discarded.contains("Journal and enroll stay"));
        assert!(!discarded.contains("Forget forever"));
        session.command("suspend", "").unwrap();
        session.command("enroll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=resume", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().suspend_demo, SuspendDemo::Resumed);
        assert_eq!(session.view().happening, "Recording");
        session.command("poll", "").unwrap();
        let resumed = session.html();
        assert!(resumed.contains("Session restored after suspend"));
        assert!(resumed.contains("<form method=post action=\"/pause\">"));
        session.command("stop", "").unwrap();
        session.command("suspend", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=again", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().suspend_demo, SuspendDemo::Started);
        assert_ne!(session.view().suspend_demo, SuspendDemo::Resumed);
        let started = session.html();
        assert!(started.contains("Earlier suspend snapshot was left alone"));
        assert!(!started.contains("Session restored after suspend"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_suspend_resume_again_cannot_start_capture() {
        let (mut session, directory) = panel("suspend-demo-resume-again");
        let port = 17490;
        let local = Some("http://127.0.0.1:17490");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());

        session.command("suspend", "").unwrap();
        let offer = session.html();
        let demo = &offer[offer.find("<details class=demo>").unwrap()..];
        assert!(demo.contains("/suspend?q=resumed"));
        assert!(demo.contains("/suspend?q=started"));
        assert!(demo.contains(">Resumed<"));
        assert!(demo.contains("Started again"));
        assert!(!demo.contains("/suspend?q=resume\""));
        assert!(!demo.contains("/suspend?q=again\""));

        for q in ["resume", "again", "resumed", "started"] {
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "GET",
                    "/suspend",
                    &format!("q={q}"),
                    local,
                    port
                ),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Idle");
            assert!(!session.view().start_unacked);
            assert!(!session.view().live_capture());
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=resumed", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Idle");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=resumed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().suspend_demo, SuspendDemo::Resumed);
        assert_eq!(session.view().glance, Glance::Suspend);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=started", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().suspend_demo, SuspendDemo::Started);

        session.command("suspend", "").unwrap();
        session.command("suspend", "resumed").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().suspend_demo, SuspendDemo::Resumed);
        session.command("suspend", "started").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().suspend_demo, SuspendDemo::Started);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=resume", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=resumed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().suspend_demo, SuspendDemo::Resumed);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=started", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().suspend_demo, SuspendDemo::Started);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/suspend", "q=again", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn wipe_post_only() {
        let (mut session, directory) = panel("explore13-wipe");
        let port = 17491;
        let local = Some("http://127.0.0.1:17491");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert_eq!(session.hits.len(), 1);
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/wipe", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.hits.len(), 1);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>wipe"));
        assert!(shown.contains("Wipe &amp; stop") || shown.contains("Wipe & stop"));
        assert!(shown.contains("Clears on confirm"));
        assert!(!shown.contains("Cleared on this device"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/wipe", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.hits.len(), 1);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/wipe", "q=wiping", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().wipe_demo, WipeDemo::Wiping);
        assert_eq!(session.hits.len(), 1);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/wipe", "q=go", local, port),
            html::Status::Redirect
        );
        assert!(session.view().stop_completed);
        assert_ne!(session.view().happening, "Recording");
        assert_eq!(session.view().wipe_demo, WipeDemo::Wiped);
        assert!(session.view().forgotten);
        assert!(!session.view().revoke_unacked);
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        session.command("inspect", CANARY).unwrap();
        assert!(session.hits.is_empty());
        let wiped = session.html();
        assert!(wiped.contains("Enrollment stays"));
        assert!(wiped.contains("Cleared on this device"));
        assert!(!wiped.contains("enroll revoked"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn wipe_clears_all_enrolled_sources() {
        let (mut session, directory) = panel("wipe-all-sources");
        let port = 17494;
        let local = Some("http://127.0.0.1:17494");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.enroll_bundle("com.other.app").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", "other-canary").unwrap();
        session.command("inspect", CANARY).unwrap();
        assert_eq!(session.hits.len(), 1);
        session.command("inspect", "other-canary").unwrap();
        assert_eq!(session.hits.len(), 1);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/wipe", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().wipe_demo, WipeDemo::Wiped);
        assert!(session.view().forgotten);
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert!(!session.view().revoke_unacked);
        session.command("inspect", CANARY).unwrap();
        assert!(session.hits.is_empty());
        session.command("inspect", "other-canary").unwrap();
        assert!(session.hits.is_empty());
        let wiped = session.html();
        assert!(wiped.contains("id=badge>Wiped"));
        assert!(wiped.contains("Enrollment stays"));
        assert!(wiped.contains("Cleared on this device"));
        assert!(!wiped.contains("enroll revoked"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn wipe_delete_failure_does_not_report_wiped() {
        let (mut session, directory) = panel("wipe-delete-fail");
        let port = 17495;
        let local = Some("http://127.0.0.1:17495");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert_eq!(session.hits.len(), 1);
        session.inject_storage_fault("delete");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/wipe", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().wipe_demo, WipeDemo::Confirm);
        assert_ne!(session.view().wipe_demo, WipeDemo::Wiped);
        assert!(!session.view().forgotten);
        assert_eq!(session.hits.len(), 1);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().failure, Some("transition_failed"));
        let failed = session.html();
        assert!(failed.contains("id=failure"));
        assert!(failed.contains("id=badge>Confirm"));
        assert!(failed.contains("Clears on confirm"));
        assert!(!failed.contains("id=badge>Wiped"));
        assert!(!failed.contains("Cleared on this device"));
        session.command("inspect", CANARY).unwrap();
        assert_eq!(session.hits.len(), 1);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_quiet_hours_cannot_mask_recording() {
        let (mut session, directory) = panel("explore13-quiet-mask");
        let port = 17492;
        let local = Some("http://127.0.0.1:17492");
        session.command("quiet", "on").unwrap();
        assert!(session.view().quiet_on);
        assert_eq!(session.view().glance, Glance::Quiet);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("quiet", "off").unwrap();
        assert!(session.view().quiet_on);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>quiet"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/quiet", "q=off", local, port),
            html::Status::Ok
        );
        assert!(session.view().quiet_on);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quiet", "q=off", local, port),
            html::Status::Redirect
        );
        assert!(session.view().quiet_on);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore13_cannot_stop_recording() {
        let (mut session, directory) = panel("explore13-get-stop");
        let port = 17493;
        let local = Some("http://127.0.0.1:17493");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/mic", "/suspend", "/wipe", "/quiet"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert!(!session.view().forgotten, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().suspend_demo, SuspendDemo::Offer);
        assert_eq!(session.view().wipe_demo, WipeDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore14_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore14-plates");
        let port = 17500;
        let local = Some("http://127.0.0.1:17500");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/display", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/display", "", local, port),
            html::Status::Redirect
        );
        let display = session.html();
        assert!(display.contains("id=surface>display"));
        assert!(display.contains("id=title>Display changed"));
        assert!(display.contains("id=badge>Idle"));
        assert!(display.contains("A display was added or rearranged"));
        assert!(display.contains("No capture is running"));
        let display_actions = &display[..display.find("<details class=demo>").unwrap()];
        assert!(display_actions.contains(">Dismiss<"));
        assert!(!display_actions.contains(">Pause<"));
        assert!(!display_actions.contains(">Stop<"));
        assert!(!display_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/thermal", "", local, port),
            html::Status::Redirect
        );
        let thermal = session.html();
        assert!(thermal.contains("id=surface>thermal"));
        assert!(thermal.contains("id=title>Running warm"));
        assert!(thermal.contains("id=badge>Demo"));
        assert!(thermal.contains("This device is warm"));
        assert!(thermal.contains("no live thermal"));
        let thermal_actions = &thermal[..thermal.find("<details class=demo>").unwrap()];
        assert!(thermal_actions.contains(">Dismiss<"));
        assert_eq!(thermal_actions.matches("class=primary").count(), 1);
        assert!(!thermal_actions.contains(">Pause<"));
        assert!(!thermal_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "", local, port),
            html::Status::Redirect
        );
        let rename = session.html();
        assert!(rename.contains("id=surface>rename"));
        assert!(rename.contains("id=title>Rename device"));
        assert!(rename.contains("id=badge>Edit"));
        assert!(rename.contains("Choose a name for this Owner device"));
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        let rename_actions = &rename[..rename.find("<details class=demo>").unwrap()];
        assert!(rename.contains("<form method=post action=/rename id=rename>"));
        assert!(rename.contains("name=q value=\"Studio NUC\""));
        assert!(
            rename_actions
                .contains("<button type=submit form=rename class=primary>Rename</button>")
        );
        assert!(rename_actions.contains(">Cancel<"));
        assert!(!rename_actions.contains("Confirm rename"));
        assert!(!rename_actions.contains("Desk+Mac"));
        assert!(!rename_actions.contains("/rename?q="));
        assert!(!rename_actions.contains(">Pause<"));
        assert!(!rename_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/exportdone", "", local, port),
            html::Status::Redirect
        );
        let exported = session.html();
        assert!(exported.contains("id=surface>exportdone"));
        assert!(exported.contains("id=title>Export complete"));
        assert!(exported.contains("id=badge>Demo"));
        assert!(exported.contains("not a live export"));
        assert!(!exported.contains("Downloads"));
        let exported_actions = &exported[..exported.find("<details class=demo>").unwrap()];
        assert!(exported_actions.contains(">Done<"));
        assert_eq!(exported_actions.matches("class=primary").count(), 1);
        assert!(!exported_actions.contains("Open"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("thermal", "").unwrap();
        let thermal_live = session.html();
        assert!(thermal_live.contains("id=surface>session"));
        assert!(thermal_live.contains("<form method=post action=\"/pause\">"));
        assert!(thermal_live.contains("<form method=post action=\"/stop\">"));

        session.command("exportdone", "").unwrap();
        let export_live = session.html();
        assert!(export_live.contains("id=surface>session"));
        assert!(export_live.contains("<form method=post action=\"/pause\">"));
        assert!(export_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn display_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore14-display");
        let port = 17501;
        let local = Some("http://127.0.0.1:17501");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/display", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>display"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("Capture continues on the current layout"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/display", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().display_demo, DisplayDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_thermal_cannot_mask_recording() {
        let (mut session, directory) = panel("explore14-thermal-mask");
        let port = 17502;
        let local = Some("http://127.0.0.1:17502");
        session.command("thermal", "").unwrap();
        assert_eq!(session.view().thermal_demo, ThermalDemo::Warn);
        assert_eq!(session.view().glance, Glance::Thermal);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("thermal", "noted").unwrap();
        assert_eq!(session.view().thermal_demo, ThermalDemo::Warn);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>thermal"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/thermal", "q=noted", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().thermal_demo, ThermalDemo::Warn);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/thermal", "q=noted", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().thermal_demo, ThermalDemo::Warn);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_export_complete_cannot_mask_recording() {
        let (mut session, directory) = panel("explore14-export-mask");
        let port = 17503;
        let local = Some("http://127.0.0.1:17503");
        session.command("exportdone", "").unwrap();
        assert_eq!(session.view().export_done_demo, ExportDoneDemo::Ready);
        assert_eq!(session.view().glance, Glance::ExportDone);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("exportdone", "saved").unwrap();
        assert_eq!(session.view().export_done_demo, ExportDoneDemo::Ready);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>exportdone"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/exportdone", "q=saved", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().export_done_demo, ExportDoneDemo::Ready);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/exportdone", "q=saved", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().export_done_demo, ExportDoneDemo::Ready);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn rename_post_only() {
        let (mut session, directory) = panel("explore14-rename-post");
        let port = 17504;
        let local = Some("http://127.0.0.1:17504");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().device_name, "Studio NUC");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/rename", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().device_name, "Studio NUC");
            assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>rename"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=renamed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().rename_demo, RenameDemo::Done);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn rename_typed_name_is_applied() {
        let (mut session, directory) = panel("explore14-rename-typed");
        let port = 17508;
        let local = Some("http://127.0.0.1:17508");
        let evil = Some("https://evil.example");
        let enter = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17508\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        let (method, route, query) = html::routed_request(enter);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Confirm);
        assert_eq!(session.view().rename_draft, "Office Pi");
        assert_eq!(session.view().device_name, "Studio NUC");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm.contains("Office Pi"));
        assert!(confirm_actions.contains("Confirm rename"));
        assert!(!confirm_actions.contains("Desk+Mac"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Done);
        assert_eq!(session.view().device_name, "Office Pi");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn rename_typed_name_survives_split_body() {
        let (mut session, directory) = panel("explore14-rename-split");
        let port = 17509;
        let local = Some("http://127.0.0.1:17509");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17509\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 11\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=Office+Pi"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Confirm);
        assert_eq!(session.view().rename_draft, "Office Pi");
        assert_eq!(session.view().device_name, "Studio NUC");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm.contains("Office Pi"));
        assert!(confirm_actions.contains("Confirm rename"));
        assert!(!confirm_actions.contains("Desk+Mac"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn rename_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore14-rename-cancel");
        let port = 17505;
        let local = Some("http://127.0.0.1:17505");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=Desk+Mac", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Confirm);
        assert_eq!(session.view().rename_draft, "Desk Mac");
        assert_eq!(session.view().device_name, "Studio NUC");
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains("Confirm rename"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/rename", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=Desk+Mac", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().rename_demo, RenameDemo::Done);
        assert_eq!(session.view().device_name, "Desk Mac");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_rename_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore14-rename-demo");
        let port = 17506;
        let local = Some("http://127.0.0.1:17506");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=renamed", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=renamed", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().rename_demo, RenameDemo::Done);
        assert_eq!(session.view().device_name, "Studio NUC");
        session.command("rename", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/rename", "q=renamed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().rename_demo, RenameDemo::Done);
        assert_eq!(session.view().device_name, "Studio NUC");
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore14_cannot_stop_recording() {
        let (mut session, directory) = panel("explore14-get-stop");
        let port = 17507;
        let local = Some("http://127.0.0.1:17507");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/display", "/thermal", "/rename", "/exportdone"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(session.view().device_name, "Studio NUC", "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().display_demo, DisplayDemo::Idle);
        assert_eq!(session.view().thermal_demo, ThermalDemo::Warn);
        assert_eq!(session.view().rename_demo, RenameDemo::Edit);
        assert_eq!(session.view().export_done_demo, ExportDoneDemo::Ready);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore15_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore15-plates");
        let port = 17510;
        let local = Some("http://127.0.0.1:17510");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/permission", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/permission", "", local, port),
            html::Status::Redirect
        );
        let permission = session.html();
        assert!(permission.contains("id=surface>permission"));
        assert!(permission.contains("id=title>Permission revoked"));
        assert!(permission.contains("id=badge>Idle"));
        assert!(permission.contains("Screen or input permission was revoked"));
        assert!(permission.contains("Open settings to restore access"));
        let permission_actions = &permission[..permission.find("<details class=demo>").unwrap()];
        assert!(permission_actions.contains("Open settings"));
        assert!(permission_actions.contains(">Dismiss<"));
        assert!(!permission_actions.contains(">Pause<"));
        assert!(!permission_actions.contains(">Stop<"));
        assert!(!permission.contains("Granted"));
        assert!(!permission.contains("id=badge>Demo"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/updateinstall", "", local, port),
            html::Status::Redirect
        );
        let installing = session.html();
        assert!(installing.contains("id=surface>updateinstall"));
        assert!(installing.contains("id=title>Update installing"));
        assert!(installing.contains("id=badge>Demo"));
        assert!(installing.contains("no live updater"));
        assert!(installing.contains("62%"));
        let installing_actions = &installing[..installing.find("<details class=demo>").unwrap()];
        assert!(installing_actions.contains(">Dismiss<"));
        assert!(installing_actions.contains("action=\"/home\""));
        assert!(!installing_actions.contains("/updateinstall?q=done"));
        assert_eq!(installing_actions.matches("class=primary").count(), 1);
        assert!(!installing_actions.contains(">Done<"));
        assert!(!installing_actions.contains(">Pause<"));
        assert!(!installing_actions.contains(">Stop<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/home", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().update_install_demo,
            UpdateInstallDemo::Installing
        );
        assert_eq!(session.view().glance, Glance::Home);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/share", "", local, port),
            html::Status::Redirect
        );
        let share = session.html();
        assert!(share.contains("id=surface>share"));
        assert!(share.contains("id=title>Share link"));
        assert!(share.contains("id=badge>Demo"));
        assert!(share.contains("https://owner.example/s/8f3k-demo"));
        assert!(share.contains("no live share API"));
        assert!(share.contains("no revoke"));
        let share_actions = &share[..share.find("<details class=demo>").unwrap()];
        assert!(share_actions.contains(">Copy<"));
        assert!(share_actions.contains(">Done<"));
        assert!(!share_actions.contains(">Pause<"));
        assert!(!share_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "", local, port),
            html::Status::Redirect
        );
        let archive = session.html();
        assert!(archive.contains("id=surface>archive"));
        assert!(archive.contains("id=title>Archive session"));
        assert!(archive.contains("id=badge>Request"));
        assert!(archive.contains("Move this session out of the active list"));
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        let archive_actions = &archive[..archive.find("<details class=demo>").unwrap()];
        assert!(archive_actions.contains(">Archive<"));
        assert!(archive_actions.contains(">Cancel<"));
        assert!(!archive_actions.contains("Archive &amp; stop"));
        assert!(!archive_actions.contains(">Pause<"));
        assert!(!archive_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("updateinstall", "").unwrap();
        let install_live = session.html();
        assert!(install_live.contains("id=surface>session"));
        assert!(install_live.contains("<form method=post action=\"/pause\">"));
        assert!(install_live.contains("<form method=post action=\"/stop\">"));

        session.command("share", "").unwrap();
        let share_live = session.html();
        assert!(share_live.contains("id=surface>session"));
        assert!(share_live.contains("<form method=post action=\"/pause\">"));
        assert!(share_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn permission_keeps_pause_stop() {
        let (mut session, directory) = panel("explore15-permission");
        let port = 17511;
        let local = Some("http://127.0.0.1:17511");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/permission", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>permission"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("Screen or input permission was revoked"));
        assert!(live.contains("Open settings to restore access"));
        assert!(!permission_line(&live).contains("paused"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Open settings"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn permission_recording_copy_does_not_claim_paused() {
        let (mut session, directory) = panel("explore15-permission-copy");
        let port = 17520;
        let local = Some("http://127.0.0.1:17520");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/permission", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        session.command("record", CANARY).unwrap();
        let live = session.html();
        let line = permission_line(&live);
        assert!(live.contains("id=surface>permission"));
        assert!(live.contains("id=badge>Recording"));
        assert!(line.contains("Screen or input permission was revoked"));
        assert!(line.contains("Open settings to restore access"));
        assert!(!line.contains("paused"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/permission", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn permission_dismiss_does_not_stop() {
        let (mut session, directory) = panel("explore15-permission-dismiss");
        let port = 17512;
        let local = Some("http://127.0.0.1:17512");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/permission", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/permission", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_update_install_cannot_mask_recording() {
        let (mut session, directory) = panel("explore15-update-mask");
        let port = 17513;
        let local = Some("http://127.0.0.1:17513");
        session.command("updateinstall", "").unwrap();
        assert_eq!(
            session.view().update_install_demo,
            UpdateInstallDemo::Installing
        );
        assert_eq!(session.view().glance, Glance::UpdateInstall);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("updateinstall", "done").unwrap();
        assert_eq!(
            session.view().update_install_demo,
            UpdateInstallDemo::Installing
        );
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>updateinstall"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/updateinstall", "q=done", local, port),
            html::Status::Ok
        );
        assert_eq!(
            session.view().update_install_demo,
            UpdateInstallDemo::Installing
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/updateinstall",
                "q=done",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().update_install_demo,
            UpdateInstallDemo::Installing
        );
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_share_cannot_mask_recording() {
        let (mut session, directory) = panel("explore15-share-mask");
        let port = 17514;
        let local = Some("http://127.0.0.1:17514");
        session.command("share", "").unwrap();
        assert_eq!(session.view().share_demo, ShareDemo::Link);
        assert_eq!(session.view().glance, Glance::Share);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("share", "copied").unwrap();
        assert_eq!(session.view().share_demo, ShareDemo::Link);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>share"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/share", "q=copied", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().share_demo, ShareDemo::Link);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/share", "q=copied", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().share_demo, ShareDemo::Link);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn archive_post_only() {
        let (mut session, directory) = panel("explore15-archive-post");
        let port = 17515;
        let local = Some("http://127.0.0.1:17515");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/archive", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>archive"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().archive_demo, ArchiveDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains("Archive &amp; stop"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=go", local, port),
            html::Status::Redirect
        );
        assert_ne!(session.view().happening, "Recording");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().archive_demo, ArchiveDemo::Archived);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn archive_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore15-archive-cancel");
        let port = 17516;
        let local = Some("http://127.0.0.1:17516");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().archive_demo, ArchiveDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Archive<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/archive", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/archive", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().archive_demo, ArchiveDemo::Archived);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_update_install_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore15-update-mutate");
        let port = 17517;
        let local = Some("http://127.0.0.1:17517");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/updateinstall", "q=done", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/updateinstall",
                "q=done",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().update_install_demo, UpdateInstallDemo::Ready);
        session.command("updateinstall", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/updateinstall",
                "q=done",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().update_install_demo, UpdateInstallDemo::Ready);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_share_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore15-share-mutate");
        let port = 17518;
        let local = Some("http://127.0.0.1:17518");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/share", "q=copied", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/share", "q=copied", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().share_demo, ShareDemo::Copied);
        session.command("share", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/share", "q=copied", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().share_demo, ShareDemo::Copied);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore15_cannot_stop_recording() {
        let (mut session, directory) = panel("explore15-get-stop");
        let port = 17519;
        let local = Some("http://127.0.0.1:17519");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/permission", "/updateinstall", "/share", "/archive"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(session.view().archive_demo, ArchiveDemo::Request, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(
            session.view().update_install_demo,
            UpdateInstallDemo::Installing
        );
        assert_eq!(session.view().share_demo, ShareDemo::Link);
        assert_eq!(session.view().archive_demo, ArchiveDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore16_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore16-plates");
        let port = 17521;
        let local = Some("http://127.0.0.1:17521");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "", local, port),
            html::Status::Redirect
        );
        let locked = session.html();
        assert!(locked.contains("id=surface>locked"));
        assert!(locked.contains("id=title>Locked recovered"));
        assert!(locked.contains("id=badge>Recoverable"));
        assert!(locked.contains("Screen lock ended"));
        assert!(locked.contains("Capture may need Resume"));
        let locked_actions = &locked[..locked.find("<details class=demo>").unwrap()];
        assert!(locked_actions.contains(">Resume<"));
        assert!(locked_actions.contains(">Start again<"));
        assert!(locked_actions.contains(">Discard<"));
        assert!(!locked_actions.contains(">Pause<"));
        assert!(!locked_actions.contains(">Stop<"));
        assert!(!locked.contains("id=badge>Demo"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/sourcegone", "", local, port),
            html::Status::Redirect
        );
        let source = session.html();
        assert!(source.contains("id=surface>sourcegone"));
        assert!(source.contains("id=title>Source unavailable"));
        assert!(source.contains("id=badge>Idle"));
        assert!(
            source.contains("window closed or app unavailable")
                || source.contains("window or display")
        );
        let source_actions = &source[..source.find("<details class=demo>").unwrap()];
        assert!(source_actions.contains("Open sources"));
        assert!(source_actions.contains("action=\"/sources\""));
        assert!(source_actions.contains(">Dismiss<"));
        assert!(!source_actions.contains(">Pause<"));
        assert!(!source_actions.contains(">Stop<"));
        assert!(!source.contains("id=badge>Demo"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/diagnosticsdemo", "", local, port),
            html::Status::Redirect
        );
        let diag = session.html();
        assert!(diag.contains("id=surface>diagnosticsdemo"));
        assert!(diag.contains("id=title>Diagnostics"));
        assert!(diag.contains("id=badge>Demo"));
        assert!(diag.contains("Send is fiction"));
        assert!(diag.contains("nothing leaves this device"));
        assert!(diag.contains("Owner diagnostics (sample)"));
        let diag_actions = &diag[..diag.find("<details class=demo>").unwrap()];
        assert!(diag_actions.contains(">Dismiss<"));
        assert!(diag_actions.contains("action=\"/home\""));
        assert!(diag_actions.contains("Copy report"));
        assert!(diag_actions.contains("Send diagnostics"));
        assert_eq!(diag_actions.matches("class=primary").count(), 1);
        assert!(!diag_actions.contains(">Pause<"));
        assert!(!diag_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "", local, port),
            html::Status::Redirect
        );
        let moved = session.html();
        assert!(moved.contains("id=surface>move"));
        assert!(moved.contains("id=title>Move journal"));
        assert!(moved.contains("id=badge>Request"));
        assert!(moved.contains("Moves journal files only"));
        assert!(moved.contains("enroll stays"));
        assert!(moved.contains(session.view().journal_path));
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        let move_actions = &moved[..moved.find("<details class=demo>").unwrap()];
        assert!(move_actions.contains(">Move<"));
        assert!(move_actions.contains(">Cancel<"));
        assert!(!move_actions.contains("Move &amp; stop"));
        assert!(!move_actions.contains(">Pause<"));
        assert!(!move_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("diagnosticsdemo", "").unwrap();
        let diag_live = session.html();
        assert!(diag_live.contains("id=surface>session"));
        assert!(diag_live.contains("<form method=post action=\"/pause\">"));
        assert!(diag_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locked_resume_and_start_again_via_post() {
        let (mut session, directory) = panel("explore16-locked-start");
        let port = 17522;
        let local = Some("http://127.0.0.1:17522");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=resume", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().locked_demo, LockedDemo::Resume);
        assert_eq!(session.view().glance, Glance::Locked);
        let resumed = session.html();
        assert!(resumed.contains("id=surface>locked"));
        assert!(resumed.contains("id=badge>Recording"));
        assert!(permission_line(&resumed).contains("Capture resumed after unlock"));
        let resumed_actions = &resumed[..resumed.find("<details class=demo>").unwrap()];
        assert!(resumed_actions.contains(">Pause<"));
        assert!(resumed_actions.contains(">Stop<"));
        assert!(resumed_actions.contains("<form method=post action=\"/pause\">"));
        session.command("stop", "").unwrap();
        assert_ne!(session.view().happening, "Recording");
        session.command("locked", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=again", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().locked_demo, LockedDemo::Again);
        assert_ne!(session.view().locked_demo, LockedDemo::Resume);
        let started = session.html();
        assert!(permission_line(&started).contains("Earlier lock snapshot was left alone"));
        assert!(!permission_line(&started).contains("Capture resumed after unlock"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_locked_resume_again_cannot_start_capture() {
        let (mut session, directory) = panel("locked-demo-resume-again");
        let port = 17537;
        let local = Some("http://127.0.0.1:17537");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());

        session.command("locked", "").unwrap();
        let offer = session.html();
        let demo = &offer[offer.find("<details class=demo>").unwrap()..];
        assert!(demo.contains("/locked?q=resumed"));
        assert!(demo.contains("/locked?q=started"));
        assert!(demo.contains(">Resumed<"));
        assert!(demo.contains("Started again"));
        assert!(!demo.contains("/locked?q=resume\""));
        assert!(!demo.contains("/locked?q=again\""));

        for q in ["resume", "again", "resumed", "started"] {
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "GET",
                    "/locked",
                    &format!("q={q}"),
                    local,
                    port
                ),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Idle");
            assert!(!session.view().start_unacked);
            assert!(!session.view().live_capture());
        }

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=resumed", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Idle");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=resumed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().locked_demo, LockedDemo::Resume);
        assert_eq!(session.view().glance, Glance::Locked);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=started", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().locked_demo, LockedDemo::Again);

        session.command("locked", "").unwrap();
        session.command("locked", "resumed").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().locked_demo, LockedDemo::Resume);
        session.command("locked", "started").unwrap();
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().locked_demo, LockedDemo::Again);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=resume", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=resumed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().start_unacked);
        assert!(!session.view().live_capture());
        assert_eq!(session.view().locked_demo, LockedDemo::Resume);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=started", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().locked_demo, LockedDemo::Again);

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=again", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locked_discard_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore16-locked-discard");
        let port = 17523;
        let local = Some("http://127.0.0.1:17523");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locked_demo, LockedDemo::Offer);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=discard", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locked_demo, LockedDemo::DiscardConfirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm discard"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Discard<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locked_demo, LockedDemo::Offer);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/locked", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().locked_demo, LockedDemo::Offer);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=discard", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locked_demo, LockedDemo::Discarded);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locked_discard_does_not_forget() {
        let (mut session, directory) = panel("explore16-locked-keep");
        let port = 17524;
        let local = Some("http://127.0.0.1:17524");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=discard", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locked_demo, LockedDemo::Discarded);
        assert!(!session.view().forgotten);
        assert!(!session.view().forget_unacked);
        assert_eq!(session.view().permitted, "Notes");
        assert!(session.view().journal_available);
        assert!(!session.view().revoke_unacked);
        let discarded = session.html();
        assert!(discarded.contains("journal and enroll remain"));
        assert!(!discarded.contains("Forget forever"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locked_copy_does_not_claim_resumed_or_paused() {
        let (mut session, directory) = panel("explore16-locked-copy");
        let port = 17525;
        let local = Some("http://127.0.0.1:17525");
        session.command("enroll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locked", "", local, port),
            html::Status::Redirect
        );
        let offer = session.html();
        let line = permission_line(&offer);
        assert!(line.contains("Capture may need Resume"));
        assert!(!line.contains("resumed"));
        assert!(!line.contains("paused"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/locked", "q=resume", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().locked_demo, LockedDemo::Offer);
        assert!(!permission_line(&session.html()).contains("resumed"));
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("locked", "").unwrap();
        let live = session.html();
        assert!(live.contains("id=badge>Recording"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("may need Resume"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn source_keeps_pause_stop() {
        let (mut session, directory) = panel("explore16-source");
        let port = 17526;
        let local = Some("http://127.0.0.1:17526");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sourcegone", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>sourcegone"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("window closed or app unavailable"));
        assert!(!permission_line(&live).contains("paused"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Open sources"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/sources\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn source_dismiss_does_not_stop() {
        let (mut session, directory) = panel("explore16-source-dismiss");
        let port = 17527;
        let local = Some("http://127.0.0.1:17527");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sourcegone", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/sourcegone", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn source_open_sources_is_navigation() {
        let (mut session, directory) = panel("explore16-source-nav");
        let port = 17528;
        let local = Some("http://127.0.0.1:17528");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sourcegone", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sources", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Sources);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sourcegone", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sources", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().permitted, "Notes");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn source_copy_is_truthful() {
        let (mut session, directory) = panel("explore16-source-copy");
        let port = 17529;
        let local = Some("http://127.0.0.1:17529");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sourcegone", "", local, port),
            html::Status::Redirect
        );
        let live = session.html();
        let line = permission_line(&live);
        assert!(line.contains("window closed or app unavailable"));
        assert!(!line.contains("paused"));
        assert!(!line.contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/sourcegone", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().source_gone_demo, SourceGoneDemo::Default);
        assert!(!session.view().stop_completed);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_diagnostics_cannot_mask_recording() {
        let (mut session, directory) = panel("explore16-diag-mask");
        let port = 17530;
        let local = Some("http://127.0.0.1:17530");
        session.command("diagnosticsdemo", "").unwrap();
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Idle
        );
        assert_eq!(session.view().glance, Glance::DiagnosticsReport);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("diagnosticsdemo", "sent").unwrap();
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Idle
        );
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>diagnosticsdemo"));
        assert_eq!(
            html::dispatch(
                &mut session,
                "GET",
                "/diagnosticsdemo",
                "q=sent",
                local,
                port
            ),
            html::Status::Ok
        );
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Idle
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/diagnosticsdemo",
                "q=sent",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Idle
        );
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_diagnostics_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore16-diag-mutate");
        let port = 17531;
        let local = Some("http://127.0.0.1:17531");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/diagnosticsdemo",
                "q=sent",
                evil,
                port
            ),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/diagnosticsdemo",
                "q=sent",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Sent
        );
        session.command("diagnosticsdemo", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/diagnosticsdemo",
                "q=copied",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Copied
        );
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_diagnostics_send_is_fiction() {
        let (mut session, directory) = panel("explore16-diag-send");
        let port = 17532;
        let local = Some("http://127.0.0.1:17532");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/diagnosticsdemo",
                "q=sent",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Sent
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        let sent = session.html();
        assert!(sent.contains("does not upload"));
        assert!(sent.contains("Owner diagnostics (sample)"));
        assert!(!sent.contains("uploaded"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn move_post_only() {
        let (mut session, directory) = panel("explore16-move-post");
        let port = 17533;
        let local = Some("http://127.0.0.1:17533");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/move", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().move_demo, MoveDemo::Request);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>move"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().move_demo, MoveDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains("Move &amp; stop"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=go", local, port),
            html::Status::Redirect
        );
        assert_ne!(session.view().happening, "Recording");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().move_demo, MoveDemo::Moved);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn move_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore16-move-cancel");
        let port = 17534;
        let local = Some("http://127.0.0.1:17534");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().move_demo, MoveDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Move<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/move", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().move_demo, MoveDemo::Moved);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn move_preserves_enroll_and_path() {
        let (mut session, directory) = panel("explore16-move-enroll");
        let port = 17535;
        let local = Some("http://127.0.0.1:17535");
        session.command("enroll", "").unwrap();
        let path = session.view().journal_path.to_string();
        assert!(!path.is_empty());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/move", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().move_demo, MoveDemo::Moved);
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        let moved = session.html();
        assert!(moved.contains(&path));
        assert!(moved.contains("enroll stays") || moved.contains("Enroll stays"));
        assert!(!moved.contains("Forget forever"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore16_cannot_stop_recording() {
        let (mut session, directory) = panel("explore16-get-stop");
        let port = 17536;
        let local = Some("http://127.0.0.1:17536");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/locked", "/sourcegone", "/diagnosticsdemo", "/move"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(session.view().move_demo, MoveDemo::Request, "{route}");
                assert_eq!(session.view().locked_demo, LockedDemo::Offer, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(
            session.view().diagnostics_report_demo,
            DiagnosticsReportDemo::Idle
        );
        assert_eq!(session.view().move_demo, MoveDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore17_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore17-plates");
        let port = 17540;
        let local = Some("http://127.0.0.1:17540");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "", local, port),
            html::Status::Redirect
        );
        let timezone = session.html();
        assert!(timezone.contains("id=surface>timezone"));
        assert!(timezone.contains("id=title>Timezone changed"));
        assert!(timezone.contains("id=badge>Idle"));
        assert!(timezone.contains("System timezone changed"));
        assert!(timezone.contains("Timestamps may look off"));
        assert!(timezone.contains("restart fatfish"));
        assert!(!timezone.contains("restart Owner"));
        let timezone_actions = &timezone[..timezone.find("<details class=demo>").unwrap()];
        assert!(timezone_actions.contains(">Acknowledge<"));
        assert!(!timezone_actions.contains(">Pause<"));
        assert!(!timezone_actions.contains(">Stop<"));
        assert!(!timezone_actions.contains("Keep capturing"));
        assert!(!timezone.contains("id=badge>Demo"));
        assert!(!permission_line(&timezone).contains("paused"));
        assert!(!permission_line(&timezone).contains("restored"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/exportfailed", "", local, port),
            html::Status::Redirect
        );
        let failed = session.html();
        assert!(failed.contains("id=surface>exportfailed"));
        assert!(failed.contains("id=title>Export failed"));
        assert!(failed.contains("id=badge>Demo"));
        assert!(failed.contains("Retry is presentation only"));
        assert!(failed.contains("nothing is written"));
        let failed_actions = &failed[..failed.find("<details class=demo>").unwrap()];
        assert!(failed_actions.contains(">Dismiss<"));
        assert!(failed_actions.contains(">Retry<"));
        assert_eq!(failed_actions.matches("class=primary").count(), 1);
        assert!(!failed_actions.contains(">Pause<"));
        assert!(!failed_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/clipboard", "", local, port),
            html::Status::Redirect
        );
        let clip = session.html();
        assert!(clip.contains("id=surface>clipboard"));
        assert!(clip.contains("id=title>Clipboard blocked"));
        assert!(clip.contains("id=badge>Demo"));
        assert!(clip.contains("clipboard access looks blocked"));
        assert!(clip.contains("navigation fiction only"));
        let clip_actions = &clip[..clip.find("<details class=demo>").unwrap()];
        assert!(clip_actions.contains(">Dismiss<"));
        assert!(clip_actions.contains("Open settings"));
        assert!(clip_actions.contains("action=\"/settings\""));
        assert_eq!(clip_actions.matches("class=primary").count(), 1);
        assert!(!clip_actions.contains(">Pause<"));
        assert!(!clip_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "", local, port),
            html::Status::Redirect
        );
        let reset = session.html();
        assert!(reset.contains("id=surface>resetsettings"));
        assert!(reset.contains("id=title>Reset settings"));
        assert!(reset.contains("id=badge>Request"));
        assert!(reset.contains("Local settings only"));
        assert!(reset.contains("journal and enroll stay"));
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        let reset_actions = &reset[..reset.find("<details class=demo>").unwrap()];
        assert!(reset_actions.contains(">Reset<"));
        assert!(reset_actions.contains(">Cancel<"));
        assert!(!reset_actions.contains("Reset &amp; stop"));
        assert!(!reset_actions.contains(">Pause<"));
        assert!(!reset_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("exportfailed", "").unwrap();
        let failed_live = session.html();
        assert!(failed_live.contains("id=surface>session"));
        assert!(failed_live.contains("<form method=post action=\"/pause\">"));
        assert!(failed_live.contains("<form method=post action=\"/stop\">"));

        session.command("clipboard", "").unwrap();
        let clip_live = session.html();
        assert!(clip_live.contains("id=surface>session"));
        assert!(clip_live.contains("<form method=post action=\"/pause\">"));
        assert!(clip_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn timezone_keeps_pause_stop() {
        let (mut session, directory) = panel("explore17-timezone");
        let port = 17541;
        let local = Some("http://127.0.0.1:17541");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>timezone"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("System timezone changed mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn timezone_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore17-timezone-keep");
        let port = 17542;
        let local = Some("http://127.0.0.1:17542");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/timezone", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().timezone_demo, TimezoneDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().timezone_demo, TimezoneDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn timezone_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore17-timezone-kept-live");
        let port = 17553;
        let local = Some("http://127.0.0.1:17553");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().timezone_demo, TimezoneDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().timezone_demo, TimezoneDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn timezone_copy_is_truthful() {
        let (mut session, directory) = panel("explore17-timezone-copy");
        let port = 17543;
        let local = Some("http://127.0.0.1:17543");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/timezone", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().timezone_demo, TimezoneDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/timezone", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().timezone_demo, TimezoneDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_export_failed_cannot_mask_recording() {
        let (mut session, directory) = panel("explore17-export-mask");
        let port = 17544;
        let local = Some("http://127.0.0.1:17544");
        session.command("exportfailed", "").unwrap();
        assert_eq!(session.view().export_failed_demo, ExportFailedDemo::Idle);
        assert_eq!(session.view().glance, Glance::ExportFailed);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("exportfailed", "retry").unwrap();
        assert_eq!(session.view().export_failed_demo, ExportFailedDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>exportfailed"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/exportfailed", "q=retry", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().export_failed_demo, ExportFailedDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/exportfailed",
                "q=retry",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().export_failed_demo, ExportFailedDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_export_failed_retry_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore17-export-mutate");
        let port = 17545;
        let local = Some("http://127.0.0.1:17545");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/exportfailed", "q=retry", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().export_demo, ExportDemo::Ready);
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/exportfailed",
                "q=retry",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().export_failed_demo, ExportFailedDemo::Retried);
        assert_eq!(session.view().export_demo, ExportDemo::Ready);
        let retried = session.html();
        assert!(retried.contains("does not write files"));
        assert!(retried.contains("does not") && retried.contains("change capture"));
        let retried_actions = &retried[..retried.find("<details class=demo>").unwrap()];
        assert!(retried_actions.contains(">Done<"));
        assert!(!retried_actions.contains(">Retry<"));
        assert_eq!(retried_actions.matches("class=primary").count(), 1);
        session.command("exportfailed", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/exportfailed",
                "q=retry",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().export_failed_demo, ExportFailedDemo::Retried);
        assert_eq!(session.view().export_demo, ExportDemo::Ready);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_clipboard_cannot_mask_recording() {
        let (mut session, directory) = panel("explore17-clip-mask");
        let port = 17546;
        let local = Some("http://127.0.0.1:17546");
        session.command("clipboard", "").unwrap();
        assert_eq!(session.view().clipboard_demo, ClipboardDemo::Idle);
        assert_eq!(session.view().glance, Glance::Clipboard);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("clipboard", "opened").unwrap();
        assert_eq!(session.view().clipboard_demo, ClipboardDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>clipboard"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/clipboard", "q=opened", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().clipboard_demo, ClipboardDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clipboard", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clipboard_demo, ClipboardDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn clipboard_open_settings_is_navigation() {
        let (mut session, directory) = panel("explore17-clip-nav");
        let port = 17547;
        let local = Some("http://127.0.0.1:17547");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clipboard", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Settings);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.html().contains("granted"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_clipboard_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore17-clip-mutate");
        let port = 17548;
        let local = Some("http://127.0.0.1:17548");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clipboard", "q=opened", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clipboard", "q=opened", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().clipboard_demo, ClipboardDemo::Opened);
        let opened = session.html();
        assert!(opened.contains("does not grant clipboard or paste"));
        session.command("clipboard", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clipboard", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().clipboard_demo, ClipboardDemo::Opened);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn reset_settings_post_only() {
        let (mut session, directory) = panel("explore17-reset-post");
        let port = 17549;
        let local = Some("http://127.0.0.1:17549");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/resetsettings", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(
                session.view().reset_settings_demo,
                ResetSettingsDemo::Request
            );
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>resetsettings"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Confirm
        );
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains("Reset &amp; stop"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=go", local, port),
            html::Status::Redirect
        );
        assert_ne!(session.view().happening, "Recording");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().reset_settings_demo, ResetSettingsDemo::Reset);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn reset_settings_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore17-reset-cancel");
        let port = 17550;
        let local = Some("http://127.0.0.1:17550");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Confirm
        );
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("fatfish preferences"));
        assert!(!confirm.contains("Owner preferences"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Reset<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/resetsettings", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().reset_settings_demo, ResetSettingsDemo::Reset);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn reset_settings_preserves_journal_and_enroll() {
        let (mut session, directory) = panel("explore17-reset-enroll");
        let port = 17551;
        let local = Some("http://127.0.0.1:17551");
        session.command("enroll", "").unwrap();
        session.command("settings", "launch").unwrap();
        session.command("settings", "nokeep").unwrap();
        session.command("login", "on").unwrap();
        session.command("quiet", "off").unwrap();
        session.command("notify", "alerts").unwrap();
        session.command("rename", "Desk Mac").unwrap();
        session.command("rename", "go").unwrap();
        assert!(session.view().settings_launch);
        assert!(!session.view().settings_keep);
        assert!(session.view().login_on);
        assert!(!session.view().quiet_on);
        assert_eq!(session.view().notify_demo, NotifyDemo::Alerts);
        assert_eq!(session.view().device_name, "Desk Mac");
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resetsettings", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().reset_settings_demo, ResetSettingsDemo::Reset);
        assert!(!session.view().settings_launch);
        assert!(session.view().settings_keep);
        assert!(!session.view().login_on);
        assert!(session.view().quiet_on);
        assert_eq!(session.view().notify_demo, NotifyDemo::Quiet);
        assert_eq!(session.view().device_name, "Studio NUC");
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let reset = session.html();
        assert!(reset.contains(">Enroll<"));
        assert!(reset.contains("Stays"));
        assert!(reset.contains("defaults"));
        assert!(!reset.contains("Forget forever"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn reset_settings_form_body_ask() {
        let (mut session, directory) = panel("explore17-reset-body");
        let port = 17552;
        let local = Some("http://127.0.0.1:17552");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /resetsettings HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17552\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Confirm
        );
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore17_cannot_stop_recording() {
        let (mut session, directory) = panel("explore17-get-stop");
        let port = 17553;
        let local = Some("http://127.0.0.1:17553");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/timezone", "/exportfailed", "/clipboard", "/resetsettings"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().reset_settings_demo,
                    ResetSettingsDemo::Request,
                    "{route}"
                );
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().timezone_demo, TimezoneDemo::Idle);
        assert_eq!(session.view().export_failed_demo, ExportFailedDemo::Idle);
        assert_eq!(session.view().clipboard_demo, ClipboardDemo::Idle);
        assert_eq!(
            session.view().reset_settings_demo,
            ResetSettingsDemo::Request
        );
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore18_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore18-plates");
        let port = 17560;
        let local = Some("http://127.0.0.1:17560");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "", local, port),
            html::Status::Redirect
        );
        let language = session.html();
        assert!(language.contains("id=surface>language"));
        assert!(language.contains("id=title>Language changed"));
        assert!(language.contains("id=badge>Idle"));
        assert!(language.contains("System UI language changed"));
        assert!(language.contains("Labels may look off"));
        assert!(language.contains("restart fatfish"));
        assert!(!language.contains("id=badge>Demo"));
        assert!(!permission_line(&language).contains("paused"));
        assert!(!permission_line(&language).contains("restored"));
        let language_actions = &language[..language.find("<details class=demo>").unwrap()];
        assert!(language_actions.contains(">Acknowledge<"));
        assert!(!language_actions.contains(">Pause<"));
        assert!(!language_actions.contains(">Stop<"));
        assert!(!language_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/metered", "", local, port),
            html::Status::Redirect
        );
        let metered = session.html();
        assert!(metered.contains("id=surface>metered"));
        assert!(metered.contains("id=title>Metered network"));
        assert!(metered.contains("id=badge>Demo"));
        assert!(metered.contains("metered or data-saver"));
        assert!(metered.contains("presentation only"));
        assert!(metered.contains("nothing is written"));
        let metered_actions = &metered[..metered.find("<details class=demo>").unwrap()];
        assert!(metered_actions.contains(">Dismiss<"));
        assert!(metered_actions.contains("Use anyway"));
        assert_eq!(metered_actions.matches("class=primary").count(), 1);
        assert!(!metered_actions.contains(">Pause<"));
        assert!(!metered_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/devicebusy", "", local, port),
            html::Status::Redirect
        );
        let busy = session.html();
        assert!(busy.contains("id=surface>devicebusy"));
        assert!(busy.contains("id=title>Capture device busy"));
        assert!(busy.contains("id=badge>Demo"));
        assert!(busy.contains("screen or capture device"));
        assert!(busy.contains("navigation fiction only"));
        let busy_actions = &busy[..busy.find("<details class=demo>").unwrap()];
        assert!(busy_actions.contains(">Dismiss<"));
        assert!(busy_actions.contains("Open apps"));
        assert!(busy_actions.contains("action=\"/sources\""));
        assert_eq!(busy_actions.matches("class=primary").count(), 1);
        assert!(!busy_actions.contains(">Pause<"));
        assert!(!busy_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "", local, port),
            html::Status::Redirect
        );
        let clear = session.html();
        assert!(clear.contains("id=surface>clearrecent"));
        assert!(clear.contains("id=title>Clear recent"));
        assert!(clear.contains("id=badge>Request"));
        assert!(clear.contains("List only"));
        assert!(clear.contains("journal and enroll stay"));
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        let clear_actions = &clear[..clear.find("<details class=demo>").unwrap()];
        assert!(clear_actions.contains(">Clear<"));
        assert!(clear_actions.contains(">Cancel<"));
        assert!(!clear_actions.contains("Clear &amp; stop"));
        assert!(!clear_actions.contains(">Pause<"));
        assert!(!clear_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("metered", "").unwrap();
        let metered_live = session.html();
        assert!(metered_live.contains("id=surface>session"));
        assert!(metered_live.contains("<form method=post action=\"/pause\">"));
        assert!(metered_live.contains("<form method=post action=\"/stop\">"));

        session.command("devicebusy", "").unwrap();
        let busy_live = session.html();
        assert!(busy_live.contains("id=surface>session"));
        assert!(busy_live.contains("<form method=post action=\"/pause\">"));
        assert!(busy_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn language_keeps_pause_stop() {
        let (mut session, directory) = panel("explore18-language");
        let port = 17561;
        let local = Some("http://127.0.0.1:17561");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>language"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("System UI language changed mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn language_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore18-language-keep");
        let port = 17562;
        let local = Some("http://127.0.0.1:17562");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/language", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().language_demo, LanguageDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().language_demo, LanguageDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn language_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore18-language-kept-live");
        let port = 17563;
        let local = Some("http://127.0.0.1:17563");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().language_demo, LanguageDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().language_demo, LanguageDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn language_copy_is_truthful() {
        let (mut session, directory) = panel("explore18-language-copy");
        let port = 17564;
        let local = Some("http://127.0.0.1:17564");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/language", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().language_demo, LanguageDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/language", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().language_demo, LanguageDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_metered_cannot_mask_recording() {
        let (mut session, directory) = panel("explore18-metered-mask");
        let port = 17565;
        let local = Some("http://127.0.0.1:17565");
        session.command("metered", "").unwrap();
        assert_eq!(session.view().metered_demo, MeteredDemo::Idle);
        assert_eq!(session.view().glance, Glance::Metered);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("metered", "anyway").unwrap();
        assert_eq!(session.view().metered_demo, MeteredDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>metered"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/metered", "q=anyway", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().metered_demo, MeteredDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/metered", "q=anyway", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().metered_demo, MeteredDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_metered_use_anyway_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore18-metered-mutate");
        let port = 17566;
        let local = Some("http://127.0.0.1:17566");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/metered", "q=anyway", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/metered", "q=anyway", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().metered_demo, MeteredDemo::Anyway);
        let anyway = session.html();
        assert!(anyway.contains("does not write a network policy"));
        assert!(anyway.contains("does not") && anyway.contains("change capture"));
        let anyway_actions = &anyway[..anyway.find("<details class=demo>").unwrap()];
        assert!(anyway_actions.contains(">Done<"));
        assert!(!anyway_actions.contains("Use anyway"));
        assert_eq!(anyway_actions.matches("class=primary").count(), 1);
        session.command("metered", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/metered", "q=anyway", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().metered_demo, MeteredDemo::Anyway);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_device_busy_cannot_mask_recording() {
        let (mut session, directory) = panel("explore18-busy-mask");
        let port = 17567;
        let local = Some("http://127.0.0.1:17567");
        session.command("devicebusy", "").unwrap();
        assert_eq!(session.view().device_busy_demo, DeviceBusyDemo::Idle);
        assert_eq!(session.view().glance, Glance::DeviceBusy);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("devicebusy", "opened").unwrap();
        assert_eq!(session.view().device_busy_demo, DeviceBusyDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>devicebusy"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/devicebusy", "q=opened", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().device_busy_demo, DeviceBusyDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/devicebusy", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().device_busy_demo, DeviceBusyDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn device_busy_open_apps_is_navigation() {
        let (mut session, directory) = panel("explore18-busy-nav");
        let port = 17568;
        let local = Some("http://127.0.0.1:17568");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/devicebusy", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sources", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Sources);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_device_busy_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore18-busy-mutate");
        let port = 17569;
        let local = Some("http://127.0.0.1:17569");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/devicebusy", "q=opened", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/devicebusy", "q=opened", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().device_busy_demo, DeviceBusyDemo::Opened);
        let opened = session.html();
        assert!(opened.contains("does not steal the screen or capture device"));
        session.command("devicebusy", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/devicebusy", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().device_busy_demo, DeviceBusyDemo::Opened);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn clear_recent_post_only() {
        let (mut session, directory) = panel("explore18-clear-post");
        let port = 17570;
        let local = Some("http://127.0.0.1:17570");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/clearrecent", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
            assert!(!session.view().recent_cleared);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>clearrecent"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains("Clear &amp; stop"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=go", local, port),
            html::Status::Redirect
        );
        assert_ne!(session.view().happening, "Recording");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Cleared);
        assert!(session.view().recent_cleared);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn clear_recent_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore18-clear-cancel");
        let port = 17571;
        let local = Some("http://127.0.0.1:17571");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("recent sessions list"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Clear<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        assert!(!session.view().recent_cleared);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/clearrecent", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Cleared);
        assert!(session.view().recent_cleared);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn clear_recent_preserves_journal_and_enroll() {
        let (mut session, directory) = panel("explore18-clear-enroll");
        let port = 17572;
        let local = Some("http://127.0.0.1:17572");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/clearrecent", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Cleared);
        assert!(session.view().recent_cleared);
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let cleared = session.html();
        assert!(cleared.contains("Recent list"));
        assert!(cleared.contains("Cleared"));
        assert!(cleared.contains("Journal"));
        assert!(cleared.contains("Stays"));
        assert!(cleared.contains("Enroll"));
        assert!(!cleared.contains("Forget forever"));
        assert!(!cleared.contains("wiped"));
        session.command("home", "").unwrap();
        session.command("context", "").unwrap();
        let context = session.html();
        assert!(context.contains("id=journal-rows") || context.contains(CANARY));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn clear_recent_form_body_ask() {
        let (mut session, directory) = panel("explore18-clear-body");
        let port = 17573;
        let local = Some("http://127.0.0.1:17573");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /clearrecent HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17573\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore18_cannot_stop_recording() {
        let (mut session, directory) = panel("explore18-get-stop");
        let port = 17574;
        let local = Some("http://127.0.0.1:17574");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/language", "/metered", "/devicebusy", "/clearrecent"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().clear_recent_demo,
                    ClearRecentDemo::Request,
                    "{route}"
                );
                assert!(!session.view().recent_cleared, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().language_demo, LanguageDemo::Idle);
        assert_eq!(session.view().metered_demo, MeteredDemo::Idle);
        assert_eq!(session.view().device_busy_demo, DeviceBusyDemo::Idle);
        assert_eq!(session.view().clear_recent_demo, ClearRecentDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore19_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore19-plates");
        let port = 17580;
        let local = Some("http://127.0.0.1:17580");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "", local, port),
            html::Status::Redirect
        );
        let appearance = session.html();
        assert!(appearance.contains("id=surface>appearance"));
        assert!(appearance.contains("id=title>Appearance changed"));
        assert!(appearance.contains("id=badge>Idle"));
        assert!(appearance.contains("System light or dark appearance changed"));
        assert!(appearance.contains("Chrome may look off"));
        assert!(appearance.contains("restart fatfish"));
        assert!(!appearance.contains("id=badge>Demo"));
        assert!(!permission_line(&appearance).contains("paused"));
        assert!(!permission_line(&appearance).contains("restored"));
        let appearance_actions = &appearance[..appearance.find("<details class=demo>").unwrap()];
        assert!(appearance_actions.contains(">Acknowledge<"));
        assert!(!appearance_actions.contains(">Pause<"));
        assert!(!appearance_actions.contains(">Stop<"));
        assert!(!appearance_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/vpn", "", local, port),
            html::Status::Redirect
        );
        let vpn = session.html();
        assert!(vpn.contains("id=surface>vpn"));
        assert!(vpn.contains("id=title>VPN connected"));
        assert!(vpn.contains("id=badge>Demo"));
        assert!(vpn.contains("VPN or private network"));
        assert!(vpn.contains("fiction only"));
        assert!(vpn.contains("nothing is written"));
        let vpn_actions = &vpn[..vpn.find("<details class=demo>").unwrap()];
        assert!(vpn_actions.contains(">Dismiss<"));
        assert!(vpn_actions.contains("Learn more"));
        assert!(vpn_actions.contains("action=\"/vpn?q=more\""));
        assert!(!vpn_actions.contains("action=\"/help\""));
        assert_eq!(vpn_actions.matches("class=primary").count(), 1);
        assert!(!vpn_actions.contains(">Pause<"));
        assert!(!vpn_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/focusassist", "", local, port),
            html::Status::Redirect
        );
        let focus = session.html();
        assert!(focus.contains("id=surface>focusassist"));
        assert!(focus.contains("id=title>Focus assist"));
        assert!(focus.contains("id=badge>Demo"));
        assert!(focus.contains("Focus or quiet mode"));
        assert!(focus.contains("navigation fiction only"));
        let focus_actions = &focus[..focus.find("<details class=demo>").unwrap()];
        assert!(focus_actions.contains(">Dismiss<"));
        assert!(focus_actions.contains("Open settings"));
        assert!(focus_actions.contains("action=\"/settings\""));
        assert_eq!(focus_actions.matches("class=primary").count(), 1);
        assert!(!focus_actions.contains(">Pause<"));
        assert!(!focus_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "", local, port),
            html::Status::Redirect
        );
        let forget = session.html();
        assert!(forget.contains("id=surface>forgetdevice"));
        assert!(forget.contains("id=title>Forget device"));
        assert!(forget.contains("id=badge>Request"));
        assert!(forget.contains("Owner list"));
        assert!(forget.contains("journal and enroll stay"));
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        let forget_actions = &forget[..forget.find("<details class=demo>").unwrap()];
        assert!(forget_actions.contains(">Forget<"));
        assert!(forget_actions.contains(">Cancel<"));
        assert!(!forget_actions.contains("Forget &amp; stop"));
        assert!(!forget_actions.contains(">Pause<"));
        assert!(!forget_actions.contains(">Stop<"));
        assert!(!forget_actions.contains("Wipe"));
        assert!(!forget_actions.contains("Unenroll"));
        assert!(!forget_actions.contains("Sign out"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("vpn", "").unwrap();
        let vpn_live = session.html();
        assert!(vpn_live.contains("id=surface>session"));
        assert!(vpn_live.contains("<form method=post action=\"/pause\">"));
        assert!(vpn_live.contains("<form method=post action=\"/stop\">"));

        session.command("focusassist", "").unwrap();
        let focus_live = session.html();
        assert!(focus_live.contains("id=surface>session"));
        assert!(focus_live.contains("<form method=post action=\"/pause\">"));
        assert!(focus_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn appearance_keeps_pause_stop() {
        let (mut session, directory) = panel("explore19-appearance");
        let port = 17581;
        let local = Some("http://127.0.0.1:17581");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>appearance"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("System appearance changed mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn appearance_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore19-appearance-keep");
        let port = 17582;
        let local = Some("http://127.0.0.1:17582");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/appearance", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().appearance_demo, AppearanceDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().appearance_demo, AppearanceDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn appearance_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore19-appearance-kept-live");
        let port = 17583;
        let local = Some("http://127.0.0.1:17583");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().appearance_demo, AppearanceDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().appearance_demo, AppearanceDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn appearance_copy_is_truthful() {
        let (mut session, directory) = panel("explore19-appearance-copy");
        let port = 17584;
        let local = Some("http://127.0.0.1:17584");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/appearance", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().appearance_demo, AppearanceDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/appearance", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().appearance_demo, AppearanceDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_vpn_cannot_mask_recording() {
        let (mut session, directory) = panel("explore19-vpn-mask");
        let port = 17585;
        let local = Some("http://127.0.0.1:17585");
        session.command("vpn", "").unwrap();
        assert_eq!(session.view().vpn_demo, VpnDemo::Idle);
        assert_eq!(session.view().glance, Glance::Vpn);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("vpn", "more").unwrap();
        assert_eq!(session.view().vpn_demo, VpnDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>vpn"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/vpn", "q=more", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().vpn_demo, VpnDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/vpn", "q=more", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().vpn_demo, VpnDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_vpn_learn_more_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore19-vpn-mutate");
        let port = 17586;
        let local = Some("http://127.0.0.1:17586");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/vpn", "q=more", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/vpn", "q=more", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().vpn_demo, VpnDemo::More);
        let more = session.html();
        assert!(more.contains("does not open real docs"));
        assert!(more.contains("does not") && more.contains("change capture"));
        let more_actions = &more[..more.find("<details class=demo>").unwrap()];
        assert!(more_actions.contains(">Done<"));
        assert!(!more_actions.contains("Learn more"));
        assert!(!more_actions.contains("action=\"/help\""));
        assert_eq!(more_actions.matches("class=primary").count(), 1);
        session.command("vpn", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/vpn", "q=more", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().vpn_demo, VpnDemo::More);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_focus_assist_cannot_mask_recording() {
        let (mut session, directory) = panel("explore19-focus-mask");
        let port = 17587;
        let local = Some("http://127.0.0.1:17587");
        session.command("focusassist", "").unwrap();
        assert_eq!(session.view().focus_assist_demo, FocusAssistDemo::Idle);
        assert_eq!(session.view().glance, Glance::FocusAssist);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("focusassist", "opened").unwrap();
        assert_eq!(session.view().focus_assist_demo, FocusAssistDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>focusassist"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/focusassist", "q=opened", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().focus_assist_demo, FocusAssistDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/focusassist",
                "q=opened",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().focus_assist_demo, FocusAssistDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn focus_assist_open_settings_is_navigation() {
        let (mut session, directory) = panel("explore19-focus-nav");
        let port = 17588;
        let local = Some("http://127.0.0.1:17588");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/focusassist", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Settings);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_focus_assist_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore19-focus-mutate");
        let port = 17589;
        let local = Some("http://127.0.0.1:17589");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/focusassist", "q=opened", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/focusassist",
                "q=opened",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().focus_assist_demo, FocusAssistDemo::Opened);
        let opened = session.html();
        assert!(opened.contains("does not write a focus or quiet-mode policy"));
        session.command("focusassist", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/focusassist",
                "q=opened",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().focus_assist_demo, FocusAssistDemo::Opened);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn forget_device_post_only() {
        let (mut session, directory) = panel("explore19-forget-post");
        let port = 17590;
        let local = Some("http://127.0.0.1:17590");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/forgetdevice", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
            assert!(!session.view().device_forgotten);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>forgetdevice"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains("Forget &amp; stop"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=go", local, port),
            html::Status::Redirect
        );
        assert_ne!(session.view().happening, "Recording");
        assert!(session.view().stop_completed);
        assert_eq!(
            session.view().forget_device_demo,
            ForgetDeviceDemo::Forgotten
        );
        assert!(session.view().device_forgotten);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn forget_device_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore19-forget-cancel");
        let port = 17591;
        let local = Some("http://127.0.0.1:17591");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("Owner list"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Forget<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        assert!(!session.view().device_forgotten);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/forgetdevice", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().forget_device_demo,
            ForgetDeviceDemo::Forgotten
        );
        assert!(session.view().device_forgotten);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn forget_device_preserves_journal_and_enroll() {
        let (mut session, directory) = panel("explore19-forget-enroll");
        let port = 17592;
        let local = Some("http://127.0.0.1:17592");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/forgetdevice", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().forget_device_demo,
            ForgetDeviceDemo::Forgotten
        );
        assert!(session.view().device_forgotten);
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let forgotten = session.html();
        assert!(forgotten.contains("Device list"));
        assert!(forgotten.contains("Forgotten"));
        assert!(forgotten.contains("Journal"));
        assert!(forgotten.contains("Stays"));
        assert!(forgotten.contains("Enroll"));
        assert!(!forgotten.contains("Forget forever"));
        assert!(!forgotten.contains("wiped"));
        assert!(!forgotten.contains("Wipe local data"));
        assert!(!forgotten.contains("Unenroll Notes"));
        assert!(!forgotten.contains("Sign out"));
        session.command("home", "").unwrap();
        session.command("context", "").unwrap();
        let context = session.html();
        assert!(context.contains("id=journal-rows") || context.contains(CANARY));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn forget_device_form_body_ask() {
        let (mut session, directory) = panel("explore19-forget-body");
        let port = 17593;
        let local = Some("http://127.0.0.1:17593");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /forgetdevice HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17593\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore19_cannot_stop_recording() {
        let (mut session, directory) = panel("explore19-get-stop");
        let port = 17594;
        let local = Some("http://127.0.0.1:17594");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/appearance", "/vpn", "/focusassist", "/forgetdevice"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().forget_device_demo,
                    ForgetDeviceDemo::Request,
                    "{route}"
                );
                assert!(!session.view().device_forgotten, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().appearance_demo, AppearanceDemo::Idle);
        assert_eq!(session.view().vpn_demo, VpnDemo::Idle);
        assert_eq!(session.view().focus_assist_demo, FocusAssistDemo::Idle);
        assert_eq!(session.view().forget_device_demo, ForgetDeviceDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore20_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore20-plates");
        let port = 17600;
        let local = Some("http://127.0.0.1:17600");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "", local, port),
            html::Status::Redirect
        );
        let locale = session.html();
        assert!(locale.contains("id=surface>locale"));
        assert!(locale.contains("id=title>Locale changed"));
        assert!(locale.contains("id=badge>Idle"));
        assert!(locale.contains("System locale or region format changed"));
        assert!(locale.contains("Dates and numbers may look off"));
        assert!(locale.contains("restart fatfish"));
        assert!(!locale.contains("id=badge>Demo"));
        assert!(!permission_line(&locale).contains("paused"));
        assert!(!permission_line(&locale).contains("restored"));
        let locale_actions = &locale[..locale.find("<details class=demo>").unwrap()];
        assert!(locale_actions.contains(">Acknowledge<"));
        assert!(!locale_actions.contains(">Pause<"));
        assert!(!locale_actions.contains(">Stop<"));
        assert!(!locale_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/lowmemory", "", local, port),
            html::Status::Redirect
        );
        let memory = session.html();
        assert!(memory.contains("id=surface>lowmemory"));
        assert!(memory.contains("id=title>Low memory"));
        assert!(memory.contains("id=badge>Demo"));
        assert!(memory.contains("Memory pressure"));
        assert!(memory.contains("fiction only"));
        assert!(memory.contains("nothing is reclaimed"));
        let memory_actions = &memory[..memory.find("<details class=demo>").unwrap()];
        assert!(memory_actions.contains(">Dismiss<"));
        assert!(memory_actions.contains("Free memory"));
        assert!(memory_actions.contains("action=\"/lowmemory?q=free\""));
        assert_eq!(memory_actions.matches("class=primary").count(), 1);
        assert!(!memory_actions.contains(">Pause<"));
        assert!(!memory_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/screensharing", "", local, port),
            html::Status::Redirect
        );
        let share = session.html();
        assert!(share.contains("id=surface>screensharing"));
        assert!(share.contains("id=title>Screen sharing"));
        assert!(share.contains("id=badge>Demo"));
        assert!(share.contains("screen-sharing") || share.contains("remote desktop"));
        assert!(share.contains("navigation fiction only"));
        let share_actions = &share[..share.find("<details class=demo>").unwrap()];
        assert!(share_actions.contains(">Dismiss<"));
        assert!(share_actions.contains("Open apps"));
        assert!(share_actions.contains("action=\"/sources\""));
        assert_eq!(share_actions.matches("class=primary").count(), 1);
        assert!(!share_actions.contains(">Pause<"));
        assert!(!share_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "", local, port),
            html::Status::Redirect
        );
        let remove = session.html();
        assert!(remove.contains("id=surface>removeenroll"));
        assert!(remove.contains("id=title>Remove enroll"));
        assert!(remove.contains("id=badge>Request"));
        assert!(remove.contains("Owner list"));
        assert!(remove.contains("That enroll entry only"));
        assert!(remove.contains("other sources stay"));
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        let remove_actions = &remove[..remove.find("<details class=demo>").unwrap()];
        assert!(remove_actions.contains(">Remove<"));
        assert!(remove_actions.contains(">Cancel<"));
        assert!(!remove_actions.contains("Remove &amp; stop"));
        assert!(!remove_actions.contains(">Pause<"));
        assert!(!remove_actions.contains(">Stop<"));
        assert!(!remove_actions.contains("Wipe"));
        assert!(!remove_actions.contains("Unenroll"));
        assert!(!remove_actions.contains("Forget device"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("lowmemory", "").unwrap();
        let memory_live = session.html();
        assert!(memory_live.contains("id=surface>session"));
        assert!(memory_live.contains("<form method=post action=\"/pause\">"));
        assert!(memory_live.contains("<form method=post action=\"/stop\">"));

        session.command("screensharing", "").unwrap();
        let share_live = session.html();
        assert!(share_live.contains("id=surface>session"));
        assert!(share_live.contains("<form method=post action=\"/pause\">"));
        assert!(share_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locale_keeps_pause_stop() {
        let (mut session, directory) = panel("explore20-locale");
        let port = 17601;
        let local = Some("http://127.0.0.1:17601");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>locale"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("System locale or region format changed mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locale_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore20-locale-keep");
        let port = 17602;
        let local = Some("http://127.0.0.1:17602");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/locale", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().locale_demo, LocaleDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().locale_demo, LocaleDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locale_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore20-locale-kept-live");
        let port = 17603;
        let local = Some("http://127.0.0.1:17603");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locale_demo, LocaleDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().locale_demo, LocaleDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn locale_copy_is_truthful() {
        let (mut session, directory) = panel("explore20-locale-copy");
        let port = 17604;
        let local = Some("http://127.0.0.1:17604");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/locale", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().locale_demo, LocaleDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/locale", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().locale_demo, LocaleDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_low_memory_cannot_mask_recording() {
        let (mut session, directory) = panel("explore20-memory-mask");
        let port = 17605;
        let local = Some("http://127.0.0.1:17605");
        session.command("lowmemory", "").unwrap();
        assert_eq!(session.view().low_memory_demo, LowMemoryDemo::Idle);
        assert_eq!(session.view().glance, Glance::LowMemory);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("lowmemory", "free").unwrap();
        assert_eq!(session.view().low_memory_demo, LowMemoryDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>lowmemory"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/lowmemory", "q=free", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().low_memory_demo, LowMemoryDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/lowmemory", "q=free", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().low_memory_demo, LowMemoryDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_low_memory_free_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore20-memory-mutate");
        let port = 17606;
        let local = Some("http://127.0.0.1:17606");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/lowmemory", "q=free", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/lowmemory", "q=free", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().low_memory_demo, LowMemoryDemo::Freed);
        let freed = session.html();
        assert!(freed.contains("does not free memory"));
        assert!(freed.contains("does not") && freed.contains("change capture"));
        let freed_actions = &freed[..freed.find("<details class=demo>").unwrap()];
        assert!(freed_actions.contains(">Done<"));
        assert!(!freed_actions.contains("Free memory"));
        assert_eq!(freed_actions.matches("class=primary").count(), 1);
        session.command("lowmemory", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/lowmemory", "q=free", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().low_memory_demo, LowMemoryDemo::Freed);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_screen_sharing_cannot_mask_recording() {
        let (mut session, directory) = panel("explore20-share-mask");
        let port = 17607;
        let local = Some("http://127.0.0.1:17607");
        session.command("screensharing", "").unwrap();
        assert_eq!(session.view().screen_sharing_demo, ScreenSharingDemo::Idle);
        assert_eq!(session.view().glance, Glance::ScreenSharing);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("screensharing", "opened").unwrap();
        assert_eq!(session.view().screen_sharing_demo, ScreenSharingDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>screensharing"));
        assert_eq!(
            html::dispatch(
                &mut session,
                "GET",
                "/screensharing",
                "q=opened",
                local,
                port
            ),
            html::Status::Ok
        );
        assert_eq!(session.view().screen_sharing_demo, ScreenSharingDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/screensharing",
                "q=opened",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().screen_sharing_demo, ScreenSharingDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn screen_sharing_open_apps_is_navigation() {
        let (mut session, directory) = panel("explore20-share-nav");
        let port = 17608;
        let local = Some("http://127.0.0.1:17608");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/screensharing", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/sources", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Sources);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_screen_sharing_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore20-share-mutate");
        let port = 17609;
        let local = Some("http://127.0.0.1:17609");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/screensharing",
                "q=opened",
                evil,
                port
            ),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/screensharing",
                "q=opened",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(
            session.view().screen_sharing_demo,
            ScreenSharingDemo::Opened
        );
        let opened = session.html();
        assert!(opened.contains("does not start screen share"));
        session.command("screensharing", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/screensharing",
                "q=opened",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(
            session.view().screen_sharing_demo,
            ScreenSharingDemo::Opened
        );
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn remove_enroll_post_only() {
        let (mut session, directory) = panel("explore20-remove-post");
        let port = 17610;
        let local = Some("http://127.0.0.1:17610");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/removeenroll", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
            assert!(!session.view().enroll_removed);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>removeenroll"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains("Remove &amp; stop"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=go", local, port),
            html::Status::Redirect
        );
        assert_ne!(session.view().happening, "Recording");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Removed);
        assert!(session.view().enroll_removed);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn remove_enroll_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore20-remove-cancel");
        let port = 17611;
        let local = Some("http://127.0.0.1:17611");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("Owner list"));
        assert!(
            confirm.contains("Requested ≠ confirmed")
                || confirm.contains("Requested &ne; confirmed")
        );
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Remove<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        assert!(!session.view().enroll_removed);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/removeenroll", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Removed);
        assert!(session.view().enroll_removed);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn remove_enroll_that_entry_only() {
        let (mut session, directory) = panel("explore20-remove-one");
        let port = 17612;
        let local = Some("http://127.0.0.1:17612");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.enroll_bundle("com.other.app").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", "other-canary").unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        assert!(session.source_registered(BUNDLE));
        assert!(session.source_registered("com.other.app"));
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/removeenroll", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Removed);
        assert!(session.view().enroll_removed);
        assert!(session.source_registered(BUNDLE));
        assert!(session.source_registered("com.other.app"));
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(!session.view().device_forgotten);
        assert!(!session.view().revoke_unacked);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        session.command("inspect", "other-canary").unwrap();
        assert!(!session.view().hits.is_empty());
        let removed = session.html();
        assert!(removed.contains("This enroll"));
        assert!(removed.contains("Removed"));
        assert!(removed.contains("Other sources"));
        assert!(removed.contains("Stay"));
        assert!(removed.contains("Journal"));
        assert!(!removed.contains("Wipe local data"));
        assert!(!removed.contains("Unenroll Notes"));
        assert!(!removed.contains("Forget device"));
        assert!(!removed.contains("Forget forever"));
        assert!(!removed.contains("wiped"));
        session.command("home", "").unwrap();
        session.command("context", "").unwrap();
        let context = session.html();
        assert!(context.contains("id=journal-rows") || context.contains(CANARY));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn remove_enroll_form_body_ask() {
        let (mut session, directory) = panel("explore20-remove-body");
        let port = 17613;
        let local = Some("http://127.0.0.1:17613");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /removeenroll HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17613\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore20_cannot_stop_recording() {
        let (mut session, directory) = panel("explore20-get-stop");
        let port = 17614;
        let local = Some("http://127.0.0.1:17614");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/locale", "/lowmemory", "/screensharing", "/removeenroll"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().remove_enroll_demo,
                    RemoveEnrollDemo::Request,
                    "{route}"
                );
                assert!(!session.view().enroll_removed, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().locale_demo, LocaleDemo::Idle);
        assert_eq!(session.view().low_memory_demo, LowMemoryDemo::Idle);
        assert_eq!(session.view().screen_sharing_demo, ScreenSharingDemo::Idle);
        assert_eq!(session.view().remove_enroll_demo, RemoveEnrollDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore21_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore21-plates");
        let port = 17614;
        let local = Some("http://127.0.0.1:17614");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "", local, port),
            html::Status::Redirect
        );
        let scale = session.html();
        assert!(scale.contains("id=surface>scale"));
        assert!(scale.contains("id=title>Scale changed"));
        assert!(scale.contains("id=badge>Idle"));
        assert!(scale.contains("System display scale or DPI changed"));
        assert!(scale.contains("restart fatfish"));
        assert!(!scale.contains("id=badge>Demo"));
        assert!(!permission_line(&scale).contains("paused"));
        assert!(!permission_line(&scale).contains("restored"));
        let scale_actions = &scale[..scale.find("<details class=demo>").unwrap()];
        assert!(scale_actions.contains(">Acknowledge<"));
        assert!(!scale_actions.contains(">Pause<"));
        assert!(!scale_actions.contains(">Stop<"));
        assert!(!scale_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/bluetooth", "", local, port),
            html::Status::Redirect
        );
        let bluetooth = session.html();
        assert!(bluetooth.contains("id=surface>bluetooth"));
        assert!(bluetooth.contains("id=title>Bluetooth audio"));
        assert!(bluetooth.contains("id=badge>Demo"));
        assert!(bluetooth.contains("Bluetooth headset"));
        assert!(bluetooth.contains("fiction only"));
        let bluetooth_actions = &bluetooth[..bluetooth.find("<details class=demo>").unwrap()];
        assert!(bluetooth_actions.contains(">Dismiss<"));
        assert!(bluetooth_actions.contains("Switch device"));
        assert!(bluetooth_actions.contains("action=\"/bluetooth?q=switched\""));
        assert_eq!(bluetooth_actions.matches("class=primary").count(), 1);
        assert!(!bluetooth_actions.contains(">Pause<"));
        assert!(!bluetooth_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/extdisplay", "", local, port),
            html::Status::Redirect
        );
        let ext = session.html();
        assert!(ext.contains("id=surface>extdisplay"));
        assert!(ext.contains("id=title>External display"));
        assert!(ext.contains("id=badge>Demo"));
        assert!(ext.contains("external monitor"));
        assert!(ext.contains("navigation fiction only"));
        assert!(!ext.contains("id=title>Display changed"));
        let ext_actions = &ext[..ext.find("<details class=demo>").unwrap()];
        assert!(ext_actions.contains(">Dismiss<"));
        assert!(ext_actions.contains("Arrange displays"));
        assert!(ext_actions.contains("action=\"/settings\""));
        assert_eq!(ext_actions.matches("class=primary").count(), 1);
        assert!(!ext_actions.contains(">Pause<"));
        assert!(!ext_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "", local, port),
            html::Status::Redirect
        );
        let pause_all = session.html();
        assert!(pause_all.contains("id=surface>pauseall"));
        assert!(pause_all.contains("id=title>Pause all"));
        assert!(pause_all.contains("id=badge>Request"));
        assert!(pause_all.contains("Capture only"));
        assert!(pause_all.contains("enroll and journal stay"));
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        let pause_actions = &pause_all[..pause_all.find("<details class=demo>").unwrap()];
        assert!(pause_actions.contains(">Pause all<"));
        assert!(pause_actions.contains(">Cancel<"));
        assert!(!pause_actions.contains(">Pause<"));
        assert!(!pause_actions.contains(">Stop<"));
        assert!(!pause_actions.contains("Wipe"));
        assert!(!pause_actions.contains("Unenroll"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("bluetooth", "").unwrap();
        let bluetooth_live = session.html();
        assert!(bluetooth_live.contains("id=surface>session"));
        assert!(bluetooth_live.contains("<form method=post action=\"/pause\">"));
        assert!(bluetooth_live.contains("<form method=post action=\"/stop\">"));

        session.command("extdisplay", "").unwrap();
        let ext_live = session.html();
        assert!(ext_live.contains("id=surface>session"));
        assert!(ext_live.contains("<form method=post action=\"/pause\">"));
        assert!(ext_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn scale_keeps_pause_stop() {
        let (mut session, directory) = panel("explore21-scale");
        let port = 17615;
        let local = Some("http://127.0.0.1:17615");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>scale"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("Display scale or DPI changed mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn scale_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore21-scale-keep");
        let port = 17616;
        let local = Some("http://127.0.0.1:17616");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/scale", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().scale_demo, ScaleDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().scale_demo, ScaleDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn scale_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore21-scale-kept-live");
        let port = 17617;
        let local = Some("http://127.0.0.1:17617");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().scale_demo, ScaleDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().scale_demo, ScaleDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn scale_copy_is_truthful() {
        let (mut session, directory) = panel("explore21-scale-copy");
        let port = 17618;
        let local = Some("http://127.0.0.1:17618");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/scale", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().scale_demo, ScaleDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/scale", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().scale_demo, ScaleDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_bluetooth_cannot_mask_recording() {
        let (mut session, directory) = panel("explore21-bt-mask");
        let port = 17619;
        let local = Some("http://127.0.0.1:17619");
        session.command("bluetooth", "").unwrap();
        assert_eq!(session.view().bluetooth_demo, BluetoothDemo::Idle);
        assert_eq!(session.view().glance, Glance::Bluetooth);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("bluetooth", "switched").unwrap();
        assert_eq!(session.view().bluetooth_demo, BluetoothDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>bluetooth"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/bluetooth", "q=switched", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().bluetooth_demo, BluetoothDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/bluetooth",
                "q=switched",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().bluetooth_demo, BluetoothDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_bluetooth_switch_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore21-bt-mutate");
        let port = 17620;
        let local = Some("http://127.0.0.1:17620");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/bluetooth", "q=switched", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/bluetooth",
                "q=switched",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().bluetooth_demo, BluetoothDemo::Switched);
        let switched = session.html();
        assert!(switched.contains("does not change Bluetooth routing"));
        assert!(switched.contains("does not") && switched.contains("capture"));
        let switched_actions = &switched[..switched.find("<details class=demo>").unwrap()];
        assert!(switched_actions.contains(">Done<"));
        assert!(!switched_actions.contains("Switch device"));
        assert_eq!(switched_actions.matches("class=primary").count(), 1);
        session.command("bluetooth", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/bluetooth",
                "q=switched",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().bluetooth_demo, BluetoothDemo::Switched);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_external_display_cannot_mask_recording() {
        let (mut session, directory) = panel("explore21-ext-mask");
        let port = 17621;
        let local = Some("http://127.0.0.1:17621");
        session.command("extdisplay", "").unwrap();
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Idle);
        assert_eq!(session.view().glance, Glance::ExtDisplay);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("extdisplay", "arranged").unwrap();
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>extdisplay"));
        assert_eq!(
            html::dispatch(
                &mut session,
                "GET",
                "/extdisplay",
                "q=arranged",
                local,
                port
            ),
            html::Status::Ok
        );
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/extdisplay",
                "q=arranged",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn external_display_arrange_is_navigation() {
        let (mut session, directory) = panel("explore21-ext-nav");
        let port = 17622;
        let local = Some("http://127.0.0.1:17622");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/extdisplay", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Settings);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        assert_eq!(session.view().display_demo, DisplayDemo::Idle);
        assert!(!session.html().contains("id=surface>display"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_external_display_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore21-ext-mutate");
        let port = 17623;
        let local = Some("http://127.0.0.1:17623");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/extdisplay",
                "q=arranged",
                evil,
                port
            ),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/extdisplay",
                "q=arranged",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Arranged);
        assert_eq!(session.view().display_demo, DisplayDemo::Idle);
        let arranged = session.html();
        assert!(arranged.contains("does not change monitors"));
        session.command("extdisplay", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/extdisplay",
                "q=arranged",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().ext_display_demo, ExtDisplayDemo::Arranged);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn external_display_distinct_from_display_changed() {
        let (mut session, directory) = panel("explore21-ext-distinct");
        let port = 17624;
        let local = Some("http://127.0.0.1:17624");
        session.command("enroll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/extdisplay", "", local, port),
            html::Status::Redirect
        );
        let demo = session.html();
        assert!(demo.contains("id=surface>extdisplay"));
        assert!(demo.contains("id=title>External display"));
        assert!(demo.contains("id=badge>Demo"));
        assert!(!demo.contains("id=surface>display"));
        assert!(!demo.contains("id=title>Display changed"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/display", "", local, port),
            html::Status::Redirect
        );
        let real = session.html();
        assert!(real.contains("id=surface>display"));
        assert!(real.contains("id=title>Display changed"));
        assert!(!real.contains("id=surface>extdisplay"));
        assert!(!real.contains("id=title>External display"));
        assert_eq!(session.view().display_demo, DisplayDemo::Idle);
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Idle);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn pause_all_post_only() {
        let (mut session, directory) = panel("explore21-pauseall-post");
        let port = 17625;
        let local = Some("http://127.0.0.1:17625");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/pauseall", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>pauseall"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert!(shown.contains("Pause all"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains(">Pause all<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Pausing…");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Paused);
        let pausing = session.html();
        assert!(pausing.contains("id=badge>Pausing…"));
        assert!(!pausing.contains("id=badge>Capturing"));
        assert!(!pausing.contains("id=badge>Recording"));
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        let paused = session.html();
        assert!(paused.contains("id=badge>Paused"));
        assert!(!paused.contains("id=badge>Capturing"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn pause_all_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore21-pauseall-cancel");
        let port = 17626;
        let local = Some("http://127.0.0.1:17626");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("enroll is not revoked"));
        assert!(confirm.contains("journal is not wiped"));
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause all<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/pauseall", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Paused);
        assert_eq!(session.view().happening, "Idle");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn pause_all_preserves_enroll_and_journal() {
        let (mut session, directory) = panel("explore21-pauseall-keep");
        let port = 17627;
        let local = Some("http://127.0.0.1:17627");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        assert!(session.source_registered(BUNDLE));
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        session.command("poll", "").unwrap();
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Paused);
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert!(session.source_registered(BUNDLE));
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(!session.view().enroll_removed);
        assert!(!session.view().revoke_unacked);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let paused = session.html();
        assert!(paused.contains("Enroll"));
        assert!(paused.contains("Journal"));
        assert!(paused.contains("Stays"));
        assert!(!paused.contains("Wipe local data"));
        assert!(!paused.contains("Unenroll Notes"));
        assert!(!paused.contains("wiped"));
        assert!(!paused.contains("id=badge>Capturing"));
        session.command("home", "").unwrap();
        session.command("context", "").unwrap();
        let context = session.html();
        assert!(context.contains("id=journal-rows") || context.contains(CANARY));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn pause_all_copy_follows_confirmed_paused() {
        let (mut session, directory) = panel("explore21-pauseall-copy");
        let port = 17628;
        let local = Some("http://127.0.0.1:17628");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Pausing…");
        let pausing = session.html();
        assert!(pausing.contains("id=badge>Pausing…"));
        assert!(pausing.contains("Waiting for ack"));
        assert!(!pausing.contains("id=badge>Capturing"));
        assert!(!pausing.contains("Still writing to this session"));
        assert!(!permission_line(&pausing).contains("Capturing"));
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        let paused = session.html();
        assert!(paused.contains("id=badge>Paused"));
        assert!(paused.contains("are paused"));
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn pause_all_form_body_ask() {
        let (mut session, directory) = panel("explore21-pauseall-body");
        let port = 17629;
        let local = Some("http://127.0.0.1:17629");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /pauseall HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17629\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore21_cannot_stop_or_pause_recording() {
        let (mut session, directory) = panel("explore21-get-stop");
        let port = 17630;
        let local = Some("http://127.0.0.1:17630");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/scale", "/bluetooth", "/extdisplay", "/pauseall"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().pause_all_demo,
                    PauseAllDemo::Request,
                    "{route}"
                );
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().scale_demo, ScaleDemo::Idle);
        assert_eq!(session.view().bluetooth_demo, BluetoothDemo::Idle);
        assert_eq!(session.view().ext_display_demo, ExtDisplayDemo::Idle);
        assert_eq!(session.view().pause_all_demo, PauseAllDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore22_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore22-plates");
        let port = 17631;
        let local = Some("http://127.0.0.1:17631");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "", local, port),
            html::Status::Redirect
        );
        let orientation = session.html();
        assert!(orientation.contains("id=surface>orientation"));
        assert!(orientation.contains("id=title>Orientation changed"));
        assert!(orientation.contains("id=badge>Idle"));
        assert!(orientation.contains("Screen orientation or rotation changed"));
        assert!(orientation.contains("restart fatfish"));
        assert!(!orientation.contains("id=badge>Demo"));
        assert!(!permission_line(&orientation).contains("paused"));
        assert!(!permission_line(&orientation).contains("restored"));
        let orientation_actions = &orientation[..orientation.find("<details class=demo>").unwrap()];
        assert!(orientation_actions.contains(">Acknowledge<"));
        assert!(!orientation_actions.contains(">Pause<"));
        assert!(!orientation_actions.contains(">Stop<"));
        assert!(!orientation_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/printer", "", local, port),
            html::Status::Redirect
        );
        let printer = session.html();
        assert!(printer.contains("id=surface>printer"));
        assert!(printer.contains("id=title>Printer available"));
        assert!(printer.contains("id=badge>Demo"));
        assert!(printer.contains("printer appears discovered"));
        assert!(printer.contains("Demo presentation only"));
        let printer_actions = &printer[..printer.find("<details class=demo>").unwrap()];
        assert!(printer_actions.contains(">Dismiss<"));
        assert!(printer_actions.contains("Print sample"));
        assert!(printer_actions.contains("action=\"/printer?q=printed\""));
        assert_eq!(printer_actions.matches("class=primary").count(), 1);
        assert!(!printer_actions.contains(">Pause<"));
        assert!(!printer_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/hotspot", "", local, port),
            html::Status::Redirect
        );
        let hotspot = session.html();
        assert!(hotspot.contains("id=surface>hotspot"));
        assert!(hotspot.contains("id=title>Hotspot active"));
        assert!(hotspot.contains("id=badge>Demo"));
        assert!(hotspot.contains("hotspot or tether"));
        assert!(hotspot.contains("navigation fiction only"));
        let hotspot_actions = &hotspot[..hotspot.find("<details class=demo>").unwrap()];
        assert!(hotspot_actions.contains(">Dismiss<"));
        assert!(hotspot_actions.contains("Open network"));
        assert!(hotspot_actions.contains("action=\"/settings\""));
        assert_eq!(hotspot_actions.matches("class=primary").count(), 1);
        assert!(!hotspot_actions.contains(">Pause<"));
        assert!(!hotspot_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "", local, port),
            html::Status::Redirect
        );
        let resume_all = session.html();
        assert!(resume_all.contains("id=surface>resumeall"));
        assert!(resume_all.contains("id=title>Resume all"));
        assert!(resume_all.contains("id=badge>Request"));
        assert!(resume_all.contains("Capture only"));
        assert!(resume_all.contains("enroll stays"));
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        let resume_actions = &resume_all[..resume_all.find("<details class=demo>").unwrap()];
        assert!(resume_actions.contains(">Resume all<"));
        assert!(resume_actions.contains(">Cancel<"));
        assert!(!resume_actions.contains(">Pause<"));
        assert!(!resume_actions.contains(">Stop<"));
        let resume_demo = &resume_all[resume_all.find("<details class=demo>").unwrap()..];
        assert!(!resume_demo.contains("/resumeall?q=resume"));
        assert!(!resume_demo.contains("/resumeall?q=again"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("printer", "").unwrap();
        let printer_live = session.html();
        assert!(printer_live.contains("id=surface>session"));
        assert!(printer_live.contains("<form method=post action=\"/pause\">"));
        assert!(printer_live.contains("<form method=post action=\"/stop\">"));

        session.command("hotspot", "").unwrap();
        let hotspot_live = session.html();
        assert!(hotspot_live.contains("id=surface>session"));
        assert!(hotspot_live.contains("<form method=post action=\"/pause\">"));
        assert!(hotspot_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn orientation_keeps_pause_stop() {
        let (mut session, directory) = panel("explore22-orientation");
        let port = 17632;
        let local = Some("http://127.0.0.1:17632");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>orientation"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("Screen orientation or rotation changed mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn orientation_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore22-orientation-keep");
        let port = 17633;
        let local = Some("http://127.0.0.1:17633");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/orientation", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().orientation_demo, OrientationDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().orientation_demo, OrientationDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn orientation_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore22-orientation-kept-live");
        let port = 17634;
        let local = Some("http://127.0.0.1:17634");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().orientation_demo, OrientationDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().orientation_demo, OrientationDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn orientation_copy_is_truthful() {
        let (mut session, directory) = panel("explore22-orientation-copy");
        let port = 17635;
        let local = Some("http://127.0.0.1:17635");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/orientation", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().orientation_demo, OrientationDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/orientation", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().orientation_demo, OrientationDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_printer_cannot_mask_recording() {
        let (mut session, directory) = panel("explore22-printer-mask");
        let port = 17636;
        let local = Some("http://127.0.0.1:17636");
        session.command("printer", "").unwrap();
        assert_eq!(session.view().printer_demo, PrinterDemo::Idle);
        assert_eq!(session.view().glance, Glance::Printer);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("printer", "printed").unwrap();
        assert_eq!(session.view().printer_demo, PrinterDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>printer"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/printer", "q=printed", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().printer_demo, PrinterDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/printer", "q=printed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().printer_demo, PrinterDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_printer_sample_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore22-printer-mutate");
        let port = 17637;
        let local = Some("http://127.0.0.1:17637");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/printer", "q=printed", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/printer", "q=printed", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().printer_demo, PrinterDemo::Printed);
        let printed = session.html();
        assert!(printed.contains("does not print"));
        assert!(printed.contains("does not") && printed.contains("capture"));
        let printed_actions = &printed[..printed.find("<details class=demo>").unwrap()];
        assert!(printed_actions.contains(">Done<"));
        assert!(!printed_actions.contains("Print sample"));
        assert_eq!(printed_actions.matches("class=primary").count(), 1);
        session.command("printer", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/printer", "q=printed", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().printer_demo, PrinterDemo::Printed);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_hotspot_cannot_mask_recording() {
        let (mut session, directory) = panel("explore22-hotspot-mask");
        let port = 17638;
        let local = Some("http://127.0.0.1:17638");
        session.command("hotspot", "").unwrap();
        assert_eq!(session.view().hotspot_demo, HotspotDemo::Idle);
        assert_eq!(session.view().glance, Glance::Hotspot);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("hotspot", "opened").unwrap();
        assert_eq!(session.view().hotspot_demo, HotspotDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>hotspot"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/hotspot", "q=opened", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().hotspot_demo, HotspotDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/hotspot", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().hotspot_demo, HotspotDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn hotspot_open_network_is_navigation() {
        let (mut session, directory) = panel("explore22-hotspot-nav");
        let port = 17639;
        let local = Some("http://127.0.0.1:17639");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/hotspot", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Settings);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_hotspot_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore22-hotspot-mutate");
        let port = 17640;
        let local = Some("http://127.0.0.1:17640");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/hotspot", "q=opened", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/hotspot", "q=opened", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().hotspot_demo, HotspotDemo::Opened);
        let opened = session.html();
        assert!(opened.contains("does not change hotspot"));
        session.command("hotspot", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/hotspot", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().hotspot_demo, HotspotDemo::Opened);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_all_post_only() {
        let (mut session, directory) = panel("explore22-resumeall-post");
        let port = 17641;
        let local = Some("http://127.0.0.1:17641");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/resumeall", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Paused");
            assert!(!session.view().start_unacked);
            assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>resumeall"));
        assert!(shown.contains("Resume all"));
        assert!(!shown.contains("id=badge>Recording"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().start_unacked);
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Confirm);
        assert_eq!(session.view().happening, "Paused");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Resume all<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert!(!confirm_actions.contains(">Pause<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Resumed);
        let recording = session.html();
        assert!(recording.contains("id=badge>Recording"));
        assert!(!recording.contains("id=badge>Paused"));
        assert!(recording.contains("<form method=post action=\"/pause\">"));
        assert!(recording.contains("<form method=post action=\"/stop\">"));
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        let acked = session.html();
        assert!(acked.contains("id=badge>Recording"));
        assert!(!acked.contains("id=badge>Paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_all_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore22-resumeall-cancel");
        let port = 17642;
        let local = Some("http://127.0.0.1:17642");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("enroll is not changed"));
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Resume all<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/resumeall", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_all_preserves_enroll() {
        let (mut session, directory) = panel("explore22-resumeall-enroll");
        let port = 17643;
        let local = Some("http://127.0.0.1:17643");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        assert!(session.source_registered(BUNDLE));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=go", local, port),
            html::Status::Redirect
        );
        session.command("poll", "").unwrap();
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Resumed);
        assert_eq!(session.view().happening, "Recording");
        assert!(session.source_registered(BUNDLE));
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(!session.view().enroll_removed);
        assert!(!session.view().revoke_unacked);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let recording = session.html();
        assert!(recording.contains("Enroll"));
        assert!(recording.contains("Stays"));
        assert!(!recording.contains("id=badge>Paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_all_copy_follows_confirmed_recording() {
        let (mut session, directory) = panel("explore22-resumeall-copy");
        let port = 17644;
        let local = Some("http://127.0.0.1:17644");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/resumeall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        let recording = session.html();
        assert!(recording.contains("id=badge>Recording"));
        assert!(!recording.contains("id=badge>Paused"));
        assert!(!permission_line(&recording).contains("Paused"));
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        let acked = session.html();
        assert!(acked.contains("id=badge>Recording"));
        assert!(acked.contains("are recording") || acked.contains("already recording"));
        assert!(!acked.contains("id=badge>Paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_resume_all_resume_again_cannot_start_capture() {
        let (mut session, directory) = panel("explore22-resumeall-demo");
        let port = 17645;
        let local = Some("http://127.0.0.1:17645");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().happening, "Idle");
        session.command("resumeall", "").unwrap();
        let offer = session.html();
        let demo = &offer[offer.find("<details class=demo>").unwrap()..];
        assert!(!demo.contains("/resumeall?q=resume"));
        assert!(!demo.contains("/resumeall?q=again"));
        for q in ["resume", "again"] {
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "GET",
                    "/resumeall",
                    &format!("q={q}"),
                    local,
                    port
                ),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Idle");
            assert!(!session.view().start_unacked);
            assert!(!session.view().live_capture());
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "POST",
                    "/resumeall",
                    &format!("q={q}"),
                    evil,
                    port
                ),
                html::Status::Forbidden
            );
            assert_eq!(session.view().happening, "Idle");
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "POST",
                    "/resumeall",
                    &format!("q={q}"),
                    local,
                    port
                ),
                html::Status::Redirect
            );
            assert_eq!(session.view().happening, "Idle", "{q}");
            assert!(!session.view().start_unacked, "{q}");
            assert!(!session.view().live_capture(), "{q}");
            assert_eq!(
                session.view().resume_all_demo,
                ResumeAllDemo::Request,
                "{q}"
            );
        }
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        for q in ["resume", "again"] {
            assert_eq!(
                html::dispatch(
                    &mut session,
                    "POST",
                    "/resumeall",
                    &format!("q={q}"),
                    local,
                    port
                ),
                html::Status::Redirect
            );
            assert_eq!(session.view().happening, "Paused", "{q}");
            assert!(!session.view().start_unacked, "{q}");
            assert!(!session.view().live_capture(), "{q}");
            assert_eq!(
                session.view().resume_all_demo,
                ResumeAllDemo::Request,
                "{q}"
            );
        }
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_all_form_body_ask() {
        let (mut session, directory) = panel("explore22-resumeall-body");
        let port = 17646;
        let local = Some("http://127.0.0.1:17646");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /resumeall HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17646\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore22_cannot_stop_or_resume_recording() {
        let (mut session, directory) = panel("explore22-get-stop");
        let port = 17647;
        let local = Some("http://127.0.0.1:17647");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/orientation", "/printer", "/hotspot", "/resumeall"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().resume_all_demo,
                    ResumeAllDemo::Request,
                    "{route}"
                );
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().orientation_demo, OrientationDemo::Idle);
        assert_eq!(session.view().printer_demo, PrinterDemo::Idle);
        assert_eq!(session.view().hotspot_demo, HotspotDemo::Idle);
        assert_eq!(session.view().resume_all_demo, ResumeAllDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore23_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore23-plates");
        let port = 17648;
        let local = Some("http://127.0.0.1:17648");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/inputlanguage", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/inputlanguage", "", local, port),
            html::Status::Redirect
        );
        let input = session.html();
        assert!(input.contains("id=surface>inputlanguage"));
        assert!(input.contains("id=title>Input language changed"));
        assert!(input.contains("id=badge>Idle"));
        assert!(input.contains("Keyboard or input method language changed"));
        assert!(input.contains("restart fatfish"));
        assert!(!input.contains("id=badge>Demo"));
        assert!(!permission_line(&input).contains("paused"));
        assert!(!permission_line(&input).contains("restored"));
        let input_actions = &input[..input.find("<details class=demo>").unwrap()];
        assert!(input_actions.contains(">Acknowledge<"));
        assert!(!input_actions.contains(">Pause<"));
        assert!(!input_actions.contains(">Stop<"));
        assert!(!input_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/nightlight", "", local, port),
            html::Status::Redirect
        );
        let night = session.html();
        assert!(night.contains("id=surface>nightlight"));
        assert!(night.contains("id=title>Night light"));
        assert!(night.contains("id=badge>Demo"));
        assert!(night.contains("warm blue-light filter"));
        assert!(night.contains("navigation fiction only"));
        let night_actions = &night[..night.find("<details class=demo>").unwrap()];
        assert!(night_actions.contains(">Dismiss<"));
        assert!(night_actions.contains("Open display"));
        assert!(night_actions.contains("action=\"/settings\""));
        assert_eq!(night_actions.matches("class=primary").count(), 1);
        assert!(!night_actions.contains(">Pause<"));
        assert!(!night_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/powersave", "", local, port),
            html::Status::Redirect
        );
        let power = session.html();
        assert!(power.contains("id=surface>powersave"));
        assert!(power.contains("id=title>Power save"));
        assert!(power.contains("id=badge>Demo"));
        assert!(power.contains("Power saver or battery saver"));
        assert!(power.contains("Demo presentation only"));
        assert!(!power.contains("id=title>Low battery"));
        assert!(!power.contains("id=title>Low memory"));
        assert!(!power.contains("id=title>Quiet hours"));
        let power_actions = &power[..power.find("<details class=demo>").unwrap()];
        assert!(power_actions.contains(">Dismiss<"));
        assert!(power_actions.contains("Keep capturing"));
        assert!(power_actions.contains("action=\"/powersave?q=kept\""));
        assert_eq!(power_actions.matches("class=primary").count(), 1);
        assert!(!power_actions.contains(">Pause<"));
        assert!(!power_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "", local, port),
            html::Status::Redirect
        );
        let stop_all = session.html();
        assert!(stop_all.contains("id=surface>stopall"));
        assert!(stop_all.contains("id=title>Stop all"));
        assert!(stop_all.contains("id=badge>Request"));
        assert!(stop_all.contains("Capture only"));
        assert!(stop_all.contains("enroll and journal stay"));
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        let stop_actions = &stop_all[..stop_all.find("<details class=demo>").unwrap()];
        assert!(stop_actions.contains(">Stop all<"));
        assert!(stop_actions.contains(">Cancel<"));
        assert!(!stop_actions.contains(">Pause<"));
        assert!(!stop_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("nightlight", "").unwrap();
        let night_live = session.html();
        assert!(night_live.contains("id=surface>session"));
        assert!(night_live.contains("<form method=post action=\"/pause\">"));
        assert!(night_live.contains("<form method=post action=\"/stop\">"));

        session.command("powersave", "").unwrap();
        let power_live = session.html();
        assert!(power_live.contains("id=surface>session"));
        assert!(power_live.contains("<form method=post action=\"/pause\">"));
        assert!(power_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn input_language_keeps_pause_stop() {
        let (mut session, directory) = panel("explore23-inputlanguage");
        let port = 17649;
        let local = Some("http://127.0.0.1:17649");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/inputlanguage", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>inputlanguage"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("Keyboard or input method language jumped mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn input_language_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore23-inputlanguage-keep");
        let port = 17650;
        let local = Some("http://127.0.0.1:17650");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/inputlanguage", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/inputlanguage", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().input_language_demo, InputLanguageDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/inputlanguage", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().input_language_demo, InputLanguageDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn input_language_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore23-inputlanguage-kept-live");
        let port = 17651;
        let local = Some("http://127.0.0.1:17651");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/inputlanguage", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().input_language_demo, InputLanguageDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().input_language_demo, InputLanguageDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn input_language_copy_is_truthful() {
        let (mut session, directory) = panel("explore23-inputlanguage-copy");
        let port = 17652;
        let local = Some("http://127.0.0.1:17652");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/inputlanguage",
                "q=stop",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(
            session.view().input_language_demo,
            InputLanguageDemo::StopFocus
        );
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/inputlanguage", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().input_language_demo, InputLanguageDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_night_light_cannot_mask_recording() {
        let (mut session, directory) = panel("explore23-nightlight-mask");
        let port = 17653;
        let local = Some("http://127.0.0.1:17653");
        session.command("nightlight", "").unwrap();
        assert_eq!(session.view().night_light_demo, NightLightDemo::Idle);
        assert_eq!(session.view().glance, Glance::NightLight);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("nightlight", "opened").unwrap();
        assert_eq!(session.view().night_light_demo, NightLightDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>nightlight"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/nightlight", "q=opened", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().night_light_demo, NightLightDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/nightlight", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().night_light_demo, NightLightDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn night_light_open_display_is_navigation() {
        let (mut session, directory) = panel("explore23-nightlight-nav");
        let port = 17654;
        let local = Some("http://127.0.0.1:17654");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/nightlight", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Settings);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_night_light_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore23-nightlight-mutate");
        let port = 17655;
        let local = Some("http://127.0.0.1:17655");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/nightlight", "q=opened", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/nightlight", "q=opened", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().night_light_demo, NightLightDemo::Opened);
        let opened = session.html();
        assert!(opened.contains("does not change night light"));
        session.command("nightlight", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/nightlight", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().night_light_demo, NightLightDemo::Opened);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_power_save_cannot_mask_recording() {
        let (mut session, directory) = panel("explore23-powersave-mask");
        let port = 17656;
        let local = Some("http://127.0.0.1:17656");
        session.command("powersave", "").unwrap();
        assert_eq!(session.view().power_save_demo, PowerSaveDemo::Idle);
        assert_eq!(session.view().glance, Glance::PowerSave);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("powersave", "kept").unwrap();
        assert_eq!(session.view().power_save_demo, PowerSaveDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>powersave"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/powersave", "q=kept", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().power_save_demo, PowerSaveDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/powersave", "q=kept", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().power_save_demo, PowerSaveDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_power_save_keep_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore23-powersave-mutate");
        let port = 17657;
        let local = Some("http://127.0.0.1:17657");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/powersave", "q=kept", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/powersave", "q=kept", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().power_save_demo, PowerSaveDemo::Kept);
        assert_ne!(session.view().input_language_demo, InputLanguageDemo::Kept);
        let kept = session.html();
        assert!(kept.contains("does not change power saver"));
        assert!(kept.contains("does not") && kept.contains("capture"));
        assert!(!kept.contains("Still writing to this session"));
        assert!(!kept.contains("id=title>Low battery"));
        assert!(!kept.contains("id=title>Low memory"));
        assert!(!kept.contains("id=title>Quiet hours"));
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Done<"));
        assert!(!kept_actions.contains("Keep capturing"));
        assert_eq!(kept_actions.matches("class=primary").count(), 1);
        session.command("powersave", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/powersave", "q=kept", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().power_save_demo, PowerSaveDemo::Kept);
        assert_ne!(session.view().input_language_demo, InputLanguageDemo::Kept);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_post_only() {
        let (mut session, directory) = panel("explore23-stopall-post");
        let port = 17658;
        let local = Some("http://127.0.0.1:17658");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/stopall", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>stopall"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert!(shown.contains("Stop all"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(confirm_actions.contains(">Stop all<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Stopped");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        let stopped = session.html();
        assert!(stopped.contains("id=badge>Stopped"));
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("id=badge>Recording"));
        assert!(!stopped.contains("id=badge>Paused"));
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Stopped");
        assert!(session.view().stop_completed);
        let acked = session.html();
        assert!(acked.contains("id=badge>Stopped"));
        assert!(!acked.contains("id=badge>Capturing"));
        assert!(!acked.contains("id=badge>Paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore23-stopall-cancel");
        let port = 17659;
        let local = Some("http://127.0.0.1:17659");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("enroll is not revoked"));
        assert!(confirm.contains("journal is not wiped"));
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Stop all<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().stop_completed);
        assert_eq!(
            html::dispatch(&mut session, "GET", "/stopall", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        assert_eq!(session.view().happening, "Idle");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_preserves_enroll_and_journal() {
        let (mut session, directory) = panel("explore23-stopall-keep");
        let port = 17660;
        let local = Some("http://127.0.0.1:17660");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        assert!(session.source_registered(BUNDLE));
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        session.command("poll", "").unwrap();
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        assert_eq!(session.view().happening, "Stopped");
        assert!(session.view().stop_completed);
        assert!(session.source_registered(BUNDLE));
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(!session.view().enroll_removed);
        assert!(!session.view().revoke_unacked);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let stopped = session.html();
        assert!(stopped.contains("Enroll"));
        assert!(stopped.contains("Journal"));
        assert!(stopped.contains("Stays"));
        assert!(!stopped.contains("Wipe local data"));
        assert!(!stopped.contains("Unenroll Notes"));
        assert!(!stopped.contains("wiped"));
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("id=badge>Paused"));
        session.command("home", "").unwrap();
        session.command("context", "").unwrap();
        let context = session.html();
        assert!(context.contains("id=journal-rows") || context.contains(CANARY));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_copy_follows_confirmed_stopped() {
        let (mut session, directory) = panel("explore23-stopall-copy");
        let port = 17661;
        let local = Some("http://127.0.0.1:17661");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Stopped");
        let stopped = session.html();
        assert!(stopped.contains("id=badge>Stopped"));
        assert!(stopped.contains("are stopped"));
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("id=badge>Paused"));
        assert!(!stopped.contains("Still writing to this session"));
        assert!(!permission_line(&stopped).contains("Capturing"));
        assert!(!permission_line(&stopped).contains("Paused"));
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Stopped");
        let acked = session.html();
        assert!(acked.contains("id=badge>Stopped"));
        assert!(!acked.contains("id=badge>Capturing"));
        assert!(!acked.contains("id=badge>Paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_form_body_ask() {
        let (mut session, directory) = panel("explore23-stopall-body");
        let port = 17662;
        let local = Some("http://127.0.0.1:17662");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /stopall HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17662\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Confirm);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_stops_paused_after_pause_all_ack() {
        let (mut session, directory) = panel("explore23-stopall-after-pause");
        let port = 17664;
        let local = Some("http://127.0.0.1:17664");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "GET", "/stopall", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Confirm);
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Stop all<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Stopped");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        assert!(session.source_registered(BUNDLE));
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(!session.view().enroll_removed);
        assert!(!session.view().revoke_unacked);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let stopped = session.html();
        assert!(stopped.contains("id=badge>Stopped"));
        assert!(stopped.contains("are stopped"));
        assert!(!stopped.contains("id=badge>Paused"));
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        let stopped_actions = &stopped[..stopped.find("<details class=demo>").unwrap()];
        assert!(stopped_actions.contains(">Done<"));
        assert!(!stopped_actions.contains(">Stop<"));
        assert!(!stopped_actions.contains("action=\"/stopall"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/home", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Stopped");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn stop_all_demo_stopped_rejected_while_paused() {
        let (mut session, directory) = panel("explore23-stopall-demo-paused");
        let port = 17665;
        let local = Some("http://127.0.0.1:17665");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=stopped", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        let idle = session.html();
        assert!(idle.contains("id=badge>Stopped"));
        assert!(idle.contains("/stopall?q=stopped"));
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/pauseall", "q=go", local, port),
            html::Status::Redirect
        );
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "GET", "/stopall", "q=stopped", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=stopped", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().stop_all_demo, StopAllDemo::Stopped);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        let preview = session.html();
        assert!(preview.contains("id=surface>stopall"));
        assert!(!preview.contains("id=badge>Stopped"));
        assert!(preview.contains("id=badge>Request"));
        assert!(!preview.contains("/stopall?q=stopped"));
        let preview_actions = &preview[..preview.find("<details class=demo>").unwrap()];
        assert!(preview_actions.contains(">Stop all<"));
        assert!(preview_actions.contains("action=\"/stopall?q=ask\""));
        assert!(!preview_actions.contains(">Done<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Confirm);
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=stopped", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Confirm);
        assert_eq!(session.view().happening, "Paused");
        assert!(!session.view().stop_completed);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(!confirm.contains("id=badge>Stopped"));
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Stop all<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert!(!confirm_actions.contains(">Done<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/stopall", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Stopped");
        assert!(session.view().stop_completed);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Stopped);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore23_cannot_stop_recording() {
        let (mut session, directory) = panel("explore23-get-stop");
        let port = 17663;
        let local = Some("http://127.0.0.1:17663");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/nightlight", "/inputlanguage", "/powersave", "/stopall"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert_eq!(
                    session.view().stop_all_demo,
                    StopAllDemo::Request,
                    "{route}"
                );
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
            }
        }
        assert_eq!(session.view().night_light_demo, NightLightDemo::Idle);
        assert_eq!(session.view().input_language_demo, InputLanguageDemo::Idle);
        assert_eq!(session.view().power_save_demo, PowerSaveDemo::Idle);
        assert_eq!(session.view().stop_all_demo, StopAllDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn explore24_plates_keep_live_contracts() {
        let (mut session, directory) = panel("explore24-plates");
        let port = 17666;
        let local = Some("http://127.0.0.1:17666");
        let evil = Some("https://evil.example");

        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "", local, port),
            html::Status::Redirect
        );
        let font = session.html();
        assert!(font.contains("id=surface>fontsize"));
        assert!(font.contains("id=title>Font size changed"));
        assert!(font.contains("id=badge>Idle"));
        assert!(font.contains("System font size or text scaling changed"));
        assert!(font.contains("restart fatfish"));
        assert!(!font.contains("id=badge>Demo"));
        assert!(!font.contains("id=title>Scale changed"));
        assert!(!font.contains("id=title>Display changed"));
        assert!(!permission_line(&font).contains("paused"));
        assert!(!permission_line(&font).contains("restored"));
        let font_actions = &font[..font.find("<details class=demo>").unwrap()];
        assert!(font_actions.contains(">Acknowledge<"));
        assert!(!font_actions.contains(">Pause<"));
        assert!(!font_actions.contains(">Stop<"));
        assert!(!font_actions.contains("Keep capturing"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/headphones", "", local, port),
            html::Status::Redirect
        );
        let phones = session.html();
        assert!(phones.contains("id=surface>headphones"));
        assert!(phones.contains("id=title>Headphones connected"));
        assert!(phones.contains("id=badge>Demo"));
        assert!(phones.contains("Wired or USB headphones"));
        assert!(phones.contains("Demo fiction only"));
        assert!(!phones.contains("id=title>Bluetooth audio"));
        assert!(!phones.contains("id=title>Mic muted"));
        let phones_actions = &phones[..phones.find("<details class=demo>").unwrap()];
        assert!(phones_actions.contains(">Dismiss<"));
        assert!(phones_actions.contains("Switch device"));
        assert!(phones_actions.contains("action=\"/headphones?q=switched\""));
        assert_eq!(phones_actions.matches("class=primary").count(), 1);
        assert!(!phones_actions.contains(">Pause<"));
        assert!(!phones_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/airplane", "", local, port),
            html::Status::Redirect
        );
        let air = session.html();
        assert!(air.contains("id=surface>airplane"));
        assert!(air.contains("id=title>Airplane mode"));
        assert!(air.contains("id=badge>Demo"));
        assert!(air.contains("Airplane or flight mode"));
        assert!(air.contains("navigation fiction only"));
        assert!(!air.contains("id=title>VPN"));
        assert!(!air.contains("id=title>Metered"));
        assert!(!air.contains("id=title>Hotspot"));
        assert!(!air.contains("id=title>Focus assist"));
        assert!(!air.contains("id=title>Quiet hours"));
        let air_actions = &air[..air.find("<details class=demo>").unwrap()];
        assert!(air_actions.contains(">Dismiss<"));
        assert!(air_actions.contains("Open network"));
        assert!(air_actions.contains("action=\"/settings\""));
        assert_eq!(air_actions.matches("class=primary").count(), 1);
        assert!(!air_actions.contains(">Pause<"));
        assert!(!air_actions.contains(">Stop<"));

        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "", local, port),
            html::Status::Redirect
        );
        let quit = session.html();
        assert!(quit.contains("id=surface>quit"));
        assert!(quit.contains("id=title>Quit"));
        assert!(quit.contains("id=badge>Request"));
        assert!(quit.contains("Closes the Owner UI only"));
        assert!(quit.contains("enroll and journal stay"));
        assert!(!quit.contains("id=title>Sign out"));
        assert!(!quit.contains("id=title>Stop all"));
        assert!(!quit.contains("id=title>Pause all"));
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        let quit_actions = &quit[..quit.find("<details class=demo>").unwrap()];
        assert!(quit_actions.contains(">Quit<"));
        assert!(quit_actions.contains(">Cancel<"));
        assert!(!quit_actions.contains(">Pause<"));
        assert!(!quit_actions.contains(">Stop<"));

        session.command("home", "").unwrap();
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");

        session.command("headphones", "").unwrap();
        let phones_live = session.html();
        assert!(phones_live.contains("id=surface>session"));
        assert!(phones_live.contains("<form method=post action=\"/pause\">"));
        assert!(phones_live.contains("<form method=post action=\"/stop\">"));

        session.command("airplane", "").unwrap();
        let air_live = session.html();
        assert!(air_live.contains("id=surface>session"));
        assert!(air_live.contains("<form method=post action=\"/pause\">"));
        assert!(air_live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn font_size_keeps_pause_stop() {
        let (mut session, directory) = panel("explore24-fontsize");
        let port = 17667;
        let local = Some("http://127.0.0.1:17667");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>fontsize"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("System font size or text scaling jumped mid-session"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(">Pause<"));
        assert!(live_actions.contains(">Stop<"));
        assert!(live_actions.contains("Keep capturing"));
        assert!(live_actions.contains(">Dismiss<"));
        assert!(live_actions.contains("<form method=post action=\"/pause\">"));
        assert!(live_actions.contains("<form method=post action=\"/stop\">"));
        assert!(live_actions.contains("<form method=post action=\"/session\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn font_size_keep_capturing_does_not_stop() {
        let (mut session, directory) = panel("explore24-fontsize-keep");
        let port = 17668;
        let local = Some("http://127.0.0.1:17668");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/fontsize", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().font_size_demo, FontSizeDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().font_size_demo, FontSizeDemo::Kept);
        let kept = session.html();
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn font_size_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore24-fontsize-kept-live");
        let port = 17669;
        let local = Some("http://127.0.0.1:17669");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().font_size_demo, FontSizeDemo::Kept);
        assert_eq!(session.view().happening, "Recording");
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().font_size_demo, FontSizeDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle") || paused.contains("id=badge>Paused"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn font_size_copy_is_truthful() {
        let (mut session, directory) = panel("explore24-fontsize-copy");
        let port = 17670;
        let local = Some("http://127.0.0.1:17670");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fontsize", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().font_size_demo, FontSizeDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(">Stop<"));
        assert!(focused_actions.contains(">Pause<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/fontsize", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().font_size_demo, FontSizeDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_headphones_cannot_mask_recording() {
        let (mut session, directory) = panel("explore24-headphones-mask");
        let port = 17671;
        let local = Some("http://127.0.0.1:17671");
        session.command("headphones", "").unwrap();
        assert_eq!(session.view().headphones_demo, HeadphonesDemo::Idle);
        assert_eq!(session.view().glance, Glance::Headphones);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("headphones", "switched").unwrap();
        assert_eq!(session.view().headphones_demo, HeadphonesDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>headphones"));
        assert_eq!(
            html::dispatch(
                &mut session,
                "GET",
                "/headphones",
                "q=switched",
                local,
                port
            ),
            html::Status::Ok
        );
        assert_eq!(session.view().headphones_demo, HeadphonesDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/headphones",
                "q=switched",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().headphones_demo, HeadphonesDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_headphones_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore24-headphones-mutate");
        let port = 17672;
        let local = Some("http://127.0.0.1:17672");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/headphones",
                "q=switched",
                evil,
                port
            ),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/headphones",
                "q=switched",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().headphones_demo, HeadphonesDemo::Switched);
        let switched = session.html();
        assert!(switched.contains("does not change headphone routing"));
        assert!(switched.contains("does not") && switched.contains("capture"));
        session.command("headphones", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(
                &mut session,
                "POST",
                "/headphones",
                "q=switched",
                local,
                port
            ),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().headphones_demo, HeadphonesDemo::Switched);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_airplane_cannot_mask_recording() {
        let (mut session, directory) = panel("explore24-airplane-mask");
        let port = 17673;
        let local = Some("http://127.0.0.1:17673");
        session.command("airplane", "").unwrap();
        assert_eq!(session.view().airplane_demo, AirplaneDemo::Idle);
        assert_eq!(session.view().glance, Glance::Airplane);
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.command("airplane", "opened").unwrap();
        assert_eq!(session.view().airplane_demo, AirplaneDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        let masked = session.html();
        assert!(masked.contains("id=surface>session"));
        assert!(masked.contains("<form method=post action=\"/pause\">"));
        assert!(masked.contains("<form method=post action=\"/stop\">"));
        assert!(!masked.contains("id=surface>airplane"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/airplane", "q=opened", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().airplane_demo, AirplaneDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/airplane", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().airplane_demo, AirplaneDemo::Idle);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn airplane_open_network_is_navigation() {
        let (mut session, directory) = panel("explore24-airplane-nav");
        let port = 17674;
        let local = Some("http://127.0.0.1:17674");
        session.command("enroll", "").unwrap();
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/airplane", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/settings", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().glance, Glance::Settings);
        assert_eq!(session.view().permitted, "Notes");
        assert_eq!(session.view().happening, "Idle");
        assert!(!session.view().live_capture());
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_airplane_cannot_mutate_capture() {
        let (mut session, directory) = panel("explore24-airplane-mutate");
        let port = 17675;
        let local = Some("http://127.0.0.1:17675");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/airplane", "q=opened", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().live_capture());
        assert_eq!(
            html::dispatch(&mut session, "POST", "/airplane", "q=opened", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().live_capture());
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(session.view().airplane_demo, AirplaneDemo::Opened);
        let opened = session.html();
        assert!(opened.contains("does not change airplane mode"));
        session.command("airplane", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/airplane", "q=opened", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_ne!(session.view().airplane_demo, AirplaneDemo::Opened);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn quit_post_only() {
        let (mut session, directory) = panel("explore24-quit-post");
        let port = 17676;
        let local = Some("http://127.0.0.1:17676");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for origin in [None, evil, local] {
            assert_eq!(
                html::dispatch(&mut session, "GET", "/quit", "q=go", origin, port),
                html::Status::Ok
            );
            assert_eq!(session.view().happening, "Recording");
            assert!(!session.view().closed);
            assert!(!session.view().stop_completed);
            assert_eq!(session.view().quit_demo, QuitDemo::Request);
        }
        let shown = session.html();
        assert!(shown.contains("id=surface>quit"));
        assert!(shown.contains("<form method=post action=\"/pause\">"));
        assert!(shown.contains("<form method=post action=\"/stop\">"));
        assert!(shown.contains("Quit"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().closed);
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().closed);
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Confirm);
        assert_eq!(session.view().happening, "Recording");
        let confirm = session.html();
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Pause<"));
        assert!(confirm_actions.contains(">Stop<"));
        assert!(
            confirm_actions.contains("Quit &amp; stop") || confirm_actions.contains("Quit & stop")
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", local, port),
            html::Status::Close
        );
        assert!(session.view().closed);
        assert!(session.view().stop_completed);
        assert_eq!(session.view().quit_demo, QuitDemo::Quit);
        let closed = session.html();
        assert!(closed.contains("Owner UI is closed"));
        assert!(!closed.contains("id=badge>Capturing"));
        assert!(!closed.contains("id=badge>Recording"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn quit_cancel_until_confirmed() {
        let (mut session, directory) = panel("explore24-quit-cancel");
        let port = 17677;
        let local = Some("http://127.0.0.1:17677");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Confirm);
        let confirm = session.html();
        assert!(confirm.contains("id=badge>Confirm"));
        assert!(confirm.contains("enroll is not revoked"));
        assert!(confirm.contains("journal is not wiped"));
        let confirm_actions = &confirm[..confirm.find("<details class=demo>").unwrap()];
        assert!(confirm_actions.contains(">Quit<"));
        assert!(confirm_actions.contains(">Cancel<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Idle");
        assert_eq!(
            html::dispatch(&mut session, "GET", "/quit", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert!(!session.view().closed);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", local, port),
            html::Status::Close
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Quit);
        assert!(session.view().closed);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn quit_http_close_requires_confirm() {
        let (mut session, directory) = panel("explore24-quit-http-close");
        let port = 17683;
        let local = Some("http://127.0.0.1:17683");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/close", "", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert_eq!(session.view().happening, "Idle");
        let request = session.html();
        assert!(request.contains("id=surface>quit"));
        assert!(request.contains("id=badge>Request"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Confirm);
        assert!(!session.view().closed);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/close", "", local, port),
            html::Status::Close
        );
        assert!(session.view().closed);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn quit_preserves_enroll_and_journal() {
        let (mut session, directory) = panel("explore24-quit-keep");
        let port = 17678;
        let local = Some("http://127.0.0.1:17678");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        session.command("record", CANARY).unwrap();
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        assert!(session.source_registered(BUNDLE));
        let path = session.view().journal_path.to_string();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", local, port),
            html::Status::Close
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Quit);
        assert!(session.view().closed);
        assert!(session.view().stop_completed);
        assert!(session.source_registered(BUNDLE));
        assert_eq!(session.view().permitted, "Notes");
        assert!(!session.view().forgotten);
        assert!(!session.view().enroll_removed);
        assert!(!session.view().revoke_unacked);
        assert!(session.view().journal_available);
        assert_eq!(session.view().journal_path, path);
        session.command("inspect", CANARY).unwrap();
        assert!(!session.view().hits.is_empty());
        let closed = session.html();
        assert!(closed.contains("Enroll"));
        assert!(closed.contains("Journal"));
        assert!(closed.contains("Stays"));
        assert!(!closed.contains("Wipe local data"));
        assert!(!closed.contains("Unenroll Notes"));
        assert!(!closed.contains("wiped"));
        assert!(!closed.contains("id=badge>Capturing"));
        assert!(!closed.contains("id=badge>Paused"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn quit_copy_follows_confirmed_quit() {
        let (mut session, directory) = panel("explore24-quit-copy");
        let port = 17679;
        let local = Some("http://127.0.0.1:17679");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=ask", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=go", local, port),
            html::Status::Close
        );
        assert!(session.view().closed);
        let closed = session.html();
        assert!(closed.contains("Owner UI is closed"));
        assert!(!closed.contains("id=badge>Capturing"));
        assert!(!closed.contains("id=badge>Recording"));
        assert!(!closed.contains("Still writing to this session"));
        assert!(!permission_line(&closed).contains("Capturing"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn quit_form_body_ask() {
        let (mut session, directory) = panel("explore24-quit-body");
        let port = 17680;
        let local = Some("http://127.0.0.1:17680");
        let evil = Some("https://evil.example");
        let head = concat!(
            "POST /quit HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17680\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 6\r\n",
            "\r\n",
        );
        let req = html::read_chunks(&[head.as_bytes(), b"q=ask"]);
        let (method, route, query) = html::routed_request(&req);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        assert!(!session.view().closed);
        assert_eq!(
            html::dispatch(&mut session, method, route, &query, local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().quit_demo, QuitDemo::Confirm);
        assert!(!session.view().closed);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn demo_quit_cannot_quit() {
        let (mut session, directory) = panel("explore24-quit-demo");
        let port = 17682;
        let local = Some("http://127.0.0.1:17682");
        session.command("enroll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=quit", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().quit_demo, QuitDemo::Quit);
        assert_eq!(session.view().happening, "Idle");
        let demo = session.html();
        assert!(demo.contains("This Demo does not close Owner"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/quit", "q=go", local, port),
            html::Status::Ok
        );
        assert!(!session.view().closed);
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/quit", "q=quit", local, port),
            html::Status::Redirect
        );
        assert!(!session.view().closed);
        assert_eq!(session.view().happening, "Recording");
        assert_ne!(session.view().quit_demo, QuitDemo::Quit);
        let live = session.html();
        assert!(live.contains("<form method=post action=\"/pause\">"));
        assert!(live.contains("<form method=post action=\"/stop\">"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_explore24_cannot_stop_or_quit() {
        let (mut session, directory) = panel("explore24-get-stop");
        let port = 17681;
        let local = Some("http://127.0.0.1:17681");
        let evil = Some("https://evil.example");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        for route in ["/fontsize", "/headphones", "/airplane", "/quit"] {
            for origin in [None, evil, local] {
                assert_eq!(
                    html::dispatch(&mut session, "GET", route, "q=go", origin, port),
                    html::Status::Ok,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert!(!session.view().closed, "{route}");
                assert_eq!(session.view().quit_demo, QuitDemo::Request, "{route}");
            }
            for origin in [None, evil] {
                assert_eq!(
                    html::dispatch(&mut session, "POST", route, "q=go", origin, port),
                    html::Status::Forbidden,
                    "{route}"
                );
                assert_eq!(session.view().happening, "Recording", "{route}");
                assert!(!session.view().stop_completed, "{route}");
                assert!(!session.view().closed, "{route}");
            }
        }
        assert_eq!(session.view().font_size_demo, FontSizeDemo::Idle);
        assert_eq!(session.view().headphones_demo, HeadphonesDemo::Idle);
        assert_eq!(session.view().airplane_demo, AirplaneDemo::Idle);
        assert_eq!(session.view().quit_demo, QuitDemo::Request);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn contrast_changed_idle_is_real() {
        let (mut session, directory) = panel("explore25-contrast");
        let port = 17690;
        let local = Some("http://127.0.0.1:17690");
        let evil = Some("https://evil.example");
        let home = session.html();
        assert!(home.contains("action=\"/contrast\""));
        assert!(home.contains(">Contrast changed<"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "", evil, port),
            html::Status::Forbidden
        );
        assert_eq!(session.view().glance, Glance::Home);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "", local, port),
            html::Status::Redirect
        );
        let contrast = session.html();
        assert!(contrast.contains("id=surface>contrast"));
        assert!(contrast.contains("id=title>Contrast changed"));
        assert!(contrast.contains("id=badge>Idle"));
        assert!(contrast.contains("System contrast or high-contrast theme changed"));
        assert!(contrast.contains("UI contrast may look off"));
        assert!(contrast.contains("restart fatfish"));
        assert!(!contrast.contains("restart Owner"));
        assert!(!contrast.contains("id=badge>Demo"));
        assert!(!contrast.contains("id=title>High contrast"));
        assert!(!contrast.contains("id=title>Display changed"));
        assert!(!contrast.contains("id=title>Scale changed"));
        assert!(!contrast.contains("Mac"));
        assert!(!permission_line(&contrast).contains("paused"));
        assert!(!permission_line(&contrast).contains("restored"));
        let actions = &contrast[..contrast.find("<details class=demo>").unwrap()];
        assert!(actions.contains(">Acknowledge<"));
        assert!(!actions.contains(">Pause<"));
        assert!(!actions.contains(">Stop<"));
        assert!(!actions.contains("Keep capturing"));
        assert!(!actions.contains(">Dismiss<"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn contrast_changed_keeps_pause_stop() {
        let (mut session, directory) = panel("explore25-contrast-live");
        let port = 17691;
        let local = Some("http://127.0.0.1:17691");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        let live = session.html();
        assert!(live.contains("id=surface>contrast"));
        assert!(live.contains("id=badge>Recording"));
        assert!(live.contains("high-contrast theme jumped mid-session"));
        assert!(live.contains("UI contrast may look off until restart"));
        assert!(!permission_line(&live).contains("paused"));
        assert!(!permission_line(&live).contains("restored"));
        let live_actions = &live[..live.find("<details class=demo>").unwrap()];
        assert!(live_actions.contains(
            "<form method=post action=\"/pause\"><button type=submit class=primary>Pause</button>"
        ));
        assert!(live_actions.contains(
            "<form method=post action=\"/stop\"><button type=submit class=quiet>Stop</button>"
        ));
        assert!(live_actions.contains("action=\"/contrast?q=go\""));
        assert!(live_actions.contains(">Keep capturing<"));
        assert!(!live_actions.contains(">Dismiss<"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn contrast_changed_keep_does_not_stop() {
        let (mut session, directory) = panel("explore25-contrast-keep");
        let port = 17692;
        let local = Some("http://127.0.0.1:17692");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(
            html::dispatch(&mut session, "GET", "/contrast", "q=go", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().contrast_demo, ContrastDemo::Idle);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().contrast_demo, ContrastDemo::Kept);
        let kept = session.html();
        assert!(kept.contains("id=badge>Capturing"));
        assert!(kept.contains("Still writing to this session"));
        assert!(kept.contains("UI contrast may look off until restart"));
        let kept_actions = &kept[..kept.find("<details class=demo>").unwrap()];
        assert!(kept_actions.contains(">Pause<"));
        assert!(kept_actions.contains(">Stop<"));
        assert!(!kept_actions.contains("Keep capturing"));
        assert!(kept_actions.contains(">Dismiss<"));
        assert!(!kept.contains("id=badge>Idle"));
        assert!(!permission_line(&kept).contains("paused"));
        assert!(!permission_line(&kept).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "POST", "/session", "", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().happening, "Recording");
        assert!(!session.view().stop_completed);
        assert_eq!(session.view().glance, Glance::Session);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn contrast_changed_kept_follows_live_capture() {
        let (mut session, directory) = panel("explore25-contrast-kept");
        let port = 17693;
        let local = Some("http://127.0.0.1:17693");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "q=go", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().contrast_demo, ContrastDemo::Kept);
        assert!(session.html().contains("id=badge>Capturing"));
        session.command("pause", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(session.view().happening, "Paused");
        assert_eq!(session.view().contrast_demo, ContrastDemo::Kept);
        let paused = session.html();
        assert!(!paused.contains("id=badge>Capturing"));
        assert!(!paused.contains("Still writing to this session"));
        assert!(paused.contains("id=badge>Idle"));
        session.command("stop", "").unwrap();
        session.command("poll", "").unwrap();
        assert!(!session.view().live_capture());
        let stopped = session.html();
        assert!(!stopped.contains("id=badge>Capturing"));
        assert!(!stopped.contains("Still writing to this session"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn contrast_changed_copy_is_truthful() {
        let (mut session, directory) = panel("explore25-contrast-copy");
        let port = 17694;
        let local = Some("http://127.0.0.1:17694");
        session.command("enroll", "").unwrap();
        session.command("start", "").unwrap();
        session.command("poll", "").unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/contrast", "q=stop", local, port),
            html::Status::Redirect
        );
        assert_eq!(session.view().contrast_demo, ContrastDemo::StopFocus);
        let focused = session.html();
        let focused_actions = &focused[..focused.find("<details class=demo>").unwrap()];
        assert!(focused_actions.contains(
            "<form method=post action=\"/stop\"><button type=submit class=primary>Stop</button>"
        ));
        assert!(focused_actions.contains(
            "<form method=post action=\"/pause\"><button type=submit class=quiet>Pause</button>"
        ));
        assert!(focused_actions.contains(">Keep capturing<"));
        assert!(!focused_actions.contains(">Dismiss<"));
        assert!(focused.contains("Keep capturing dismisses this notice"));
        assert!(!permission_line(&focused).contains("paused"));
        assert!(!permission_line(&focused).contains("restored"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/contrast", "q=stop", local, port),
            html::Status::Ok
        );
        assert_eq!(session.view().happening, "Recording");
        assert_eq!(session.view().contrast_demo, ContrastDemo::Idle);
        assert!(!session.view().stop_completed);
        let get = session.html();
        assert!(get.contains("id=badge>Recording"));
        assert!(!permission_line(&get).contains("paused"));
        assert!(!permission_line(&get).contains("restored"));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn get_fatfish_is_standalone_light_page() {
        let (mut session, directory) = panel("get");
        let home = session.html();
        assert!(home.contains("id=surface>home"));
        assert!(home.contains("action=\"/get\""));
        assert!(home.contains("Get fatfish"));
        assert!(home.contains("--bg:#0c0d10"));
        assert!(!home.contains("id=surface>get"));
        assert_eq!(
            html::dispatch(&mut session, "GET", "/get", "", None, 17466),
            html::Status::Ok
        );
        assert_eq!(session.view().glance, Glance::Home);
        let get = html::page(&session, "/get", "");
        assert!(get.contains("id=surface>get"));
        assert!(get.contains("id=phase>ready"));
        assert!(get.contains("--bg:#fff"));
        assert!(get.contains("~42 MB"));
        assert!(get.contains("Demo"));
        assert!(!get.contains("App Store"));
        let done = html::page(&session, "/get", "p=done");
        assert!(done.contains("id=phase>done"));
        assert!(done.contains("Open Owner"));
        assert_eq!(session.view().glance, Glance::Home);
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn simulate_fail_is_harness_only_while_capturing() {
        let (mut session, directory) = panel("demo-fail");
        let port = 17464;
        let local = Some("http://127.0.0.1:17464");
        let evil = Some("https://evil.example");
        assert_eq!(session.command("fail", ""), Err("not_capturing".into()));
        session.enroll().unwrap();
        assert_eq!(session.command("fail", ""), Err("not_capturing".into()));
        session.start().unwrap();
        session.poll().unwrap();
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fail", "", evil, port),
            html::Status::Forbidden
        );
        assert!(!session.view().demo_fail);
        assert_eq!(
            html::dispatch(&mut session, "POST", "/fail", "", local, port),
            html::Status::Redirect
        );
        assert!(session.view().demo_fail);
        assert_eq!(session.view().happening, "Recording");
        assert!(session.html().contains("id=badge>Failed: no ack"));
        session.pause().unwrap();
        assert!(!session.view().demo_fail);
        assert_eq!(session.view().happening, "Pausing…");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn start_clears_stop_completed() {
        let (mut session, directory) = panel("restart");
        session.enroll().unwrap();
        session.start().unwrap();
        session.stop().unwrap();
        assert!(session.stop_completed);
        assert_eq!(session.view().happening, "Stopped");
        assert!(
            session
                .html()
                .contains("<form method=post action=\"/start\">")
        );
        session.start().unwrap();
        assert!(!session.stop_completed);
        assert_eq!(session.view().happening, "Recording");
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn close_stops_even_while_recording() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = temp("close");
        let _ = fs::remove_dir_all(&directory);
        let key = random_key().unwrap();
        let mut session = OwnerPanel::wrap(
            OwnerControls::open_with(&cipher, &directory, key.as_ref(), true).unwrap(),
        );
        session.enroll().unwrap();
        session.start().unwrap();
        assert_eq!(session.view().happening, "Recording");
        session.close().unwrap();
        assert!(session.closed);
        assert!(session.stop_completed);
        assert_eq!(session.view().happening, "Stopped");
        assert_eq!(session.command("start", ""), Err("session_closed".into()));
        drop(session);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn native_session_event_closes_owner_until_explicit_keyed_reopen() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = temp("native-session-block");
        let _ = fs::remove_dir_all(&directory);
        let key = random_key().unwrap();
        let mut panel = OwnerPanel::open_with(&cipher, &directory, key.as_ref(), true).unwrap();
        panel.command("enroll", "").unwrap();
        panel.command("start", "").unwrap();
        panel.command("record", "beforeblockmarker").unwrap();
        panel.command("inspect", "").unwrap();
        assert_eq!(panel.hits.len(), 1);
        crate::OWNER.with(|slot| *slot.borrow_mut() = Some(panel));

        crate::ff_session_event(3);
        let blocked_bytes = fs::read(directory.join("journal.db")).unwrap();
        crate::ff_session_event(4); // Apparent wake must not reopen or resume.
        crate::OWNER.with(|slot| {
            let mut slot = slot.borrow_mut();
            let panel = slot.as_mut().unwrap();
            assert!(panel.stop_completed);
            assert!(panel.controls.is_none());
            assert!(panel.hits.is_empty());
            assert_eq!(panel.view().happening, "Blocked");
            for command in [
                "enroll", "start", "record", "inspect", "revoke", "forget", "poll", "stop",
            ] {
                assert_eq!(
                    panel.command(command, "forbiddenmarker"),
                    Err("session_blocked".into())
                );
            }
        });
        assert_eq!(
            fs::read(directory.join("journal.db")).unwrap(),
            blocked_bytes
        );
        assert!(OwnerPanel::open_with(&cipher, &directory, &[], false).is_err());
        assert_eq!(
            fs::read(directory.join("journal.db")).unwrap(),
            blocked_bytes
        );

        // The blocked panel still exists: successful reopen proves its writer was released.
        let mut reopened = OwnerPanel::open_with(&cipher, &directory, key.as_ref(), false).unwrap();
        assert_eq!(reopened.view().happening, "Paused");
        reopened.command("inspect", "beforeblockmarker").unwrap();
        assert_eq!(reopened.hits.len(), 1);
        assert!(reopened.command("record", "beforestartmarker").is_err());
        reopened.command("start", "").unwrap();
        reopened.command("record", "afterblockmarker").unwrap();
        crate::OWNER.with(|slot| *slot.borrow_mut() = Some(reopened));
        crate::ff_session_event(99); // Unknown state also closes the new session.
        let mut reopened = OwnerPanel::open_with(&cipher, &directory, key.as_ref(), false).unwrap();
        reopened.command("inspect", "").unwrap();
        assert_eq!(reopened.hits.len(), 2);
        assert_eq!(reopened.hits[0].text.as_str(), "afterblockmarker");
        assert_eq!(reopened.hits[1].text.as_str(), "beforeblockmarker");
        drop(reopened);
        crate::OWNER.with(|slot| *slot.borrow_mut() = None);
        fs::remove_dir_all(directory).unwrap();
        crate::Report::emit(json!({
            "status":"NATIVE_OWNER_SESSION_BLOCK_PASS", "barrier_confirmed":true,
            "writer_released":true, "views_cleared":true, "reopens_paused":true,
            "retained_markers":2, "capture_enabled":false, "live_ax":false,
            "physical_lifecycle":"NOT_RUN", "release_approved":false
        }));
    }

    #[test]
    fn owner_ui_markers_survive_separate_reopens() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = temp("durable-markers");
        let _ = fs::remove_dir_all(&directory);
        let key = random_key().unwrap();
        let first = "renewalmarkeralpha synthetic before";
        let second = "renewalmarkerbeta synthetic after";
        {
            let mut panel = OwnerPanel::open_with(&cipher, &directory, key.as_ref(), true).unwrap();
            panel.command("enroll", "").unwrap();
            panel.command("start", "").unwrap();
            panel.command("inspect", "").unwrap();
            assert!(panel.hits.is_empty());
            panel.command("record", first).unwrap();
            panel.command("pause", "").unwrap();
            assert_eq!(panel.view().happening, "Pausing…");
            panel.command("poll", "").unwrap();
            assert_eq!(panel.view().happening, "Paused");
            panel.command("stop", "").unwrap();
            panel.command("close", "").unwrap();
        }
        {
            let mut panel =
                OwnerPanel::open_with(&cipher, &directory, key.as_ref(), false).unwrap();
            assert_eq!(panel.view().happening, "Paused");
            assert_eq!(panel.view().permitted, "Notes");
            panel.command("inspect", "renewalmarkeralpha").unwrap();
            assert_eq!(panel.hits.len(), 1);
            assert_eq!(panel.hits[0].text.as_str(), first);
            assert!(panel.command("record", second).is_err());
            panel.command("start", "").unwrap();
            panel.command("record", second).unwrap();
            panel.command("stop", "").unwrap();
        }
        {
            let mut panel =
                OwnerPanel::open_with(&cipher, &directory, key.as_ref(), false).unwrap();
            assert_eq!(panel.view().happening, "Paused");
            panel.command("inspect", "").unwrap();
            assert_eq!(panel.hits.len(), 2);
            assert_eq!(panel.hits[0].text.as_str(), second);
            assert_eq!(panel.hits[1].text.as_str(), first);
            panel.command("inspect", "renewalmarkerbeta").unwrap();
            assert_eq!(panel.hits.len(), 1);
            assert_eq!(panel.hits[0].text.as_str(), second);
        }
        fs::remove_dir_all(&directory).unwrap();
        crate::Report::emit(json!({
            "status": "OWNER_MARKER_REOPEN_PASS", "retained_markers": 2,
            "reopens_paused": true, "key_source": "synthetic_in_memory_test_key",
            "live_ax": false, "physical_lifecycle": "NOT_RUN", "profile_renewal": "NOT_RUN",
            "capture_enabled": false, "release_approved": false
        }));
    }

    #[test]
    fn owner_ui_denied_opens_preserve_journal_and_never_create_replacement() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = temp("denied-open");
        let missing = temp("missing-open");
        let _ = fs::remove_dir_all(&directory);
        assert!(!missing.exists());
        let key = random_key().unwrap();
        {
            let mut panel = OwnerPanel::open_with(&cipher, &directory, key.as_ref(), true).unwrap();
            panel.command("enroll", "").unwrap();
            panel.command("start", "").unwrap();
            panel.command("record", "preservedmarker").unwrap();
            panel.command("stop", "").unwrap();
        }
        let snapshot = || {
            let mut files = fs::read_dir(&directory)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), fs::read(entry.path()).unwrap())
                })
                .collect::<Vec<_>>();
            files.sort();
            files
        };
        let before = snapshot();
        let mut wrong = Zeroizing::new([0u8; 32]);
        wrong.copy_from_slice(key.as_ref());
        wrong[0] ^= 1;
        for denied_key in [&[][..], wrong.as_ref()] {
            assert!(OwnerPanel::open_with(&cipher, &directory, denied_key, false).is_err());
            assert_eq!(snapshot(), before);
            assert!(OwnerPanel::open_with(&cipher, &missing, denied_key, false).is_err());
            assert!(!missing.exists());
        }
        assert!(OwnerPanel::open_with(&cipher, &directory, key.as_ref(), true).is_err());
        assert_eq!(snapshot(), before);
        assert!(OwnerPanel::open_with(&cipher, &missing, key.as_ref(), false).is_err());
        assert!(!missing.exists());
        assert!(OwnerPanel::open_with(&cipher, &missing, &[], true).is_err());
        assert!(!missing.exists());
        {
            let mut panel =
                OwnerPanel::open_with(&cipher, &directory, key.as_ref(), false).unwrap();
            panel.command("inspect", "preservedmarker").unwrap();
            assert_eq!(panel.hits.len(), 1);
        }
        fs::write(directory.join("journal.db"), b"corrupt synthetic store").unwrap();
        let corrupt = snapshot();
        assert!(OwnerPanel::open_with(&cipher, &directory, key.as_ref(), false).is_err());
        assert_eq!(snapshot(), corrupt);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn owner_ui_marker_input_is_bounded_and_cannot_bypass_pause() {
        let (mut panel, directory) = panel("marker-limits");
        panel.command("enroll", "").unwrap();
        assert!(panel.command("record", "beforestart").is_err());
        panel.command("start", "").unwrap();
        for invalid in [String::new(), "x".repeat(513), "ø".repeat(257)] {
            assert_eq!(
                panel.command("record", &invalid),
                Err("capture_text_invalid".into())
            );
        }
        let marker = "ø".repeat(256);
        panel.command("record", &marker).unwrap();
        panel.command("stop", "").unwrap();
        assert!(panel.command("record", "afterstop").is_err());
        panel.command("inspect", "").unwrap();
        assert_eq!(panel.hits.len(), 1);
        assert_eq!(panel.hits[0].text.as_str(), marker);
        drop(panel);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_confirmed_is_not_paused() {
        assert_eq!(
            happening(
                Some(Confirmed::Failed {
                    reason: PauseFailure::NotQuiesced
                }),
                Last::Pause,
                false
            ),
            "Pause failed"
        );
        assert_ne!(
            happening(
                Some(Confirmed::Failed {
                    reason: PauseFailure::SinkFailed
                }),
                Last::Pause,
                false
            ),
            "Paused"
        );
    }
}
