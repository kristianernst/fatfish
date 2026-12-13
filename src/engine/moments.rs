//! Calm timeline Moments: adaptive session clustering, lead-app stacking,
//! real timestamps, and deterministic sentence-case titling over recent hits.

use std::collections::HashMap;

use serde::Serialize;
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, UtcOffset};

use super::Hit;
use super::similar::NEAR_DUPLICATE_DISTANCE;
use crate::appshot::TiledDhash;
use crate::ids::Feeder;

/// Base session gap between adjacent observations (12 minutes).
const BASE_GAP_NS: i128 = 12 * 60 * 1_000_000_000;
/// Extended session gap when sharing the moment's lead app/locator (20 minutes).
const SAME_APP_GAP_NS: i128 = 20 * 60 * 1_000_000_000;
/// Maximum stacked human app/locator labels per moment.
const MAX_STACKED_APPS: usize = 3;
/// Calm title length cap (truncated cleanly at a word boundary, no ellipsis).
const MAX_TITLE_CHARS: usize = 72;

/// One clustered, human-titled work moment ready for CLI and UI timelines.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Moment {
    pub id: String,
    pub day: String,
    pub display_time: String,
    pub started_at: String,
    pub ended_at: String,
    pub title: String,
    pub apps: Vec<String>,
    pub item_ids: Vec<String>,
    pub has_image: bool,
}

struct ParsedHit<'a> {
    hit: &'a Hit,
    has_image: bool,
    unix_ns: Option<i128>,
    local: Option<OffsetDateTime>,
    app: Option<String>,
}

/// Clusters observations into calm chronological Moments (newest moment first).
///
/// Adjacent items join the same moment when on the same local calendar day and
/// within `<= 12 min` (or `<= 20 min` when sharing the moment's lead app/locator).
/// Never fabricates fixed 15-minute clock buckets or raw feeder jargon.
#[cfg(test)]
pub fn group_moments(
    hits: &[Hit],
    now: OffsetDateTime,
    offset: &dyn Fn(i64) -> UtcOffset,
) -> Vec<Moment> {
    let pairs: Vec<(&Hit, bool)> = hits.iter().map(|h| (h, false)).collect();
    group_moments_refs(&pairs, now, offset)
}

/// Clusters observations carrying real image availability (`record.image_availability == "retained"`).
pub fn group_moments_with_images(
    hits: &[(Hit, bool)],
    now: OffsetDateTime,
    offset: &dyn Fn(i64) -> UtcOffset,
) -> Vec<Moment> {
    let pairs: Vec<(&Hit, bool)> = hits.iter().map(|(h, img)| (h, *img)).collect();
    group_moments_refs(&pairs, now, offset)
}

/// Tags newer visual near-duplicate items within each moment with `near_duplicate_of = Some(earlier_id)`.
///
/// Orders each moment's items chronologically (oldest-first using `chronological_rank` from the
/// journal's full-precision `(wall_start_utc, device_sequence)` order so sub-second captures never
/// invert on whole-second timestamp ties): when an item carrying a `tiled_dhash` falls within
/// [`NEAR_DUPLICATE_DISTANCE`] of an earlier canonical item in the same moment, it points to the
/// nearest such earlier canonical (without chaining duplicates).
pub(super) fn tag_near_duplicates(
    moments: &[Moment],
    items: &mut [Hit],
    dhashes: &HashMap<String, TiledDhash>,
    chronological_rank: &HashMap<String, usize>,
) {
    if dhashes.is_empty() {
        return;
    }
    let index_by_id: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .map(|(idx, hit)| (hit.id.clone(), idx))
        .collect();
    for moment in moments {
        if moment.item_ids.len() < 2 {
            continue;
        }
        let mut ordered: Vec<(usize, &str)> = moment
            .item_ids
            .iter()
            .enumerate()
            .filter(|(_, id)| dhashes.contains_key(id.as_str()))
            .map(|(pos, id)| (pos, id.as_str()))
            .collect();
        if ordered.len() < 2 {
            continue;
        }
        if !chronological_rank.is_empty() {
            ordered.sort_by_key(|&(pos, id)| {
                (
                    chronological_rank.get(id).copied().unwrap_or(usize::MAX),
                    pos,
                )
            });
        }
        let mut canonicals: Vec<(&str, TiledDhash)> = Vec::new();
        for (_, id) in ordered {
            let Some(&dhash) = dhashes.get(id) else {
                continue;
            };
            let mut best: Option<(&str, f64)> = None;
            for &(canon_id, canon_hash) in &canonicals {
                let dist = canon_hash.normalized_distance(&dhash);
                if dist <= NEAR_DUPLICATE_DISTANCE
                    && best.is_none_or(|(_, best_dist)| dist < best_dist)
                {
                    best = Some((canon_id, dist));
                }
            }
            if let Some((earlier_id, _)) = best {
                if let Some(&idx) = index_by_id.get(id) {
                    items[idx].near_duplicate_of = Some(earlier_id.to_owned());
                }
            } else {
                canonicals.push((id, dhash));
            }
        }
    }
}

fn group_moments_refs(
    hits: &[(&Hit, bool)],
    now: OffsetDateTime,
    offset: &dyn Fn(i64) -> UtcOffset,
) -> Vec<Moment> {
    if hits.is_empty() {
        return Vec::new();
    }
    let local_of = |t: OffsetDateTime| t.to_offset(offset(t.unix_timestamp()));
    let today = local_of(now).date();
    let yesterday = today.previous_day();

    let mut parsed: Vec<ParsedHit<'_>> = hits
        .iter()
        .map(|&(hit, has_image)| {
            let at = OffsetDateTime::parse(&hit.at, &Rfc3339).ok();
            ParsedHit {
                hit,
                has_image,
                unix_ns: at.map(|t| t.unix_timestamp_nanos()),
                local: at.map(local_of),
                app: hit.locator.as_deref().and_then(clean_app_label),
            }
        })
        .collect();

    // Sort chronologically (oldest-first) so clustering is invariant to input order.
    parsed.sort_by(|a, b| {
        a.unix_ns
            .cmp(&b.unix_ns)
            .then_with(|| a.hit.id.cmp(&b.hit.id))
    });

    let mut clusters: Vec<Vec<ParsedHit<'_>>> = Vec::new();
    for item in parsed {
        let join = clusters
            .last()
            .is_some_and(|cluster| should_join(cluster, &item));
        if join {
            clusters.last_mut().expect("non-empty").push(item);
        } else {
            clusters.push(vec![item]);
        }
    }

    // Newest moment first to match `fatfish recent`.
    clusters
        .into_iter()
        .rev()
        .map(|cluster| build_moment(&cluster, today, yesterday))
        .collect()
}

fn should_join(cluster: &[ParsedHit<'_>], next: &ParsedHit<'_>) -> bool {
    let Some(prev) = cluster.last() else {
        return false;
    };
    let (Some(prev_ns), Some(next_ns), Some(prev_local), Some(next_local)) =
        (prev.unix_ns, next.unix_ns, prev.local, next.local)
    else {
        return false;
    };
    if prev_local.date() != next_local.date() {
        return false;
    }
    let gap = next_ns.saturating_sub(prev_ns);
    if gap < 0 {
        return false;
    }
    let lead_app = cluster.iter().find_map(|entry| entry.app.as_deref());
    let same_lead = matches!(
        (lead_app, next.app.as_deref()),
        (Some(lead), Some(curr)) if lead.eq_ignore_ascii_case(curr)
    );
    let max_gap = if same_lead {
        SAME_APP_GAP_NS
    } else {
        BASE_GAP_NS
    };
    gap <= max_gap
}

fn build_moment(cluster: &[ParsedHit<'_>], today: Date, yesterday: Option<Date>) -> Moment {
    let first = &cluster[0];
    let last = &cluster[cluster.len() - 1];

    let (day, display_time) = match last.local {
        Some(end) => {
            let date = end.date();
            let day = if date == today {
                "Today".to_owned()
            } else if yesterday == Some(date) {
                "Yesterday".to_owned()
            } else {
                format!("{:.3} {}", end.month().to_string(), end.day())
            };
            let clock = format!("{:02}:{:02}", end.hour(), end.minute());
            let display_time = if date == today {
                clock
            } else {
                format!("{:.3} {} {clock}", end.month().to_string(), end.day())
            };
            (day, display_time)
        }
        None => ("Unknown".to_owned(), "-".to_owned()),
    };

    let mut apps = Vec::with_capacity(MAX_STACKED_APPS);
    for entry in cluster {
        if let Some(app) = &entry.app
            && !apps
                .iter()
                .any(|seen: &String| seen.eq_ignore_ascii_case(app))
        {
            apps.push(app.clone());
            if apps.len() == MAX_STACKED_APPS {
                break;
            }
        }
    }

    let item_ids: Vec<String> = cluster.iter().map(|entry| entry.hit.id.clone()).collect();
    let id = stable_moment_id(&item_ids);
    let title = derive_title(cluster, &apps);

    let has_image = cluster.iter().any(|entry| entry.has_image);

    Moment {
        id,
        day,
        display_time,
        started_at: first.hit.at.clone(),
        ended_at: last.hit.at.clone(),
        title,
        apps,
        item_ids,
        has_image,
    }
}

/// Deterministic 16-hex-char ID derived from the sorted item IDs in the moment.
fn stable_moment_id(item_ids: &[String]) -> String {
    let mut sorted: Vec<&str> = item_ids.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    hasher.update(b"fatfish-moment-v1\0");
    for id in sorted {
        hasher.update((id.len() as u64).to_be_bytes());
        hasher.update(id.as_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Extracts a clean human app or project label from a raw locator, stripping paths,
/// PIDs, and reverse-DNS bundle prefixes.
pub fn clean_app_label(raw: &str) -> Option<String> {
    let mut s = collapse_clean(raw);
    if s.is_empty() {
        return None;
    }
    // Strip path prefixes (e.g. `/Users/me/src/fatfish` or `~/dev/site/`).
    if s.contains('/') || s.contains('\\') {
        let last = s
            .split(['/', '\\'])
            .rev()
            .find(|seg| !seg.trim().is_empty())?;
        s = last.trim().to_owned();
    }
    s = strip_trailing_pid(&s);
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if let Some(known) = known_app_name(&lower) {
        return Some(known.to_owned());
    }
    if is_reverse_dns(&lower)
        && let Some(name) = reverse_dns_label(&s)
    {
        return Some(name);
    }
    for suffix in [".desktop", ".app", ".exe"] {
        if s.len() > suffix.len()
            && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
        {
            s.truncate(s.len() - suffix.len());
            s = s.trim().to_owned();
        }
    }
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    // Never surface raw feeder names or placeholder dashes as human app labels.
    if matches!(
        lower.as_str(),
        "-" | "window" | "windows" | "git" | "note" | "notes" | "shell" | "transcript" | "unknown"
    ) {
        return None;
    }
    if let Some(known) = known_app_name(&lower) {
        return Some(known.to_owned());
    }
    Some(s)
}

fn known_app_name(lower: &str) -> Option<&'static str> {
    match lower {
        // Browsers
        "com.apple.safari" => Some("Safari"),
        "com.apple.safaritechnologypreview" => Some("Safari Technology Preview"),
        "com.google.chrome"
        | "com.google.chrome.beta"
        | "com.google.chrome.dev"
        | "com.google.chrome.canary"
        | "google-chrome"
        | "google-chrome-stable" => Some("Chrome"),
        "org.chromium.chromium" | "chromium" | "chromium-browser" => Some("Chromium"),
        "org.mozilla.firefox"
        | "org.mozilla.firefoxdeveloperedition"
        | "org.mozilla.nightly"
        | "firefox"
        | "firefox-esr" => Some("Firefox"),
        "com.brave.browser" | "brave-browser" => Some("Brave"),
        "company.thebrowser.browser" => Some("Arc"),
        "company.thebrowser.dia" => Some("Dia"),
        "ai.perplexity.comet" => Some("Comet"),
        "com.microsoft.edgemac" | "microsoft-edge" => Some("Edge"),
        "com.vivaldi.vivaldi" | "vivaldi-stable" | "vivaldi" => Some("Vivaldi"),
        "com.operasoftware.opera" | "opera" => Some("Opera"),
        "com.operasoftware.operagx" => Some("Opera GX"),
        "app.zen-browser.zen" => Some("Zen"),
        "com.kagi.kagimacos" => Some("Orion"),
        "com.duckduckgo.macos.browser" => Some("DuckDuckGo"),
        "io.gitlab.librewolf-community" | "librewolf" => Some("LibreWolf"),
        "net.waterfox.waterfox" | "waterfox" => Some("Waterfox"),
        "org.mozilla.floorp" | "floorp" => Some("Floorp"),
        "com.sigmaos.sigmaos.macos" => Some("SigmaOS"),
        // Editors & IDEs
        "com.microsoft.vscode"
        | "com.microsoft.vscodeinsiders"
        | "com.visualstudio.code"
        | "code"
        | "code-oss" => Some("VS Code"),
        "com.vscodium" | "com.vscodium.codium" | "codium" => Some("VSCodium"),
        "com.todesktop.230313mzl4w4u92" | "cursor" => Some("Cursor"),
        "com.exafunction.windsurf" | "com.exafunction.windsurfnext" | "windsurf" => {
            Some("Windsurf")
        }
        "com.google.antigravity" => Some("Antigravity"),
        "dev.kiro.desktop" => Some("Kiro"),
        "com.trae.app" => Some("Trae"),
        "com.apple.dt.xcode" => Some("Xcode"),
        "dev.zed.zed" | "dev.zed.zed-preview" | "dev.zed.zed-nightly" => Some("Zed"),
        "com.sublimetext.4" | "com.sublimetext.3" | "sublime_text" => Some("Sublime Text"),
        "com.panic.nova" => Some("Nova"),
        "com.barebones.bbedit" => Some("BBEdit"),
        "com.coteditor.coteditor" => Some("CotEditor"),
        "com.neovide.neovide" | "neovide" => Some("Neovide"),
        "com.jetbrains.intellij"
        | "com.jetbrains.intellij.ce"
        | "jetbrains-idea"
        | "jetbrains-idea-ce" => Some("IntelliJ IDEA"),
        "com.jetbrains.webstorm" | "jetbrains-webstorm" => Some("WebStorm"),
        "com.jetbrains.pycharm"
        | "com.jetbrains.pycharm.ce"
        | "jetbrains-pycharm"
        | "jetbrains-pycharm-ce" => Some("PyCharm"),
        "com.jetbrains.rustrover" | "jetbrains-rustrover" => Some("RustRover"),
        "com.jetbrains.goland" | "jetbrains-goland" => Some("GoLand"),
        "com.jetbrains.clion" | "jetbrains-clion" => Some("CLion"),
        "com.jetbrains.phpstorm" | "jetbrains-phpstorm" => Some("PhpStorm"),
        "com.jetbrains.rider" | "jetbrains-rider" => Some("Rider"),
        "com.jetbrains.rubymine" | "jetbrains-rubymine" => Some("RubyMine"),
        "com.jetbrains.datagrip" | "jetbrains-datagrip" => Some("DataGrip"),
        "com.jetbrains.fleet" | "jetbrains-fleet" => Some("Fleet"),
        "com.google.android.studio" | "android-studio" => Some("Android Studio"),
        // Terminals
        "com.apple.terminal" | "org.gnome.terminal" | "gnome-terminal" => Some("Terminal"),
        "com.mitchellh.ghostty" | "com.mitchellh.ghostty.debug" | "ghostty" => Some("Ghostty"),
        "com.googlecode.iterm2" => Some("iTerm2"),
        "dev.warp.warp-stable" | "dev.warp.warp-preview" | "warp-terminal" => Some("Warp"),
        "com.github.wez.wezterm" | "org.wezfurlong.wezterm" => Some("WezTerm"),
        "net.kovidgoyal.kitty" | "kitty" => Some("Kitty"),
        "org.alacritty" | "alacritty" => Some("Alacritty"),
        "co.zeit.hyper" | "hyper" => Some("Hyper"),
        "org.tabby" | "tabby" => Some("Tabby"),
        "com.termius-dmg.mac" => Some("Termius"),
        // Chat & meetings
        "com.tinyspeck.slackmacgap" | "com.slack.slack" | "slack" => Some("Slack"),
        "com.hnc.discord"
        | "com.hnc.discordptb"
        | "com.hnc.discordcanary"
        | "com.discordapp.discord"
        | "discord" => Some("Discord"),
        "com.microsoft.teams2" | "com.microsoft.teams" => Some("Microsoft Teams"),
        "com.apple.mobilesms" => Some("Messages"),
        "com.apple.facetime" => Some("FaceTime"),
        "net.whatsapp.whatsapp" => Some("WhatsApp"),
        "ru.keepcoder.telegram" | "org.telegram.desktop" | "telegramdesktop" => Some("Telegram"),
        "org.whispersystems.signal-desktop" | "org.signal.signal" | "signal" => Some("Signal"),
        "im.riot.app" | "element-desktop" => Some("Element"),
        "im.beeper.mac" | "beeper" => Some("Beeper"),
        "us.zoom.xos" | "us.zoom.zoom" | "zoom" => Some("Zoom"),
        "com.loom.desktop" => Some("Loom"),
        // AI & coding agents
        "com.anthropic.claudefordesktop" => Some("Claude"),
        "com.openai.chat" => Some("ChatGPT"),
        "com.openai.codex" => Some("Codex"),
        "com.openai.atlas" => Some("Atlas"),
        "ai.perplexity.mac" => Some("Perplexity"),
        "com.google.geminimacos" => Some("Gemini"),
        "com.t3tools.t3code" => Some("T3 Code"),
        "com.conductor.app" => Some("Conductor"),
        "ai.elementlabs.lmstudio" | "lm-studio" => Some("LM Studio"),
        "com.electron.ollama" => Some("Ollama"),
        "jan.ai.app" | "jan" => Some("Jan"),
        // Docs, notes, workspaces & dev tools
        "md.obsidian" | "md.obsidian.obsidian" | "obsidian" => Some("Obsidian"),
        "com.linear" => Some("Linear"),
        "notion.id" | "notion-app" => Some("Notion"),
        "com.cron.electron" => Some("Notion Calendar"),
        "com.apple.notes" => Some("Notes"),
        "net.shinyfrog.bear" => Some("Bear"),
        "com.lukilabs.lukiapp" => Some("Craft"),
        "com.electron.logseq" | "logseq" => Some("Logseq"),
        "com.culturedcode.thingsmac" => Some("Things"),
        "com.todoist.mac.todoist" => Some("Todoist"),
        "com.granola.app" => Some("Granola"),
        "com.raycast.macos" => Some("Raycast"),
        "com.apple.iwork.pages" => Some("Pages"),
        "com.apple.iwork.numbers" => Some("Numbers"),
        "com.apple.iwork.keynote" => Some("Keynote"),
        "com.apple.ical" => Some("Calendar"),
        "com.apple.preview" => Some("Preview"),
        "com.microsoft.word" => Some("Microsoft Word"),
        "com.microsoft.excel" => Some("Microsoft Excel"),
        "com.microsoft.powerpoint" => Some("Microsoft PowerPoint"),
        "com.tinyapp.tableplus" | "tableplus" => Some("TablePlus"),
        "at.eggerapps.postico2" | "at.eggerapps.postico" => Some("Postico"),
        "org.jkiss.dbeaver.core.product" | "dbeaver" => Some("DBeaver"),
        "com.sequel-ace.sequel-ace" => Some("Sequel Ace"),
        "com.mongodb.compass" => Some("MongoDB Compass"),
        "com.postmanlabs.mac" | "postman" => Some("Postman"),
        "com.insomnia.app" | "insomnia" => Some("Insomnia"),
        "com.usebruno.app" | "bruno" => Some("Bruno"),
        "com.proxyman.nsproxy" => Some("Proxyman"),
        "com.xk72.charles" => Some("Charles"),
        "org.wireshark.wireshark" | "wireshark" => Some("Wireshark"),
        "com.github.githubclient" | "github-desktop" => Some("GitHub Desktop"),
        "com.danpristupov.fork" => Some("Fork"),
        "com.fournova.tower3" => Some("Tower"),
        "com.axosoft.gitkraken" | "gitkraken" => Some("GitKraken"),
        "com.sublimemerge" | "sublime_merge" => Some("Sublime Merge"),
        "com.gitbutler.app" => Some("GitButler"),
        "com.docker.docker" | "docker-desktop" => Some("Docker Desktop"),
        "dev.kdrag0n.macvirt" => Some("OrbStack"),
        "io.podman_desktop.podmandesktop" | "podman-desktop" => Some("Podman Desktop"),
        // Design & creative
        "com.figma.desktop" | "figma-linux" => Some("Figma"),
        "com.bohemiancoding.sketch3" => Some("Sketch"),
        "com.framer.desktop" => Some("Framer"),
        "com.adobe.photoshop" => Some("Photoshop"),
        "com.adobe.illustrator" => Some("Illustrator"),
        "com.canva.canvadesktop" => Some("Canva"),
        "com.electron.realtimeboard" => Some("Miro"),
        "org.blenderfoundation.blender" | "blender" => Some("Blender"),
        "com.timpler.screenstudio" => Some("Screen Studio"),
        "com.blackmagic-design.davinciresolve" => Some("DaVinci Resolve"),
        // Mail & file managers
        "com.apple.mail" => Some("Mail"),
        "com.microsoft.outlook" => Some("Outlook"),
        "com.superhuman.electron" => Some("Superhuman"),
        "com.mimestream.mimestream" => Some("Mimestream"),
        "com.readdle.smartemail-mac" | "com.readdle.sparkdesktop" => Some("Spark"),
        "ch.protonmail.desktop" => Some("Proton Mail"),
        "org.mozilla.thunderbird" | "thunderbird" => Some("Thunderbird"),
        "com.apple.finder" => Some("Finder"),
        "com.binarynights.forklift" => Some("ForkLift"),
        "com.panic.transmit" => Some("Transmit"),
        _ => None,
    }
}

fn is_reverse_dns(lower: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "com.", "org.", "net.", "io.", "dev.", "app.", "me.", "md.", "ai.", "ru.", "sh.",
        "company.",
    ];
    lower.matches('.').count() >= 2 && PREFIXES.iter().any(|p| lower.starts_with(p))
}

fn reverse_dns_label(raw: &str) -> Option<String> {
    const GENERIC: &[&str] = &[
        "desktop",
        "app",
        "application",
        "browser",
        "stable",
        "mac",
        "macos",
        "client",
    ];
    let segs: Vec<&str> = raw.split('.').filter(|seg| !seg.is_empty()).collect();
    let picked = segs
        .iter()
        .rev()
        .find(|seg| !GENERIC.contains(&seg.to_ascii_lowercase().as_str()))
        .or_else(|| segs.last())?;
    let clean = picked.trim();
    if clean.is_empty() {
        return None;
    }
    if clean.chars().all(|c| !c.is_uppercase()) {
        Some(capitalize_first(clean))
    } else {
        Some(clean.to_owned())
    }
}

fn is_agent_reply_snippet(snippet: &str) -> bool {
    let trimmed = snippet.trim_start();
    [
        "Claude",
        "Codex",
        "Cursor",
        "Gemini",
        "OpenCode",
        "Amp",
        "Cline",
        "Continue",
        "Copilot",
        "Droid",
        "Goose",
        "Kilo Code",
        "Pi",
        "Roo Code",
    ]
    .iter()
    .any(|label| {
        trimmed
            .strip_prefix(label)
            .is_some_and(|s| s.starts_with(": "))
    })
}

fn derive_title(cluster: &[ParsedHit<'_>], apps: &[String]) -> String {
    let best = cluster
        .iter()
        .filter_map(|entry| {
            let candidate = clean_title_from_snippet(&entry.hit.snippet, entry.app.as_deref());
            if candidate.is_empty() {
                return None;
            }
            let is_reply = matches!(
                entry.hit.feeder,
                Feeder::Transcript | Feeder::Codex | Feeder::Cursor
            ) && is_agent_reply_snippet(&entry.hit.snippet);
            let score = title_score(entry.hit.feeder, &candidate, is_reply);
            Some((score, entry.unix_ns, entry.hit.id.as_str(), candidate))
        })
        .max_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(b.2))
        });

    match best {
        Some((_, _, _, title)) => title,
        None => match apps.first() {
            Some(app) => format!("Activity in {app}"),
            None => "Untitled moment".to_owned(),
        },
    }
}

fn title_score(feeder: Feeder, candidate: &str, is_agent_reply: bool) -> i32 {
    let base = match feeder {
        Feeder::Note => 50,
        Feeder::Git => 48,
        Feeder::Transcript | Feeder::Codex | Feeder::Cursor => {
            if is_agent_reply {
                36
            } else {
                45
            }
        }
        Feeder::Window => 42,
        Feeder::Shell => 25,
    };
    let len = candidate.chars().count();
    let length_bonus = if (12..=MAX_TITLE_CHARS).contains(&len) {
        15
    } else if len >= 4 {
        5
    } else {
        0
    };
    base + length_bonus
}

/// Cleans a snippet's strongest line into a calm sentence-case title, stripping
/// chrome, PIDs, commit hashes, markdown headings, and trailing ellipsis clutter.
pub fn clean_title_from_snippet(snippet: &str, app_label: Option<&str>) -> String {
    let lines: Vec<String> = snippet
        .lines()
        .map(collapse_clean)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let picked = lines
        .iter()
        .find(|line| !is_bare_url(line))
        .unwrap_or(&lines[0]);

    let mut s = strip_leading_markers(picked);
    s = strip_leading_commit_hash(&s);
    s = strip_embedded_noise(&s);
    s = trim_trailing_clutter(&s);
    s = strip_trailing_chrome(&s, app_label);
    s = trim_trailing_clutter(&s);
    s = collapse_clean(&s);
    s = trim_trailing_clutter(&s);
    if s.is_empty() {
        return String::new();
    }
    s = sentence_case(&s);
    cap_clean(&s, MAX_TITLE_CHARS)
}

fn is_bare_url(line: &str) -> bool {
    (line.starts_with("https://") || line.starts_with("http://")) && !line.contains(' ')
}

fn strip_leading_markers(line: &str) -> String {
    let mut s = line.trim();
    loop {
        let next = if let Some(rest) = s.strip_prefix('#') {
            let trimmed = rest.trim_start_matches('#');
            trimmed.strip_prefix(' ').map(str::trim_start)
        } else {
            s.strip_prefix("- ")
                .or_else(|| s.strip_prefix("* "))
                .or_else(|| s.strip_prefix("• "))
                .or_else(|| s.strip_prefix("Claude: "))
                .or_else(|| s.strip_prefix("Codex: "))
                .or_else(|| s.strip_prefix("Cursor: "))
                .map(str::trim_start)
        };
        match next {
            Some(rest) if !rest.is_empty() => s = rest,
            _ => break,
        }
    }
    s.to_owned()
}

/// Strips a leading standalone git SHA like `0a71bea Fix auth` or `0a71bea: Fix auth`.
fn strip_leading_commit_hash(line: &str) -> String {
    let trimmed = line.trim_start();
    let Some(split) = trimmed.find([' ', ':']) else {
        return trimmed.to_owned();
    };
    let head = &trimmed[..split];
    if is_hex_hash(head) {
        let rest = trimmed[split..].trim_start_matches([':', ' ', '-', '—', '–']);
        if !rest.is_empty() {
            return rest.to_owned();
        }
    }
    trimmed.to_owned()
}

/// Strips inline/trailing PID tokens and bracketed commit hashes.
fn strip_embedded_noise(line: &str) -> String {
    let mut out = strip_bracketed_noise(line, '(', ')');
    out = strip_bracketed_noise(&out, '[', ']');
    // Drop standalone `pid=1234` or `pid:1234` tokens.
    let kept: Vec<&str> = out
        .split_whitespace()
        .filter(|tok| !is_pid_kv(tok))
        .collect();
    kept.join(" ")
}

fn strip_bracketed_noise(input: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len_utf8()..];
        let Some(end) = after_open.find(close) else {
            out.push(open);
            out.push_str(after_open);
            return out;
        };
        let inside = after_open[..end].trim();
        let noisy = is_pid_phrase(inside) || is_hex_hash(inside);
        if !noisy {
            out.push(open);
            out.push_str(&after_open[..end]);
            out.push(close);
        }
        rest = &after_open[end + close.len_utf8()..];
    }
    out.push_str(rest);
    out
}

fn strip_trailing_pid(input: &str) -> String {
    let cleaned = strip_bracketed_noise(input, '[', ']');
    let cleaned = strip_bracketed_noise(&cleaned, '(', ')');
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_pid_phrase(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower.bytes().all(|b| b.is_ascii_digit()) {
        return lower.len() >= 2;
    }
    if let Some(rest) = lower.strip_prefix("pid") {
        let rest = rest.trim_start_matches([':', '=', ' ']);
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn is_pid_kv(tok: &str) -> bool {
    let lower = tok
        .trim_matches(|c: char| matches!(c, ',' | ';' | '.'))
        .to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("pid=")
        .or_else(|| lower.strip_prefix("pid:"))
    {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Standalone 7..=40 hex hash containing at least one digit (avoids English hex-letter words).
fn is_hex_hash(s: &str) -> bool {
    let s = s.trim();
    (7..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_hexdigit())
        && s.bytes().any(|b| b.is_ascii_digit())
}

fn strip_trailing_chrome(line: &str, app_label: Option<&str>) -> String {
    const SEPS: &[&str] = &[" — ", " – ", " - ", " | "];
    let mut cur = line.trim().to_owned();
    loop {
        let best = SEPS
            .iter()
            .filter_map(|sep| cur.rfind(sep).map(|idx| (idx, *sep)))
            .max_by_key(|(idx, _)| *idx);
        let Some((idx, sep)) = best else {
            break;
        };
        let prefix = cur[..idx].trim();
        let suffix = cur[idx + sep.len()..].trim();
        if !prefix.is_empty() && is_chrome_suffix(suffix, app_label) {
            cur = prefix.to_owned();
        } else {
            break;
        }
    }
    cur
}

fn is_chrome_suffix(suffix: &str, app_label: Option<&str>) -> bool {
    const CHROME_APPS: &[&str] = &[
        "google chrome",
        "chrome",
        "chromium",
        "mozilla firefox",
        "firefox",
        "safari",
        "arc",
        "dia",
        "brave",
        "brave browser",
        "microsoft edge",
        "edge",
        "vivaldi",
        "opera",
        "zen browser",
        "orion",
        "visual studio code",
        "vs code",
        "cursor",
        "windsurf",
        "antigravity",
        "intellij idea",
        "webstorm",
        "pycharm",
        "rustrover",
        "goland",
        "clion",
        "android studio",
        "sublime text",
        "ghostty",
        "terminal",
        "iterm2",
        "warp",
        "wezterm",
        "kitty",
        "alacritty",
        "slack",
        "discord",
        "microsoft teams",
        "figma",
        "sketch",
        "framer",
        "linear",
        "notion",
        "obsidian",
        "craft",
        "bear",
        "xcode",
        "zed",
        "postman",
        "insomnia",
        "bruno",
        "tableplus",
        "dbeaver",
        "docker desktop",
        "orbstack",
        "github desktop",
        "fork",
        "tower",
        "superhuman",
        "mimestream",
        "outlook",
    ];
    let lower = suffix.to_ascii_lowercase();
    if let Some(app) = app_label
        && lower == app.to_ascii_lowercase()
    {
        return true;
    }
    if CHROME_APPS.contains(&lower.as_str()) {
        return true;
    }
    is_terminal_size(&lower)
}

fn is_terminal_size(s: &str) -> bool {
    let mut parts = s.split(['×', 'x']);
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !a.is_empty()
        && !b.is_empty()
        && a.bytes().all(|c| c.is_ascii_digit())
        && b.bytes().all(|c| c.is_ascii_digit())
}

fn trim_trailing_clutter(s: &str) -> String {
    let mut cur = s.trim();
    loop {
        let next = cur
            .trim_end()
            .trim_end_matches('…')
            .trim_end_matches("...")
            .trim_end_matches([':', '-', '—', '–', '|', ';']);
        if next.len() == cur.len() {
            break;
        }
        cur = next.trim_end();
    }
    cur.to_owned()
}

fn sentence_case(s: &str) -> String {
    let alpha_count = s.chars().filter(|c| c.is_alphabetic()).count();
    let words_with_alpha = s
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphabetic()))
        .count();
    let all_upper =
        alpha_count >= 8 && words_with_alpha >= 2 && s.chars().all(|c| !c.is_lowercase());
    if all_upper {
        let mut chars = s.chars();
        let Some(first) = chars.next() else {
            return String::new();
        };
        let mut out: String = first.to_uppercase().collect();
        out.push_str(&chars.as_str().to_lowercase());
        out
    } else {
        capitalize_first(s)
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if first.is_lowercase() {
        let mut out: String = first.to_uppercase().collect();
        out.push_str(chars.as_str());
        out
    } else {
        s.to_owned()
    }
}

fn cap_clean(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max_chars).collect();
    let trimmed = match cut.rfind(char::is_whitespace) {
        Some(idx) if cut[..idx].chars().count() > max_chars / 2 => &cut[..idx],
        _ => cut.as_str(),
    };
    trim_trailing_clutter(trimmed)
}

fn collapse_clean(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: &str, at: &str, feeder: Feeder, locator: Option<&str>, snippet: &str) -> Hit {
        Hit {
            id: id.into(),
            feeder,
            reference: None,
            locator: locator.map(str::to_owned),
            at: at.into(),
            snippet: snippet.into(),
            image: None,
            near_duplicate_of: None,
        }
    }

    #[test]
    fn adaptive_gap_clusters_12m_and_20m_same_app_without_fixed_buckets() {
        let now = OffsetDateTime::parse("2026-10-08T16:00:00Z", &Rfc3339).unwrap();
        let utc = |_: i64| UtcOffset::UTC;

        // Crosses the 14:15 clock mark (14:10 -> 14:21 = 11 min, different apps -> same moment!)
        // Then 14:21 -> 14:38 = 17 min, SAME lead app ("fatfish") -> still same moment!
        // Then 14:38 -> 14:52 = 14 min, DIFFERENT app ("Site") -> splits into new moment!
        // Then 14:52 -> 15:15 = 23 min, SAME app ("Site") -> splits (> 20 min)!
        let hits = [
            hit(
                "id-4",
                "2026-10-08T15:15:00Z",
                Feeder::Git,
                Some("Site"),
                "Update landing copy",
            ),
            hit(
                "id-3",
                "2026-10-08T14:52:00Z",
                Feeder::Window,
                Some("Site"),
                "Site preview — Firefox",
            ),
            hit(
                "id-2",
                "2026-10-08T14:38:00Z",
                Feeder::Git,
                Some("fatfish"),
                "Fix moments clustering",
            ),
            hit(
                "id-1",
                "2026-10-08T14:21:00Z",
                Feeder::Window,
                Some("org.mozilla.firefox"),
                "Release notes — Mozilla Firefox",
            ),
            hit(
                "id-0",
                "2026-10-08T14:10:00Z",
                Feeder::Note,
                Some("/Users/me/src/fatfish"),
                "start adaptive moments grouping",
            ),
        ];

        let moments = group_moments(&hits, now, &utc);
        assert_eq!(moments.len(), 3);

        // Newest moment first.
        assert_eq!(moments[0].started_at, "2026-10-08T15:15:00Z");
        assert_eq!(moments[0].ended_at, "2026-10-08T15:15:00Z");
        assert_eq!(moments[0].display_time, "15:15");
        assert_eq!(moments[0].day, "Today");
        assert_eq!(moments[0].apps, ["Site"]);
        assert_eq!(moments[0].item_ids, ["id-4"]);
        assert!(!moments[0].has_image);

        assert_eq!(moments[1].started_at, "2026-10-08T14:52:00Z");
        assert_eq!(moments[1].display_time, "14:52");
        assert_eq!(moments[1].title, "Site preview");
        assert_eq!(moments[1].item_ids, ["id-3"]);

        // First chronological moment spans 14:10 -> 14:38 across 14:15 clock mark!
        assert_eq!(moments[2].started_at, "2026-10-08T14:10:00Z");
        assert_eq!(moments[2].ended_at, "2026-10-08T14:38:00Z");
        assert_eq!(moments[2].display_time, "14:38");
        assert_eq!(moments[2].apps, ["fatfish", "Firefox"]);
        assert_eq!(moments[2].item_ids, ["id-0", "id-1", "id-2"]);
        assert_eq!(moments[2].title, "Start adaptive moments grouping");
    }

    #[test]
    fn splits_cleanly_across_local_day_boundaries_and_formats_day_headers() {
        let now = OffsetDateTime::parse("2026-10-08T08:00:00Z", &Rfc3339).unwrap();
        let cest = |_: i64| UtcOffset::from_hms(2, 0, 0).unwrap();

        // 2026-10-07T21:55Z is 23:55 Oct 7 CEST; 2026-10-07T22:02Z is 00:02 Oct 8 CEST.
        // Only 7 minutes apart, same app, yet MUST split across local midnight!
        let hits = [
            hit(
                "today",
                "2026-10-07T22:02:00Z",
                Feeder::Git,
                Some("fatfish"),
                "Midnight follow-up",
            ),
            hit(
                "yday",
                "2026-10-07T21:55:00Z",
                Feeder::Git,
                Some("fatfish"),
                "Late evening commit",
            ),
            hit(
                "older",
                "2026-10-05T10:30:00Z",
                Feeder::Note,
                Some("fatfish"),
                "Earlier design note",
            ),
        ];

        let moments = group_moments(&hits, now, &cest);
        assert_eq!(moments.len(), 3);
        assert_eq!(moments[0].day, "Today");
        assert_eq!(moments[0].display_time, "00:02");
        assert_eq!(moments[1].day, "Yesterday");
        assert_eq!(moments[1].display_time, "Oct 7 23:55");
        assert_eq!(moments[2].day, "Oct 5");
        assert_eq!(moments[2].display_time, "Oct 5 12:30");
    }

    #[test]
    fn stacks_up_to_three_deduped_cleaned_apps_in_order_of_presence() {
        let now = OffsetDateTime::parse("2026-10-08T12:00:00Z", &Rfc3339).unwrap();
        let utc = |_: i64| UtcOffset::UTC;

        let hits = [
            hit(
                "1",
                "2026-10-08T10:00:00Z",
                Feeder::Window,
                Some("com.apple.Safari [4321]"),
                "Docs",
            ),
            hit(
                "2",
                "2026-10-08T10:02:00Z",
                Feeder::Window,
                Some("org.mozilla.firefox"),
                "Issue",
            ),
            hit(
                "3",
                "2026-10-08T10:03:00Z",
                Feeder::Window,
                Some("Safari"),
                "Another tab",
            ),
            hit(
                "4",
                "2026-10-08T10:04:00Z",
                Feeder::Git,
                Some("/Users/dev/work/fatfish"),
                "Add test",
            ),
            hit(
                "5",
                "2026-10-08T10:05:00Z",
                Feeder::Window,
                Some("com.figma.Desktop"),
                "Canvas",
            ),
        ];

        let moments = group_moments(&hits, now, &utc);
        assert_eq!(moments.len(), 1);
        assert_eq!(moments[0].apps, ["Safari", "Firefox", "fatfish"]);
    }

    #[test]
    fn moment_id_is_deterministic_and_invariant_to_input_order() {
        let now = OffsetDateTime::parse("2026-10-08T12:00:00Z", &Rfc3339).unwrap();
        let utc = |_: i64| UtcOffset::UTC;

        let a = || {
            hit(
                "bbb",
                "2026-10-08T10:00:00Z",
                Feeder::Note,
                Some("fatfish"),
                "First",
            )
        };
        let b = || {
            hit(
                "aaa",
                "2026-10-08T10:05:00Z",
                Feeder::Git,
                Some("fatfish"),
                "Second",
            )
        };

        let m1 = group_moments(&[a(), b()], now, &utc);
        let m2 = group_moments(&[b(), a()], now, &utc);
        assert_eq!(m1.len(), 1);
        assert_eq!(m1[0].id, m2[0].id);
        assert_eq!(m1[0].id.len(), 16);
        assert!(m1[0].id.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn cleans_titles_of_chrome_pids_hashes_ellipsis_and_all_caps() {
        assert_eq!(
            clean_title_from_snippet(
                "## 0a71bea9 fix auth token refresh [pid 9876] — Google Chrome...",
                Some("Chrome")
            ),
            "Fix auth token refresh"
        );
        assert_eq!(
            clean_title_from_snippet("RELEASE CHECKLIST — Mozilla Firefox…", Some("Firefox")),
            "Release checklist"
        );
        assert_eq!(
            clean_title_from_snippet("fatfish — claude — 80×24 — Ghostty", Some("Ghostty")),
            "Fatfish — claude"
        );
        assert_eq!(
            clean_title_from_snippet("https://example.com/a\nActual page title (12345)", None),
            "Actual page title"
        );
        // Normal English words that happen to contain a-f letters are never stripped as hashes.
        assert_eq!(
            clean_title_from_snippet("decaded facade check", None),
            "Decaded facade check"
        );
    }

    #[test]
    fn clean_app_label_strips_bundles_paths_and_pids() {
        assert_eq!(
            clean_app_label("com.google.Chrome").as_deref(),
            Some("Chrome")
        );
        assert_eq!(
            clean_app_label("org.fatfish.Fixture").as_deref(),
            Some("Fixture")
        );
        assert_eq!(
            clean_app_label("org.telegram.desktop").as_deref(),
            Some("Telegram")
        );
        assert_eq!(
            clean_app_label("/Users/k/src/fatfish/").as_deref(),
            Some("fatfish")
        );
        assert_eq!(
            clean_app_label("Firefox (pid 4421)").as_deref(),
            Some("Firefox")
        );
        assert_eq!(clean_app_label("   "), None);
    }

    #[test]
    fn exact_gap_boundaries_empty_input_and_long_title_truncation() {
        let now = OffsetDateTime::parse("2026-10-08T16:00:00Z", &Rfc3339).unwrap();
        let utc = |_: i64| UtcOffset::UTC;

        assert!(group_moments(&[], now, &utc).is_empty());

        // Exact 12m00s gap across different apps stays together; 12m01s splits.
        let join_12 = [
            hit(
                "a",
                "2026-10-08T10:00:00Z",
                Feeder::Note,
                Some("fatfish"),
                "Start work",
            ),
            hit(
                "b",
                "2026-10-08T10:12:00Z",
                Feeder::Window,
                Some("Firefox"),
                "Check docs",
            ),
        ];
        assert_eq!(group_moments(&join_12, now, &utc).len(), 1);
        let split_12 = [
            hit(
                "a",
                "2026-10-08T10:00:00Z",
                Feeder::Note,
                Some("fatfish"),
                "Start work",
            ),
            hit(
                "b",
                "2026-10-08T10:12:01Z",
                Feeder::Window,
                Some("Firefox"),
                "Check docs",
            ),
        ];
        assert_eq!(group_moments(&split_12, now, &utc).len(), 2);

        // Exact 20m00s gap with same lead app stays together; 20m01s splits.
        let join_20 = [
            hit(
                "a",
                "2026-10-08T10:00:00Z",
                Feeder::Git,
                Some("fatfish"),
                "First commit",
            ),
            hit(
                "b",
                "2026-10-08T10:20:00Z",
                Feeder::Git,
                Some("fatfish"),
                "Second commit",
            ),
        ];
        assert_eq!(group_moments(&join_20, now, &utc).len(), 1);
        let split_20 = [
            hit(
                "a",
                "2026-10-08T10:00:00Z",
                Feeder::Git,
                Some("fatfish"),
                "First commit",
            ),
            hit(
                "b",
                "2026-10-08T10:20:01Z",
                Feeder::Git,
                Some("fatfish"),
                "Second commit",
            ),
        ];
        assert_eq!(group_moments(&split_20, now, &utc).len(), 2);

        // Empty snippet falls back calmly; long titles cap at word boundary without ellipsis.
        let fallback = [
            hit(
                "e1",
                "2026-10-08T11:00:00Z",
                Feeder::Window,
                Some("Firefox"),
                "   ",
            ),
            hit("e2", "2026-10-08T12:00:00Z", Feeder::Note, None, ""),
        ];
        let grouped = group_moments(&fallback, now, &utc);
        assert_eq!(grouped[0].title, "Untitled moment");
        assert_eq!(grouped[1].title, "Activity in Firefox");

        let long = "Implement deterministic adaptive clustering and calm sentence-case titling across local day boundaries for the recent timeline";
        let capped = clean_title_from_snippet(long, None);
        assert!(capped.chars().count() <= MAX_TITLE_CHARS);
        assert!(!capped.ends_with("..."));
        assert!(!capped.ends_with('…'));

        // Non-ASCII multi-byte locators never panic on suffix check.
        assert_eq!(clean_app_label("日本語"), Some("日本語".to_owned()));
        assert_eq!(clean_app_label("aé🎂"), Some("aé🎂".to_owned()));
        assert_eq!(clean_app_label("日本語.app"), Some("日本語".to_owned()));

        // Placeholder/feeder locators never leak as human app labels.
        for raw in ["window", "git", "note", "notes", "transcript", "-"] {
            assert_eq!(clean_app_label(raw), None, "feeder word leaked: {raw}");
        }

        // Real has_image propagates from records.
        let with_img = [(
            hit(
                "img1",
                "2026-10-08T13:00:00Z",
                Feeder::Window,
                Some("Firefox"),
                "Checkout screen",
            ),
            true,
        )];
        let grouped_img = group_moments_with_images(&with_img, now, &utc);
        assert!(grouped_img[0].has_image);

        // Short acronyms are preserved cleanly.
        assert_eq!(sentence_case("PR #312"), "PR #312");
        assert_eq!(sentence_case("ABC-30"), "ABC-30");
        assert_eq!(sentence_case("SSH"), "SSH");
        assert_eq!(
            sentence_case("FIX BROKEN AUTH TOKEN"),
            "Fix broken auth token"
        );
    }

    #[test]
    fn tag_near_duplicates_marks_newer_near_dups_against_earlier_canonical_per_moment() {
        let now = OffsetDateTime::parse("2026-10-08T16:00:00Z", &Rfc3339).unwrap();
        let utc = |_: i64| UtcOffset::UTC;
        let base = TiledDhash([0x1234_5678_9abc_def0; 16]);
        let mut near1 = base;
        near1.0[0] ^= 0b11; // 2/1024 = 0.002 <= NEAR_DUPLICATE_DISTANCE
        let mut near2 = base;
        near2.0[1] ^= 0b111; // 3/1024 = 0.0029 <= NEAR_DUPLICATE_DISTANCE
        let distinct = TiledDhash([0xfedc_ba98_7654_3210; 16]);

        let mut items = vec![
            hit(
                "m1-a",
                "2026-10-08T10:00:00Z",
                Feeder::Window,
                Some("Editor"),
                "Editor base",
            ),
            hit(
                "m1-b",
                "2026-10-08T10:02:00Z",
                Feeder::Window,
                Some("Editor"),
                "Editor caret blink",
            ),
            hit(
                "m1-c",
                "2026-10-08T10:03:00Z",
                Feeder::Window,
                Some("Browser"),
                "Browser distinct",
            ),
            hit(
                "m1-d",
                "2026-10-08T10:04:00Z",
                Feeder::Window,
                Some("Editor"),
                "Editor 1-line edit",
            ),
            // Separate moment > 30 min later with same image must NOT cross-tag to m1-a!
            hit(
                "m2-a",
                "2026-10-08T11:00:00Z",
                Feeder::Window,
                Some("Editor"),
                "Later moment editor base",
            ),
        ];
        let moments = group_moments(&items, now, &utc);
        assert_eq!(moments.len(), 2);

        let mut dhashes = HashMap::new();
        dhashes.insert("m1-a".to_owned(), base);
        dhashes.insert("m1-b".to_owned(), near1);
        dhashes.insert("m1-c".to_owned(), distinct);
        dhashes.insert("m1-d".to_owned(), near2);
        dhashes.insert("m2-a".to_owned(), base);

        tag_near_duplicates(&moments, &mut items, &dhashes, &HashMap::new());
        let by_id = |id: &str| items.iter().find(|h| h.id == id).unwrap();
        assert_eq!(by_id("m1-a").near_duplicate_of, None);
        assert_eq!(by_id("m1-b").near_duplicate_of.as_deref(), Some("m1-a"));
        assert_eq!(by_id("m1-c").near_duplicate_of, None);
        // Stacks onto canonical m1-a rather than chaining m1-d -> m1-b -> m1-a.
        assert_eq!(by_id("m1-d").near_duplicate_of.as_deref(), Some("m1-a"));
        assert_eq!(by_id("m2-a").near_duplicate_of, None);
    }
}
