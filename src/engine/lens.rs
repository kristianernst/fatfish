//! A window capture's text, from the front window's accessibility tree as the fatfish app sends
//! it: `{"v":1,"app":NAME,"bundle":ID,"nodes":[{"depth":0,"role":"AXWindow",...},...]}`, nodes
//! in document order, flat, each with its depth and its non-empty `subrole`, `title`,
//! `description`, `value`, `url` and `selected`. What is content depends on the kind of app
//! (`APPS`): a browser keeps its page, a terminal the end of its text, an editor the open file,
//! a notes or document app the document, a chat the open conversation, mail the open message,
//! Finder the folder's file names. Sidebars listing other documents, chats or folders stay out,
//! and toolbars, tab strips, menus and controls are never content. The text reads like markdown:
//! sentences rejoined across inline links, `## ` headings, `[text](url)` links, image alt text,
//! and labels that carry data the visible text doesn't.

use serde::Deserialize;
use zeroize::Zeroizing;

use super::{Line, Reject, looks_secret};
use crate::appshot::AxNode as Node;
use crate::appshot::redact::check_window_exclusion_with_app;
use crate::ids::Feeder;

/// Text kept, so the item stays under ingest's 32 KiB with room for the head lines.
const MAX_TEXT: usize = 30 * 1024;
/// Subtrees that are never content.
const CHROME: [&str; 5] = [
    "AXToolbar",
    "AXTabGroup",
    "AXMenuBar",
    "AXMenu",
    "AXScrollBar",
];
/// Controls: a label names an action and a value is state, neither is content.
const CONTROLS: [&str; 8] = [
    "AXButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXRadioButton",
    "AXCheckBox",
    "AXSlider",
    "AXIncrementor",
    "AXDisclosureTriangle",
];
/// Non-content landmark subtrees dropped when reading without sidebars.
const SKIP_LANDMARKS: [&str; 5] = [
    "AXLandmarkNavigation",
    "AXLandmarkBanner",
    "AXLandmarkContentInfo",
    "AXLandmarkComplementary",
    "AXLandmarkSearch",
];

/// Which part of a window is content, by the kind of app it is.
#[derive(Clone, Copy)]
enum Kind {
    /// The web area holding the most text, under its title and URL. Any app not in `APPS` reads
    /// this way, from its whole window when it has no web area.
    Page,
    /// The largest text area (else the window), its end kept (newest last), under the title,
    /// led by a coding agent's name when the title names one (`AGENTS`).
    Terminal,
    /// The largest text area as a fenced code block (else nothing), under "<file> — <project>";
    /// with focus in a pane beside it (a chat or agent panel), that pane read like `Agent`.
    Editor,
    /// The smallest subtree holding every text area (a note's body, a block editor's blocks),
    /// else the window, without sidebars, under the title or the document's first line.
    Document,
    /// Structured workspace / developer tool (DB clients, API clients, Git GUIs, containers,
    /// spreadsheets, calendars, issue trackers): main pane without nav sidebars, under the title.
    Workspace,
    /// The window without sidebars, its end kept (newest last), under the title.
    Chat,
    /// A chat with a coding or AI agent: like `Chat`, with a blank line before each speaker's
    /// label ("You said:"), under the page's title, the window's, or the first other heading.
    Agent,
    /// The window without sidebars, under the message's first heading (its subject) or the title.
    Mail,
    /// The names in the window's last list, one per line, under the folder's name.
    Finder,
    /// A design file's page, top layers, selected layer, labelled fields and comments, under
    /// the file's name. The canvas has no text of its own, so nothing else is said.
    Design,
}

/// Apps by bundle id: the Mac's, then the Linux walker's (Flatpak or Snap id, desktop-file id,
/// else the lowercased X11 class). Browsers read like any unlisted app; they are here to say so.
const APPS: [(Kind, &[&str]); 10] = [
    (
        Kind::Page,
        &[
            "com.google.Chrome",
            "com.google.Chrome.beta",
            "com.google.Chrome.dev",
            "com.google.Chrome.canary",
            "com.apple.Safari",
            "com.apple.SafariTechnologyPreview",
            "company.thebrowser.Browser",
            "company.thebrowser.dia",
            "ai.perplexity.comet",
            "com.microsoft.edgemac",
            "com.microsoft.edgemac.Beta",
            "com.microsoft.edgemac.Dev",
            "com.microsoft.edgemac.Canary",
            "com.brave.Browser",
            "com.brave.Browser.beta",
            "com.brave.Browser.nightly",
            "org.mozilla.firefox",
            "org.mozilla.firefoxdeveloperedition",
            "org.mozilla.firefoxbeta",
            "org.mozilla.nightly",
            "io.gitlab.librewolf-community",
            "net.mullvad.mullvadbrowser",
            "net.waterfox.waterfox",
            "org.mozilla.floorp",
            "com.duckduckgo.macos.browser",
            "app.zen-browser.zen",
            "com.kagi.kagimacos",
            "com.vivaldi.Vivaldi",
            "com.operasoftware.Opera",
            "com.operasoftware.OperaGX",
            "com.operasoftware.OperaAir",
            "com.sigmaos.sigmaos.macos",
            "io.wavebox.wavebox",
            "com.pushplaylabs.sidekick",
            "net.imput.helium",
            "com.electron.min",
            "google-chrome",
            "google-chrome-stable",
            "google-chrome-beta",
            "google-chrome-unstable",
            "chromium",
            "chromium-browser",
            "org.chromium.Chromium",
            "firefox",
            "firefox-esr",
            "librewolf",
            "waterfox",
            "floorp",
            "brave-browser",
            "microsoft-edge",
            "vivaldi-stable",
            "vivaldi",
            "opera",
            "org.gnome.Epiphany",
            "epiphany",
            "org.kde.falkon",
            "falkon",
            "qutebrowser",
        ],
    ),
    (
        Kind::Terminal,
        &[
            "com.apple.Terminal",
            "com.mitchellh.ghostty",
            "com.mitchellh.ghostty.debug",
            "com.googlecode.iterm2",
            "dev.warp.Warp-Stable",
            "dev.warp.Warp-Preview",
            "com.github.wez.wezterm",
            "net.kovidgoyal.kitty",
            "org.alacritty",
            "co.zeit.hyper",
            "org.tabby",
            "com.raphaelamorim.rio",
            "dev.commandline.waveterm",
            "org.contourterminal.Contour",
            "com.termius-dmg.mac",
            "io.codinn.CoreShell",
            "com.panic.Prompt3",
            "com.lemonmojo.RoyalTSX.App",
            "com.vandyke.SecureCRT",
            "org.gnome.Terminal",
            "gnome-terminal",
            "org.gnome.Console",
            "kgx",
            "org.gnome.Ptyxis",
            "ptyxis",
            "org.kde.konsole",
            "konsole",
            "org.wezfurlong.wezterm",
            "kitty",
            "alacritty",
            "foot",
            "xterm",
            "uxterm",
            "xfce4-terminal",
            "com.gexperts.Tilix",
            "tilix",
            "terminator",
            "guake",
            "yakuake",
            "terminology",
            "sakura",
            "mate-terminal",
            "lxterminal",
            "st",
            "urxvt",
            "ghostty",
            "warp-terminal",
            "tabby",
            "hyper",
        ],
    ),
    (
        Kind::Editor,
        &[
            "com.microsoft.VSCode",
            "com.microsoft.VSCodeInsiders",
            "com.microsoft.VSCodeExploration",
            "com.todesktop.230313mzl4w4u92", // Cursor
            "com.exafunction.windsurf",
            "com.exafunction.windsurfNext",
            "com.google.antigravity",
            "com.vscodium",
            "dev.kiro.desktop",
            "com.trae.app",
            "com.pearai.app",
            "com.voideditor.code",
            "co.posit.positron",
            "com.apple.dt.Xcode",
            "dev.zed.Zed",
            "dev.zed.Zed-Preview",
            "dev.zed.Zed-Nightly",
            "com.sublimetext.4",
            "com.sublimetext.3",
            "com.panic.Nova",
            "com.barebones.bbedit",
            "com.coteditor.CotEditor",
            "austincondiff.CodeEdit",
            "com.neovide.neovide",
            "org.vim.MacVim",
            "com.qvacua.VimR",
            "org.gnu.Emacs",
            "dev.lapce.Lapce",
            "com.jetbrains.intellij",
            "com.jetbrains.intellij.ce",
            "com.jetbrains.WebStorm",
            "com.jetbrains.pycharm",
            "com.jetbrains.pycharm.ce",
            "com.jetbrains.rustrover",
            "com.jetbrains.goland",
            "com.jetbrains.CLion",
            "com.jetbrains.PhpStorm",
            "com.jetbrains.rider",
            "com.jetbrains.rubymine",
            "com.jetbrains.datagrip",
            "com.jetbrains.fleet",
            "com.jetbrains.AppCode",
            "com.jetbrains.Aqua",
            "com.jetbrains.Writerside",
            "com.jetbrains.dataspell",
            "com.google.android.studio",
            "com.rstudio.desktop",
            "org.spyder-ide.Spyder",
            "org.eclipse.platform.ide",
            "cc.arduino.IDE2",
            "com.macromates.TextMate",
            "dev.pulsar-edit.pulsar",
            "org.jupyter.jupyterlab-desktop",
            "org.qt-project.qtcreator",
            "org.godotengine.godot",
            "com.unity3d.UnityEditor5.x",
            "code",
            "code-oss",
            "com.visualstudio.code",
            "cursor",
            "windsurf",
            "codium",
            "com.vscodium.codium",
            "dev.zed.zed",
            "sublime_text",
            "neovide",
            "emacs",
            "gvim",
            "lapce",
            "jetbrains-idea",
            "jetbrains-idea-ce",
            "jetbrains-webstorm",
            "jetbrains-pycharm",
            "jetbrains-pycharm-ce",
            "jetbrains-rustrover",
            "jetbrains-goland",
            "jetbrains-clion",
            "jetbrains-phpstorm",
            "jetbrains-rider",
            "jetbrains-rubymine",
            "jetbrains-datagrip",
            "jetbrains-fleet",
            "android-studio",
            "geany",
            "mousepad",
            "kdevelop",
            "qtcreator",
            "eclipse",
            "rstudio",
        ],
    ),
    (
        Kind::Document,
        &[
            "com.apple.Notes",
            "net.shinyfrog.bear",
            "md.obsidian",
            "notion.id",
            "com.lukilabs.lukiapp", // Craft
            "com.electron.logseq",
            "com.roamresearch.desktop-app",
            "app.reflect.ReflectDesktop",
            "inc.tana.desktop",
            "io.capacities.app",
            "com.anytype.anytype",
            "project.meta.heptabase",
            "com.ulyssesapp.mac",
            "pro.writer.mac", // iA Writer
            "com.metaclassy.byword",
            "abnerworks.Typora",
            "com.brettterpstra.marked2",
            "com.momenta.agenda.macos",
            "com.agiletortoise.Drafts-OSX",
            "com.culturedcode.ThingsMac",
            "com.todoist.mac.Todoist",
            "com.omnigroup.OmniFocus4",
            "com.omnigroup.OmniFocus3",
            "com.omnigroup.OmniOutliner5",
            "com.TickTick.task.mac",
            "com.apple.iWork.Pages",
            "com.apple.freeform",
            "com.apple.iBooksX",
            "com.apple.journal",
            "com.microsoft.Word",
            "com.microsoft.onenote.mac",
            "com.apple.TextEdit",
            "com.apple.Preview",
            "net.sourceforge.skim-app.skim",
            "com.readdle.PDFExpert-Mac",
            "com.adobe.Reader",
            "com.adobe.Acrobat.Pro",
            "org.zotero.zotero",
            "io.readwise.reader",
            "com.reederapp.5.macOS",
            "com.ranchero.NetNewsWire-Evergreen",
            "com.evernote.Evernote",
            "net.cozic.joplin-desktop",
            "org.standardnotes.standardnotes",
            "com.automattic.SimplenoteMac",
            "com.bloombuilt.dayone-mac",
            "com.devon-technologies.think3",
            "com.literatureandlatte.scrivener3",
            "com.ideasoncanvas.mindnode.macos",
            "net.xmind.vana.app",
            "com.goodnotesapp.x",
            "com.gingerlabs.NotabilityMac",
            "com.granola.app",
            "com.goodsnooze.macwhisper",
            "com.raycast.macos",
            "obsidian",
            "md.obsidian.Obsidian",
            "notion-app",
            "logseq",
            "joplin",
            "anytype",
            "typora",
            "zotero",
            "org.gnome.TextEditor",
            "gnome-text-editor",
            "org.gnome.gedit",
            "gedit",
            "org.kde.kate",
            "kate",
            "libreoffice-writer",
            "org.gnome.Papers",
            "org.gnome.Evince",
            "evince",
            "org.kde.okular",
            "okular",
            "zathura",
            "com.github.xournalpp.xournalpp",
            "com.github.johnfactotum.Foliate",
        ],
    ),
    (
        Kind::Workspace,
        &[
            "com.linear",
            "com.atlassian.jira",
            "com.electron.asana",
            "com.trello.desktop",
            "com.clickup.desktop-app",
            "com.monday.desktop",
            "com.basecamp.bc3-mac",
            "app.height.desktop",
            "so.plane.desktop",
            "io.coda.desktop",
            "com.airtable.airtable",
            "com.apple.iWork.Numbers",
            "com.apple.iWork.Keynote",
            "com.apple.iCal",
            "com.apple.reminders",
            "com.microsoft.Excel",
            "com.microsoft.Powerpoint",
            "com.cron.electron", // Notion Calendar
            "com.flexibits.fantastical2.mac",
            "com.busymac.busycal3",
            // Database clients
            "com.tinyapp.TablePlus",
            "at.eggerapps.Postico2",
            "at.eggerapps.Postico",
            "org.pgadmin.pgadmin4",
            "org.jkiss.dbeaver.core.product",
            "com.sequel-ace.sequel-ace",
            "com.mongodb.compass",
            "com.redis.RedisInsight-V2",
            "io.beekeeperstudio.desktop",
            "com.araeliumgroup.querious",
            "com.prect.NavicatPremium17",
            "net.sourceforge.sqlitebrowser",
            // API, HTTP & network debugging
            "com.postmanlabs.mac",
            "com.insomnia.app",
            "com.usebruno.app",
            "io.hoppscotch.desktop",
            "com.luckymarmot.Paw",
            "com.proxyman.NSProxy",
            "com.xk72.Charles",
            "org.wireshark.Wireshark",
            "io.httpie.desktop",
            "app.yaak.desktop",
            "app.kreya.desktop",
            // Git GUIs
            "com.github.GitHubClient",
            "com.DanPristupov.Fork",
            "com.fournova.Tower3",
            "com.axosoft.gitkraken",
            "com.torusknot.SourceTreeNotMAS",
            "com.sublimemerge",
            "com.gitbutler.app",
            "com.syntevo.smartgit",
            "co.gitup.mac",
            // Containers, Kubernetes & system developer tools
            "com.docker.docker",
            "dev.kdrag0n.MacVirt", // OrbStack
            "io.rancherdesktop.app",
            "io.podman_desktop.PodmanDesktop",
            "com.electron.kontena-lens",
            "io.kinvolk.headlamp",
            "com.aptakube.Aptakube",
            "com.apple.Console",
            "com.apple.ActivityMonitor",
            "com.apple.iphonesimulator",
            // Linux workspaces & dev tools
            "libreoffice-calc",
            "libreoffice-impress",
            "postman",
            "insomnia",
            "bruno",
            "dbeaver",
            "tableplus",
            "beekeeper-studio",
            "pgadmin4",
            "wireshark",
            "gitkraken",
            "sublime_merge",
            "github-desktop",
            "docker-desktop",
            "podman-desktop",
            "lens",
        ],
    ),
    (
        Kind::Chat,
        &[
            "com.tinyspeck.slackmacgap",
            "com.hnc.Discord",
            "com.hnc.DiscordPTB",
            "com.hnc.DiscordCanary",
            "com.microsoft.teams2",
            "com.microsoft.teams",
            "com.apple.MobileSMS",
            "com.apple.FaceTime",
            "net.whatsapp.WhatsApp",
            "ru.keepcoder.Telegram",
            "org.telegram.desktop",
            "org.whispersystems.signal-desktop",
            "im.riot.app",
            "im.beeper.mac",
            "com.kishanbagaria.jack", // Texts
            "us.zoom.xos",
            "com.cisco.webexmeetingsapp",
            "com.electron.lark",
            "com.tencent.xinWeChat",
            "jp.naver.line.mac",
            "com.viber.osx",
            "org.zulip.zulip-electron",
            "Mattermost.Desktop",
            "chat.rocket",
            "app.tuple.app",
            "com.loom.desktop",
            "co.teamstream.Around",
            "com.gather.GatherV2",
            "com.ringcentral.glip",
            "com.doist.Twist",
            "org.squidowl.halloy",
            "com.codeux.apps.textual",
            "net.limechat.LimeChat",
            "slack",
            "com.slack.Slack",
            "discord",
            "com.discordapp.Discord",
            "telegramdesktop",
            "signal",
            "org.signal.Signal",
            "element-desktop",
            "zoom",
            "us.zoom.Zoom",
            "mattermost-desktop",
            "zulip",
            "rocketchat-desktop",
            "beeper",
            "org.gnome.Fractal",
            "im.dino.Dino",
            "hexchat",
            "pidgin",
            "halloy",
        ],
    ),
    (
        Kind::Agent,
        &[
            "com.anthropic.claudefordesktop",
            "com.openai.codex", // ChatGPT, its Codex build
            "com.openai.chat",
            "com.openai.atlas",
            "ai.perplexity.mac",
            "com.google.GeminiMacOS",
            "com.t3tools.t3code",
            "com.conductor.app",
            "com.quora.poe.electron",
            "ai.elementlabs.lmstudio",
            "com.electron.ollama",
            "jan.ai.app",
            "app.msty.desktop",
            "com.anythingllm",
            "co.podzim.BoltGPT",
            "com.typingmind.desktop",
            "com.mindmac.app",
            "com.block.goose",
            "ai.opencode.desktop",
            "com.cherry-ai.CherryStudio",
            "xyz.chatboxapp.app",
            "com.sidekicks.app",
            "com.superset.desktop",
            "lm-studio",
            "jan",
            "msty",
            "cherrystudio",
            "chatbox",
        ],
    ),
    (
        Kind::Mail,
        &[
            "com.apple.mail",
            "com.microsoft.Outlook",
            "com.superhuman.electron",
            "com.mimestream.Mimestream",
            "com.readdle.smartemail-Mac", // Spark Classic
            "com.readdle.SparkDesktop",   // Spark Desktop
            "it.bloop.airmail2",
            "io.canarymail.mac",
            "com.freron.MailMate",
            "com.postbox-inc.postboxexpress",
            "ch.protonmail.desktop",
            "com.hey.app.desktop",
            "com.shortwave.desktop",
            "com.fastmail.mac",
            "com.notion.mail.id",
            "com.emclient.mail.client",
            "me.bluemail.mail",
            "com.mailspring.mailspring",
            "com.edisonmail.edisonmail",
            "com.spikenow.spike",
            "thunderbird",
            "org.mozilla.Thunderbird",
            "eu.betterbird.Betterbird",
            "betterbird",
            "org.gnome.Evolution",
            "evolution",
            "org.gnome.Geary",
            "geary",
            "org.kde.kmail2",
            "kmail",
            "mailspring",
        ],
    ),
    (
        Kind::Finder,
        &[
            "com.apple.finder",
            "com.binarynights.ForkLift",
            "com.cocoatech.PathFinder",
            "com.eltima.cmd1",
            "com.jinghaoshe.qspace.pro",
            "com.panic.Transmit",
            "ch.sudo.cyberduck",
            "org.filezilla-project.filezilla",
            "io.mountainduck",
            "org.gnome.Nautilus",
            "nautilus",
            "org.kde.dolphin",
            "dolphin",
            "thunar",
            "nemo",
            "caja",
            "pcmanfm",
        ],
    ),
    (
        Kind::Design,
        &[
            "com.figma.Desktop",
            "com.bohemiancoding.sketch3",
            "com.framer.desktop",
            "com.adobe.Photoshop",
            "com.adobe.illustrator",
            "com.adobe.InDesign",
            "com.adobe.xd",
            "com.adobe.PremierePro",
            "com.adobe.AfterEffects",
            "com.adobe.LightroomClassicCC7",
            "com.adobe.mas.lightroomCC",
            "com.seriflabs.affinitydesigner2",
            "com.seriflabs.affinityphoto2",
            "com.seriflabs.affinitypublisher2",
            "com.pixelmatorteam.pixelmator.x",
            "com.flyingmeat.Acorn7",
            "com.canva.CanvaDesktop",
            "com.electron.realtimeboard", // Miro
            "com.whimsical.desktop",
            "org.blenderfoundation.blender",
            "com.spline.desktop",
            "app.rive.editor",
            "com.danielhooper.principle",
            "com.facebook.OrigamiStudio",
            "io.protopie.studio",
            "com.timpler.screenstudio",
            "com.apple.FinalCut",
            "com.blackmagic-design.DaVinciResolve",
            "com.apple.logic10",
            "com.ableton.live",
            "org.inkscape.Inkscape",
            "inkscape",
            "org.gimp.GIMP",
            "gimp",
            "org.kde.krita",
            "krita",
            "blender",
            "figma-linux",
        ],
    ),
];

/// Bundle prefixes for large app families (e.g. JetBrains EAP/Toolbox, Adobe CC, Chrome channels).
const BUNDLE_PREFIXES: [(Kind, &str); 16] = [
    (Kind::Editor, "com.jetbrains."),
    (Kind::Editor, "jetbrains-"),
    (Kind::Editor, "com.microsoft.vscode"),
    (Kind::Editor, "dev.zed.zed"),
    (Kind::Editor, "com.sublimetext."),
    (Kind::Page, "com.google.chrome."),
    (Kind::Page, "com.brave.browser."),
    (Kind::Page, "com.microsoft.edgemac."),
    (Kind::Page, "org.mozilla.firefox"),
    (Kind::Page, "com.vivaldi."),
    (Kind::Page, "com.operasoftware."),
    (Kind::Terminal, "com.mitchellh.ghostty"),
    (Kind::Terminal, "dev.warp."),
    (Kind::Chat, "com.tinyspeck.slackmacgap"),
    (Kind::Chat, "com.hnc.discord"),
    (Kind::Design, "com.seriflabs.affinity"),
];

/// App-name hints used only when a bundle ID is absent, custom-packaged, or unlisted.
const APP_NAME_HINTS: [(Kind, &[&str]); 9] = [
    (
        Kind::Terminal,
        &[
            "terminal",
            "ghostty",
            "iterm",
            "iterm2",
            "warp",
            "wezterm",
            "kitty",
            "alacritty",
            "hyper",
            "tabby",
            "rio",
            "wave",
            "termius",
            "konsole",
            "tilix",
            "terminator",
            "cmux",
            "wave terminal",
            "contour",
            "cool retro term",
            "black box",
            "gnome terminal",
            "securecrt",
            "royal tsx",
            "electerm",
        ],
    ),
    (
        Kind::Editor,
        &[
            "visual studio code",
            "vs code",
            "code",
            "cursor",
            "windsurf",
            "antigravity",
            "vscodium",
            "kiro",
            "trae",
            "zed",
            "xcode",
            "sublime text",
            "nova",
            "bbedit",
            "coteditor",
            "neovide",
            "macvim",
            "emacs",
            "intellij idea",
            "webstorm",
            "pycharm",
            "rustrover",
            "goland",
            "clion",
            "phpstorm",
            "rider",
            "rubymine",
            "datagrip",
            "fleet",
            "android studio",
            "positron",
            "rstudio",
            "code - insiders",
            "visual studio code - insiders",
            "zed preview",
            "windsurf - next",
            "void",
            "trae cn",
            "intellij idea community edition",
            "pycharm ce",
            "aqua",
            "dataspell",
            "appcode",
            "visual studio",
            "eclipse",
            "apache netbeans",
            "qt creator",
            "arduino ide",
            "processing",
            "jupyterlab",
            "spyder",
            "sublime text 4",
            "textmate",
            "atom",
            "pulsar",
            "kate",
            "geany",
            "gedit",
            "mousepad",
            "brackets",
            "texshop",
            "texstudio",
            "texmaker",
        ],
    ),
    (
        Kind::Document,
        &[
            "notes",
            "bear",
            "obsidian",
            "notion",
            "craft",
            "logseq",
            "roam research",
            "reflect",
            "tana",
            "capacities",
            "anytype",
            "heptabase",
            "ulysses",
            "ia writer",
            "typora",
            "drafts",
            "things",
            "todoist",
            "omnifocus",
            "pages",
            "microsoft word",
            "word",
            "onenote",
            "textedit",
            "preview",
            "skim",
            "pdf expert",
            "zotero",
            "granola",
            "macwhisper",
            "scrivener",
            "day one",
            "goodnotes",
            "notability",
            "agenda",
            "upnote",
            "simplenote",
            "joplin",
            "evernote",
            "notebooks",
            "fsnotes",
            "nvultra",
            "notable",
            "trilium notes",
            "zettlr",
            "marktext",
            "macdown",
            "marked 2",
            "devonthink",
            "the archive",
            "soulver",
            "highland 2",
            "final draft",
            "fade in",
            "ia presenter",
            "microsoft onenote",
            "libreoffice writer",
            "onlyoffice desktop editors",
            "wps office",
            "adobe acrobat",
            "adobe acrobat reader",
            "foxit pdf reader",
            "pdfpen",
            "pdfgear",
            "pdf viewer",
            "papers",
            "mendeley reference manager",
            "readwise reader",
            "calibre",
            "books",
            "kindle",
            "apple books",
            "readkit",
            "reeder",
            "netnewswire",
            "craft docs",
            "noteplan",
            "bibdesk",
            "marginnote 4",
        ],
    ),
    (
        Kind::Workspace,
        &[
            "linear",
            "tableplus",
            "postico",
            "pgadmin",
            "dbeaver",
            "sequel ace",
            "mongodb compass",
            "redis insight",
            "beekeeper studio",
            "postman",
            "insomnia",
            "bruno",
            "hoppscotch",
            "proxyman",
            "charles",
            "wireshark",
            "httpie",
            "yaak",
            "github desktop",
            "fork",
            "tower",
            "gitkraken",
            "sourcetree",
            "sublime merge",
            "gitbutler",
            "docker desktop",
            "orbstack",
            "rancher desktop",
            "podman desktop",
            "lens",
            "headlamp",
            "numbers",
            "keynote",
            "microsoft excel",
            "excel",
            "microsoft powerpoint",
            "powerpoint",
            "calendar",
            "notion calendar",
            "fantastical",
            "reminders",
            "asana",
            "trello",
            "clickup",
            "airtable",
            "coda",
            "things3",
            "things 3",
            "ticktick",
            "omnifocus 4",
            "omniplan",
            "busycal",
            "busycontacts",
            "morgen",
            "sunsama",
            "akiflow",
            "microsoft to do",
            "monday.com",
            "basecamp",
            "height",
            "jira",
            "confluence",
            "slite",
            "any.do",
            "clockify",
            "toggl track",
            "timing",
            "harvest",
            "timery",
            "xmind",
            "mindnode",
            "mindnode next",
            "mindmanager",
            "libreoffice calc",
            "libreoffice impress",
            "google calendar",
            "google docs",
            "google sheets",
            "google slides",
            "navicat premium",
            "dbvisualizer",
            "dbeaver community",
            "pgadmin 4",
            "sequel pro",
            "postico 2",
            "mysql workbench",
            "sqlpro studio",
            "azure data studio",
            "graphql playground",
            "altair graphql client",
            "rapidapi",
            "paw",
            "proxie",
            "http toolkit",
            "charles proxy",
            "kaleidoscope",
            "beyond compare",
            "smartgit",
            "gitup",
            "gitfox",
            "gitfinder",
            "gitx",
            "instruments",
            "dash",
            "devutils",
            "devtoys",
            "descript",
            "eagle",
        ],
    ),
    (
        Kind::Chat,
        &[
            "slack",
            "discord",
            "microsoft teams",
            "teams",
            "messages",
            "facetime",
            "whatsapp",
            "telegram",
            "signal",
            "element",
            "beeper",
            "texts",
            "zoom",
            "zoom.us",
            "webex",
            "lark",
            "feishu",
            "wechat",
            "zulip",
            "mattermost",
            "rocket.chat",
            "tuple",
            "loom",
            "zoom workplace",
            "zoom meetings",
            "microsoft teams (work or school)",
            "webex meetings",
            "cisco webex",
            "google chat",
            "google meet",
            "skype",
            "viber",
            "line",
            "kakaotalk",
            "messenger",
            "facebook messenger",
            "telegram desktop",
            "whatsapp beta",
            "discord canary",
            "discord ptb",
            "slack beta",
            "revolt",
            "wire",
            "workplace chat",
            "ringcentral",
            "twist",
            "zulip desktop",
            "around",
            "whereby",
            "mmhmm",
            "gather",
            "dingtalk",
            "wecom",
            "textual",
            "irccloud",
            "hexchat",
            "quassel irc",
            "adium",
            "franz",
            "rambox",
        ],
    ),
    (
        Kind::Agent,
        &[
            "claude",
            "chatgpt",
            "codex",
            "atlas",
            "perplexity",
            "gemini",
            "t3 code",
            "conductor",
            "poe",
            "lm studio",
            "ollama",
            "jan",
            "msty",
            "anythingllm",
            "boltai",
            "typingmind",
            "goose",
            "opencode",
            "cherry studio",
            "chatbox",
            "sidekicks",
            "chatgpt atlas",
            "claude desktop",
            "claude code",
            "claude cowork",
            "chatgpt desktop",
            "openai codex",
            "codex app",
            "t3 code dev",
            "perplexity desktop",
            "chatwise",
            "cherry studio beta",
            "chatbox ai",
            "mindmac",
            "macgpt",
            "gpt4all",
            "open webui",
            "openclaw",
            "qwen",
            "grok",
            "deepseek",
            "le chat",
            "microsoft copilot",
            "github copilot",
            "google gemini",
            "copilot",
            "vibe kanban",
            "claude for mac",
            "crush",
            "factory",
            "droid",
            "amp",
            "opencode desktop",
            "raycast ai",
        ],
    ),
    (
        Kind::Mail,
        &[
            "mail",
            "microsoft outlook",
            "outlook",
            "superhuman",
            "mimestream",
            "spark",
            "spark desktop",
            "airmail",
            "canary mail",
            "mailmate",
            "proton mail",
            "hey",
            "shortwave",
            "fastmail",
            "notion mail",
            "thunderbird",
            "betterbird",
            "mailspring",
            "gmail",
            "em client",
            "postbox",
            "mailbird",
            "new outlook",
            "outlook for mac",
            "missive",
            "front",
            "twobird",
            "mailplane",
            "mailplane 4",
            "unibox",
            "polymail",
            "spike",
            "edison mail",
            "kiwi for gmail",
            "geary",
            "evolution",
            "kmail",
        ],
    ),
    (
        Kind::Finder,
        &[
            "finder",
            "forklift",
            "path finder",
            "commander one",
            "qspace",
            "transmit",
            "cyberduck",
            "filezilla",
            "files",
            "nautilus",
            "dolphin",
            "qspace pro",
            "commander one pro",
            "double commander",
            "mucommander",
            "nimble commander",
            "fe file explorer",
            "thunar",
            "nemo",
            "caja",
            "pcmanfm",
        ],
    ),
    (
        Kind::Design,
        &[
            "figma",
            "sketch",
            "framer",
            "adobe photoshop",
            "photoshop",
            "adobe illustrator",
            "illustrator",
            "adobe indesign",
            "adobe premiere pro",
            "adobe after effects",
            "adobe lightroom",
            "affinity designer",
            "affinity photo",
            "affinity publisher",
            "pixelmator pro",
            "canva",
            "miro",
            "whimsical",
            "blender",
            "spline",
            "rive",
            "screen studio",
            "final cut pro",
            "davinci resolve",
            "logic pro",
            "ableton live",
            "inkscape",
            "gimp",
            "krita",
            "figma beta",
            "figjam",
            "penpot",
            "lunacy",
            "principle",
            "origami studio",
            "protopie",
            "protopie studio",
            "axure rp",
            "adobe xd",
            "adobe express",
            "adobe animate",
            "adobe fresco",
            "affinity",
            "affinity designer 2",
            "affinity photo 2",
            "affinity publisher 2",
            "acorn",
            "linearity curve",
            "linearity move",
            "vectornator",
            "graphic",
            "pixelmator",
            "photomator",
            "capture one",
            "adobe lightroom classic",
            "adobe photoshop beta",
            "clip studio paint",
            "freeform",
            "excalidraw",
            "mural",
            "omnigraffle",
            "omnigraffle 7",
            "draw.io",
            "diagrams.net",
            "sketchup",
            "autodesk fusion",
            "fusion 360",
            "autocad",
            "rhino 8",
            "freecad",
            "shapr3d",
            "cinema 4d",
            "maya",
            "houdini",
            "unity",
            "unreal editor",
            "motion",
        ],
    ),
];

/// Coding agents a terminal's title can name, by their command, and what to call them.
const AGENTS: [(&str, &str); 19] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("gemini", "Gemini CLI"),
    ("aider", "Aider"),
    ("opencode", "OpenCode"),
    ("cursor-agent", "Cursor Agent"),
    ("copilot", "Copilot"),
    ("goose", "Goose"),
    ("amp", "Amp"),
    ("cline", "Cline"),
    ("roo", "Roo Code"),
    ("kiro", "Kiro"),
    ("droid", "Factory Droid"),
    ("pi", "Pi"),
    ("crush", "Crush"),
    ("vibe", "Mistral Vibe"),
    ("augment", "Augment"),
    ("devin", "Devin"),
    ("openhands", "OpenHands"),
];

/// Fence names for file extensions an agent knows better by their language's name.
const LANGUAGES: [(&str, &str); 26] = [
    ("rs", "rust"),
    ("py", "python"),
    ("js", "javascript"),
    ("mjs", "javascript"),
    ("cjs", "javascript"),
    ("jsx", "jsx"),
    ("ts", "typescript"),
    ("mts", "typescript"),
    ("tsx", "tsx"),
    ("rb", "ruby"),
    ("md", "markdown"),
    ("mdx", "mdx"),
    ("yml", "yaml"),
    ("kt", "kotlin"),
    ("kts", "kotlin"),
    ("cs", "csharp"),
    ("cc", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("hh", "cpp"),
    ("ex", "elixir"),
    ("exs", "elixir"),
    ("erl", "erlang"),
    ("hs", "haskell"),
    ("ml", "ocaml"),
    ("tf", "hcl"),
];

#[derive(Deserialize)]
struct Capture {
    v: u8,
    app: String,
    #[serde(default)]
    bundle: String,
    #[serde(default)]
    window_title: String,
    #[serde(default)]
    private_mode: bool,
    nodes: Vec<Node>,
}

struct CaptureRef<'a> {
    app: &'a str,
    bundle: &'a str,
    window_title: &'a str,
    private_mode: bool,
    nodes: &'a [Node],
}

/// What one capture would store: the app's name as the locator, and the text.
#[derive(Clone)]
pub struct Window {
    pub locator: String,
    pub text: String,
}

impl Window {
    pub fn parse(input: &[u8]) -> Result<Self, Reject> {
        let capture: Capture =
            serde_json::from_slice(input).map_err(|_| Reject::from("invalid_json"))?;
        if capture.v != 1 {
            return Err("unsupported_version".into());
        }
        Self::from_parts(
            &capture.app,
            &capture.bundle,
            &capture.window_title,
            capture.private_mode,
            &capture.nodes,
        )
    }

    /// Renders a window capture directly from already-parsed fields and AX nodes,
    /// avoiding a second JSON parse when callers already deserialized the capture payload.
    pub(crate) fn from_parts(
        app: &str,
        bundle: &str,
        window_title: &str,
        private_mode: bool,
        nodes: &[Node],
    ) -> Result<Self, Reject> {
        let capture = CaptureRef {
            app,
            bundle,
            window_title,
            private_mode,
            nodes,
        };
        let resolved_title = capture_window_title(&capture);
        if let Some(reason) = check_window_exclusion_with_app(
            capture.bundle,
            capture.app,
            resolved_title,
            capture.private_mode,
        ) {
            return Err(Reject::from(reason.code()));
        }
        if capture_has_raw_secret(&capture) {
            return Err(Reject::from("secret_detected"));
        }
        let rendered = text(&capture)?;
        if looks_secret(&rendered) {
            return Err(Reject::from("secret_detected"));
        }
        Ok(Self {
            locator: capture.app.replace('/', "-"),
            text: rendered,
        })
    }

    pub fn line(self) -> Result<Line, Reject> {
        Line::new(
            Feeder::Window,
            Zeroizing::new(self.text),
            None,
            Some(&self.locator),
        )
    }
}

fn capture_window_title<'a>(capture: &'a CaptureRef<'a>) -> &'a str {
    if !capture.window_title.is_empty() {
        return capture.window_title;
    }
    if let Some(first) = capture.nodes.first()
        && !first.title.is_empty()
    {
        return first.title.as_str();
    }
    capture
        .nodes
        .iter()
        .find(|n| matches!(n.role.as_str(), "AXWindow" | "AXWebArea") && !n.title.is_empty())
        .map_or("", |n| n.title.as_str())
}

/// Scans every raw capture field before lens filtering or truncation, and rejects
/// any `AXSecureTextField` node carrying a non-empty value.
fn capture_has_raw_secret(capture: &CaptureRef<'_>) -> bool {
    if looks_secret(capture.app) || looks_secret(capture.window_title) {
        return true;
    }
    capture.nodes.iter().any(|node| {
        (node.subrole == "AXSecureTextField" && !node.value.is_empty())
            || looks_secret(&node.title)
            || looks_secret(&node.description)
            || looks_secret(&node.value)
            || looks_secret(&node.url)
    })
}

/// Node `i` and everything below it.
fn subtree(nodes: &[Node], i: usize) -> &[Node] {
    let end = nodes[i + 1..]
        .iter()
        .position(|n| n.depth <= nodes[i].depth)
        .map_or(nodes.len(), |n| i + 1 + n);
    &nodes[i..end]
}

/// How much text node `i` and everything below it hold.
fn mass(nodes: &[Node], i: usize) -> usize {
    subtree(nodes, i).iter().map(|n| n.value.len()).sum()
}

/// The node with this role holding the most text.
fn largest(nodes: &[Node], role: &str) -> Option<usize> {
    (0..nodes.len())
        .filter(|&i| nodes[i].role == role)
        .max_by_key(|&i| mass(nodes, i))
}

fn classify_kind(bundle: &str, app: &str) -> Kind {
    let clean_bundle = bundle.trim();
    if !clean_bundle.is_empty() {
        if let Some(&(kind, _)) = APPS
            .iter()
            .find(|(_, ids)| ids.iter().any(|id| id.eq_ignore_ascii_case(clean_bundle)))
        {
            return kind;
        }
        let lower_bundle = clean_bundle.to_ascii_lowercase();
        if let Some(&(kind, _)) = BUNDLE_PREFIXES
            .iter()
            .find(|(_, prefix)| lower_bundle.starts_with(prefix))
        {
            return kind;
        }
    }
    let lower_app = app.trim().to_ascii_lowercase();
    if !lower_app.is_empty()
        && let Some(&(kind, _)) = APP_NAME_HINTS
            .iter()
            .find(|(_, names)| names.contains(&lower_app.as_str()))
    {
        return kind;
    }
    Kind::Page
}

fn text(capture: &CaptureRef<'_>) -> Result<String, Reject> {
    let nodes = capture.nodes;
    let Some(window) = nodes.first() else {
        return Ok(String::new());
    };
    let kind = classify_kind(capture.bundle, capture.app);
    let named = parts(&window.title, capture.app);
    let title = named.join(" — ");
    let title = title.as_str();
    match kind {
        Kind::Page => page(capture),
        Kind::Terminal => {
            let root = largest(nodes, "AXTextArea").filter(|&i| mass(nodes, i) > 0);
            let body = render(nodes, root.unwrap_or(0), true);
            let head = terminal(&window.title, &named);
            fit(&[&head], &clean(&body, &[&head]), tail)
        }
        Kind::Editor => editor(nodes, named),
        Kind::Document => {
            let body = render(nodes, editable(nodes).unwrap_or(0), false);
            let first = body
                .lines()
                .map(|l| l.trim_start_matches("## ").trim())
                .find(|l| !l.is_empty());
            let head = if title.is_empty() {
                first.unwrap_or("")
            } else {
                title
            };
            fit(&[head], &clean(&body, &[head]), start)
        }
        Kind::Workspace => {
            let body = render(nodes, 0, false);
            fit(&[title], &clean(&body, &[title]), start)
        }
        Kind::Chat => {
            let body = render(nodes, 0, false);
            fit(&[title], &clean(&body, &[title]), tail)
        }
        Kind::Agent => {
            let body = render(nodes, 0, false);
            let page = largest(nodes, "AXWebArea")
                .map(|i| parts(&nodes[i].title, capture.app).join(" — "))
                .unwrap_or_default();
            let heading = body
                .lines()
                .filter_map(|l| l.strip_prefix("## "))
                .map(str::trim)
                .find(|h| !h.ends_with(':'));
            let head = [page.as_str(), title, heading.unwrap_or("")]
                .into_iter()
                .find(|h| !h.is_empty())
                .unwrap_or("");
            fit(&[head], &turns(&body, &[head]), tail)
        }
        Kind::Mail => {
            let body = render(nodes, 0, false);
            let subject = body.lines().find_map(|l| l.strip_prefix("## "));
            let head = subject.unwrap_or(title).trim();
            fit(&[head], &clean(&body, &[head]), start)
        }
        Kind::Finder => fit(&[title], &files(nodes), start),
        Kind::Design => {
            let structured = design(nodes);
            let body = if structured.trim().is_empty() {
                let fallback = render(nodes, 0, false);
                let has_prose = fallback
                    .lines()
                    .any(|line| line.split_whitespace().count() >= 3);
                if has_prose { fallback } else { String::new() }
            } else {
                structured
            };
            fit(&[title], &clean(&body, &[title]), start)
        }
    }
}

fn is_token_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// True when `needle` appears in `haystack` bounded on both sides by start/end or
/// non-token characters, avoiding substring hits like `"claude-docs"` or `"amplitudes"`.
fn contains_token(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(start, _)| {
        let end = start + needle.len();
        let left_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_token_char(c));
        let right_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !is_token_char(c));
        left_ok && right_ok
    })
}

fn matches_agent(lower: &str, command: &str, name: &str) -> bool {
    contains_token(lower, command) || contains_token(lower, &name.to_ascii_lowercase())
}

/// A terminal's head: its title's parts, led by the coding agent the title names, so
/// "fatfish — claude — 80×24" is "Claude Code — fatfish".
fn terminal(title: &str, parts: &[&str]) -> String {
    let lower = title.to_lowercase();
    match AGENTS
        .iter()
        .find(|&&(command, name)| matches_agent(&lower, command, name))
    {
        Some(&(command, name)) => std::iter::once(name)
            .chain(
                parts
                    .iter()
                    .copied()
                    .filter(|p| !matches_agent(&p.to_lowercase(), command, name)),
            )
            .collect::<Vec<_>>()
            .join(" — "),
        None => parts.join(" — "),
    }
}

/// A conversation's lines, turns in order with a blank line before each speaker's label (a
/// heading like "You said:"); a speaker is only named where the window names one.
fn turns(body: &str, head: &[&str]) -> String {
    let mut out = String::new();
    for line in clean(body, head).lines() {
        if line.starts_with("## ") && line.ends_with(':') && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// Inside a web area, prefer its largest `AXLandmarkMain` subtree when it holds at
/// least 60% of the web area's text mass, dropping surrounding site chrome cleanly.
fn main_landmark(nodes: &[Node], web_area: usize) -> Option<usize> {
    let total = mass(nodes, web_area);
    if total == 0 {
        return None;
    }
    let end = web_area + subtree(nodes, web_area).len();
    let best = (web_area + 1..end)
        .filter(|&j| nodes[j].subrole == "AXLandmarkMain")
        .max_by_key(|&j| mass(nodes, j))?;
    (mass(nodes, best).saturating_mul(5) >= total.saturating_mul(3)).then_some(best)
}

/// Web apps use the same content rules as desktop apps while preserving the page URL.
/// Only the current web area's address participates, never links inside the document.
#[derive(Clone, Copy)]
enum WebApp {
    Assistant,
    Conversation,
    Workspace,
}

fn web_app(url: &str) -> Option<WebApp> {
    let authority = match url.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        None => url,
        _ => return None,
    };
    let host = authority
        .split(['/', '?', '#'])
        .next()?
        .to_ascii_lowercase();
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return None;
    }
    let host = host.strip_prefix("www.").unwrap_or(&host);
    match host {
        "chatgpt.com"
        | "chat.openai.com"
        | "claude.ai"
        | "gemini.google.com"
        | "aistudio.google.com"
        | "copilot.microsoft.com"
        | "perplexity.ai"
        | "chat.mistral.ai"
        | "grok.com"
        | "chat.deepseek.com"
        | "chat.qwen.ai"
        | "poe.com"
        | "notebooklm.google.com"
        | "v0.dev"
        | "v0.app"
        | "bolt.new"
        | "lovable.dev" => Some(WebApp::Assistant),
        "app.slack.com"
        | "discord.com"
        | "teams.microsoft.com"
        | "teams.live.com"
        | "chat.google.com"
        | "meet.google.com"
        | "web.whatsapp.com"
        | "web.telegram.org"
        | "messenger.com"
        | "messages.google.com"
        | "app.element.io"
        | "app.zoom.us"
        | "app.gather.town"
        | "webex.com" => Some(WebApp::Conversation),
        "mail.google.com"
        | "outlook.live.com"
        | "outlook.office.com"
        | "outlook.office365.com"
        | "mail.proton.me"
        | "app.fastmail.com"
        | "app.superhuman.com"
        | "app.shortwave.com"
        | "calendar.google.com"
        | "docs.google.com"
        | "drive.google.com"
        | "keep.google.com"
        | "onedrive.live.com"
        | "office.com"
        | "figma.com"
        | "miro.com"
        | "canva.com"
        | "framer.com"
        | "excalidraw.com"
        | "app.diagrams.net"
        | "whimsical.com"
        | "notion.so"
        | "notion.com"
        | "linear.app"
        | "app.asana.com"
        | "trello.com"
        | "app.clickup.com"
        | "airtable.com"
        | "coda.io"
        | "app.todoist.com"
        | "app.mural.co"
        | "github.com"
        | "gitlab.com"
        | "bitbucket.org"
        | "dev.azure.com"
        | "codesandbox.io"
        | "stackblitz.com"
        | "replit.com"
        | "vscode.dev"
        | "github.dev"
        | "colab.research.google.com"
        | "vercel.com"
        | "app.netlify.com"
        | "dash.cloudflare.com"
        | "supabase.com"
        | "console.neon.tech"
        | "sentry.io"
        | "dashboard.stripe.com"
        | "app.posthog.com"
        | "app.hubspot.com"
        | "app.intercom.com"
        | "app.postman.co"
        | "web.postman.co"
        | "app.grammarly.com"
        | "overleaf.com"
        | "app.readwise.io"
        | "read.readwise.io"
        | "app.getbasecamp.com"
        | "3.basecamp.com" => Some(WebApp::Workspace),
        _ if host.ends_with(".atlassian.net")
            || host.ends_with(".monday.com")
            || host.ends_with(".my.salesforce.com")
            || host.ends_with(".lightning.force.com")
            || host.ends_with(".notion.site")
            || host.ends_with(".sharepoint.com") =>
        {
            Some(WebApp::Workspace)
        }
        _ => None,
    }
}

/// A browser's page, or any other app's window read like one.
fn page(capture: &CaptureRef<'_>) -> Result<String, Reject> {
    let nodes = capture.nodes;
    let window = &nodes[0];
    // The page: the web area holding the most text (a browser's tab, or a web-view app's body).
    let (title, url, root) = match largest(nodes, "AXWebArea") {
        Some(i) => {
            let page = &nodes[i];
            let title = [&page.title, &page.description]
                .into_iter()
                .find(|t| !t.trim().is_empty())
                .map_or_else(|| untitled(&window.title, capture.app), |t| t.trim());
            let url = match page.url.trim() {
                "" => address(nodes),
                url => url,
            };
            (title, url, main_landmark(nodes, i).unwrap_or(i))
        }
        None => (untitled(&window.title, capture.app), "", 0),
    };
    let head = [title, url];
    let app = web_app(url);
    let body = render(nodes, root, app.is_none());
    match app {
        Some(WebApp::Assistant) => fit(&head, &turns(&body, &head), tail),
        Some(WebApp::Conversation) => fit(&head, &clean(&body, &head), tail),
        Some(WebApp::Workspace) | None => fit(&head, &clean(&body, &head), start),
    }
}

/// An editor's open file as a fenced code block under "<file> — <project>": the title's part
/// with a file extension leads, so "main.rs — fatfish — Cursor" and Xcode's
/// "fatfish — App.swift" read alike. With focus in a chat or agent panel, that conversation.
fn editor(nodes: &[Node], mut parts: Vec<&str>) -> Result<String, Reject> {
    if let Some(i) = parts.iter().position(|p| extension(p).is_some()) {
        let file = parts.remove(i);
        parts.insert(0, file);
    }
    let head = parts.join(" — ");
    let code = largest(nodes, "AXTextArea").filter(|&i| !nodes[i].value.trim().is_empty());
    if let Some(pane) = focused_pane(nodes, code) {
        return fit(
            &[&head],
            &turns(&render(nodes, pane, false), &[&head]),
            tail,
        );
    }
    let Some(code) = code.map(|i| nodes[i].value.trim_end().trim_start_matches('\n')) else {
        // GPU/Java editors (JetBrains, Zed, Neovide) and welcome/diff tabs may expose text
        // outside AXTextArea; fall back to sidebar-trimmed content instead of dropping everything.
        let body = render(nodes, 0, false);
        return fit(&[&head], &clean(&body, &[&head]), start);
    };
    if looks_secret(code) {
        return Err(Reject::from("secret_detected"));
    }
    let lang = parts
        .first()
        .and_then(|file| extension(file))
        .map_or_else(String::new, language);
    let fence = fence(code);
    let room = MAX_TEXT.saturating_sub(head.len() + 2 * fence.len() + lang.len() + 3);
    let block = format!("{fence}{lang}\n{}\n{fence}", start(code, room));
    fit(&[&head], &block, start)
}

/// Backticks enough to fence `code`: one more than its longest run, so a markdown file's own
/// fences stay inside, and at least three.
fn fence(code: &str) -> String {
    let run = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(run.max(2) + 1)
}

/// The widest pane around the focused node that holds neither the open file nor a tree, when it
/// holds more than the focused node does: an editor's chat or agent panel, not its find field.
fn focused_pane(nodes: &[Node], code: Option<usize>) -> Option<usize> {
    let focused = nodes.iter().position(|n| n.focused)?;
    let mut pane = focused;
    for up in ancestors(nodes, focused) {
        let below = subtree(nodes, up);
        let holds_code = code.is_some_and(|c| (up..up + below.len()).contains(&c));
        match nodes[up].role.as_str() {
            "AXOutline" => return None,
            "AXWebArea" | "AXWindow" => break,
            _ if holds_code || below.iter().any(|n| n.role == "AXOutline") => break,
            _ => pane = up,
        }
    }
    (mass(nodes, pane) > mass(nodes, focused)).then_some(pane)
}

/// The nodes above node `i`, nearest first.
fn ancestors(nodes: &[Node], i: usize) -> impl Iterator<Item = usize> + '_ {
    let mut depth = nodes[i].depth;
    (0..i).rev().filter(move |&j| {
        let above = nodes[j].depth < depth;
        if above {
            depth = nodes[j].depth;
        }
        above
    })
}

/// A file name's extension: "rs" in "main.rs", none in "Makefile" or ".gitignore".
fn extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext_like = !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric());
    (!stem.is_empty() && ext_like).then_some(ext)
}

fn language(ext: &str) -> String {
    let ext = ext.to_ascii_lowercase();
    match LANGUAGES.iter().find(|(e, _)| *e == ext) {
        Some((_, lang)) => (*lang).to_owned(),
        None => ext,
    }
}

/// The smallest subtree holding every text area with text: a note's body, or a block editor's
/// blocks and its page title.
fn editable(nodes: &[Node]) -> Option<usize> {
    let mut areas = (0..nodes.len())
        .filter(|&i| nodes[i].role == "AXTextArea" && !nodes[i].value.trim().is_empty());
    let first = areas.next()?;
    let last = areas.next_back().unwrap_or(first);
    // The nearest node at or before `first` shallower than everything up to `last` holds both.
    let floor = nodes[first + 1..=last]
        .iter()
        .map(|n| n.depth)
        .min()
        .unwrap_or(usize::MAX);
    (0..=first).rev().find(|&i| nodes[i].depth < floor)
}

/// Finder's items: the names in the window's last list (the sidebar's comes first), one per
/// line, selected ones marked. A list view's rows, an icon view's icons, a column view's column.
fn files(nodes: &[Node]) -> String {
    let lists = ["AXOutline", "AXList", "AXTable"];
    let Some(list) = (0..nodes.len())
        .rev()
        .find(|&i| lists.contains(&nodes[i].role.as_str()))
    else {
        return String::new();
    };
    let below = subtree(nodes, list);
    let mut names = Vec::new();
    for (i, item) in below.iter().enumerate().skip(1) {
        if item.depth != below[0].depth + 1 || item.role == "AXColumn" {
            continue;
        }
        let name = label(subtree(below, i));
        match (name.is_empty(), item.selected) {
            (true, _) => {}
            (false, true) => names.push(format!("{name} (selected)")),
            (false, false) => names.push(name),
        }
    }
    names.join("\n")
}

/// What the item at the top of `below` is called: its title, else the first text it shows,
/// else its description.
fn label(below: &[Node]) -> String {
    let shown = below.iter().find(|n| {
        ["AXTextField", "AXStaticText"].contains(&n.role.as_str()) && !n.value.trim().is_empty()
    });
    or(
        &below[0].title,
        &or(shown.map_or("", |n| &n.value), &below[0].description),
    )
}

/// A design file (Figma): the current page, the layers panel's top layers indented, the selected
/// layer, the labelled fields of the properties panel, and the comments panel. Panel labels,
/// toolbars and percentages (zoom, opacity) stay out.
fn design(nodes: &[Node]) -> String {
    const LAYERS: usize = 40;
    let span = |i: Option<usize>| i.map_or(0..0, |i| i..i + subtree(nodes, i).len());
    // The layers panel: the tree with the most nodes.
    let layers = (0..nodes.len())
        .filter(|&i| nodes[i].role == "AXOutline")
        .max_by_key(|&i| subtree(nodes, i).len());
    let comments = (0..nodes.len()).find(|&i| {
        !CONTROLS.contains(&nodes[i].role.as_str())
            && [&nodes[i].title, &nodes[i].description]
                .iter()
                .any(|t| t.trim().eq_ignore_ascii_case("comments"))
    });
    let (in_layers, in_comments) = (span(layers), span(comments));
    let mut lines = Vec::new();
    // The current page: the selected item of another list, like the pages list.
    let page = (0..nodes.len()).find(|&i| {
        nodes[i].selected
            && !in_layers.contains(&i)
            && ancestors(nodes, i)
                .any(|a| ["AXOutline", "AXList", "AXTable"].contains(&nodes[a].role.as_str()))
    });
    lines.extend(page.map(|i| format!("Page: {}", label(subtree(nodes, i)))));
    let mut selected = None;
    if let Some(layers) = layers {
        let below = subtree(nodes, layers);
        // The depths of the rows holding the current one: its nesting level.
        let mut open: Vec<usize> = Vec::new();
        let mut shown = 0;
        for (i, row) in below.iter().enumerate().filter(|(_, n)| n.role == "AXRow") {
            while open.last().is_some_and(|&depth| depth >= row.depth) {
                open.pop();
            }
            let name = label(subtree(below, i));
            if row.selected {
                selected = Some(name.clone());
            }
            if open.len() < 2 && shown < LAYERS && !name.is_empty() {
                lines.push(format!("{}- {name}", "  ".repeat(open.len())));
                shown += 1;
            }
            open.push(row.depth);
        }
    }
    lines.extend(selected.map(|name| format!("Selected: {name}")));
    for (i, n) in nodes.iter().enumerate() {
        let value = n.value.trim();
        let field = ["AXTextField", "AXComboBox", "AXTextArea"].contains(&n.role.as_str());
        if !field
            || value.is_empty()
            || value.ends_with('%')
            || in_layers.contains(&i)
            || in_comments.contains(&i)
            || ancestors(nodes, i).any(|a| CHROME.contains(&nodes[a].role.as_str()))
        {
            continue;
        }
        lines.push(match or(&n.description, &n.title).as_str() {
            "" => value.to_owned(),
            name => format!("{name}: {value}"),
        });
    }
    let said = comments.map_or_else(String::new, |i| render(nodes, i, false));
    if !said.trim().is_empty() {
        lines.push("Comments".to_owned());
        lines.push(said);
    }
    lines.join("\n")
}

/// The body's lines without blanks, repeats of a head line, or repeats of the line before.
fn clean(body: &str, head: &[&str]) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in body.lines().map(str::trim_end) {
        let bare = line.trim_start_matches("## ").trim();
        if !bare.is_empty() && !head.contains(&bare) && lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// The head's lines, then as much of the body as fits, cut by `start` or `tail`.
/// Scans the full untruncated head and body for secrets before slicing to `MAX_TEXT`.
fn fit(head: &[&str], body: &str, cut: fn(&str, usize) -> &str) -> Result<String, Reject> {
    if head.iter().any(|h| looks_secret(h)) || looks_secret(body) {
        return Err(Reject::from("secret_detected"));
    }
    let head: Vec<&str> = head.iter().copied().filter(|l| !l.is_empty()).collect();
    let head = head.join("\n");
    let body = cut(body, MAX_TEXT.saturating_sub(head.len() + 1));
    Ok([head.as_str(), body]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The subtree at `root` as text, a line per block and inline runs rejoined. Without `sidebars`,
/// lists of other places stay out: trees (folders, files, channels), navigation landmarks, and
/// a split view's panes before its last.
fn render(nodes: &[Node], root: usize, sidebars: bool) -> String {
    let mut out = String::new();
    let end = root + subtree(nodes, root).len();
    let mut i = root;
    while i < end {
        let node = &nodes[i];
        let below = subtree(nodes, i);
        let role = node.role.as_str();
        let whole = match role {
            _ if CHROME.contains(&role) => true,
            "AXOutline" if !sidebars => true,
            _ if !sidebars && SKIP_LANDMARKS.contains(&node.subrole.as_str()) => true,
            "AXSplitGroup" if !sidebars => match main_pane(nodes, i) {
                Some(pane) => {
                    i = pane;
                    continue;
                }
                None => false,
            },
            // What the window marks as code: a block of lines fenced, inline code read as text.
            _ if node.subrole == "AXCodeStyleGroup" => {
                let code: String = below
                    .iter()
                    .filter(|n| n.role == "AXStaticText")
                    .map(|n| n.value.as_str())
                    .collect();
                let code = code.trim_matches('\n');
                let lines = code.contains('\n');
                if lines {
                    let fence = fence(code);
                    block(&mut out, &format!("{fence}\n{code}\n{fence}"));
                }
                lines
            }
            // A control is skipped unless it holds a paragraph, like a person card drawn as a button.
            _ if CONTROLS.contains(&role) => inner(below).split_whitespace().count() < 6,
            "AXHeading" => {
                block(&mut out, &format!("## {}", or(&inner(below), &node.title)));
                true
            }
            "AXImage" => {
                let alt = or(&node.description, &node.title);
                if alt.split_whitespace().count() >= 3 {
                    block(&mut out, &format!("[image: {alt}]"));
                }
                true
            }
            "AXLink" => {
                let text = or(&inner(below), &node.title);
                match (text.as_str(), node.url.trim()) {
                    ("", _) => {}
                    (text, "") => inline(&mut out, text),
                    (text, url) => inline(&mut out, &format!("[{text}]({url})")),
                }
                true
            }
            "AXStaticText" => {
                inline(&mut out, &node.value);
                false
            }
            "AXTextArea" | "AXTextField" | "AXComboBox" => {
                block(&mut out, &node.value);
                // A rich text area's runs repeat its value.
                !node.value.trim().is_empty()
            }
            _ => {
                if labels_data(node, below) {
                    block(&mut out, &node.description);
                }
                false
            }
        };
        i += if whole { below.len() } else { 1 };
    }
    out
}

/// The content pane of the split view at `i`, past its splitters:
/// - For 2-pane splits (`[sidebar, content]`), keeps the second pane.
/// - For 3+ pane splits (`[sidebar, main, inspector]`), picks the non-outline pane holding the
///   most text so right-hand inspector/member sidebars never eclipse the main content pane.
fn main_pane(nodes: &[Node], i: usize) -> Option<usize> {
    let depth = nodes[i].depth + 1;
    let panes: Vec<usize> = (i + 1..i + subtree(nodes, i).len())
        .filter(|&j| nodes[j].depth == depth && nodes[j].role != "AXSplitter")
        .collect();
    if panes.len() <= 2 {
        return panes.last().copied();
    }
    let is_nav_outline = |pane_idx: usize| -> bool {
        let sub = subtree(nodes, pane_idx);
        sub[0].role == "AXOutline"
            || (sub.len() > 1 && sub[1].role == "AXOutline" && sub[0].role == "AXScrollArea")
    };
    panes
        .iter()
        .copied()
        .enumerate()
        .max_by_key(|&(pos, pane_idx)| {
            let non_outline = usize::from(!is_nav_outline(pane_idx));
            let text_mass = mass(nodes, pane_idx);
            (non_outline, text_mass, pos)
        })
        .map(|(_, pane_idx)| pane_idx)
}

fn or(first: &str, second: &str) -> String {
    match first.trim() {
        "" => second.trim().to_owned(),
        first => first.to_owned(),
    }
}

/// The static text below a node, as one line: a heading's or a link's words.
fn inner(below: &[Node]) -> String {
    let mut text = String::new();
    for node in below.iter().filter(|n| n.role == "AXStaticText") {
        inline(&mut text, &node.value);
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A label of two or more words on a node whose text doesn't already say it, like the
/// "1049 replies, 900 reposts" a post's action bar carries over buttons that show "1K".
fn labels_data(node: &Node, below: &[Node]) -> bool {
    let words: Vec<&str> = node.description.split_whitespace().collect();
    if words.len() < 2 {
        return false;
    }
    let shown = inner(below);
    let said = words.iter().filter(|w| shown.contains(*w)).count();
    said * 5 < words.len() * 4
}

/// A run of text: joined to the line when the page put a space or punctuation at the seam
/// (a sentence split around an inline link), else on a line of its own.
fn inline(out: &mut String, run: &str) {
    if run.trim().is_empty() {
        if !run.is_empty() && !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
        return;
    }
    let seam = out.ends_with(|c: char| c.is_whitespace() && c != '\n')
        || run.starts_with(char::is_whitespace)
        || run.starts_with(|c: char| ".,;:!?)]}'’”".contains(c));
    if out.is_empty() || out.ends_with('\n') {
        out.push_str(run.trim_start());
    } else if seam {
        out.push_str(run);
    } else {
        out.push('\n');
        out.push_str(run);
    }
}

fn block(out: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(text);
    out.push('\n');
}

/// A window title without the trailing " - <app>" most apps add.
fn untitled<'a>(title: &'a str, app: &str) -> &'a str {
    let title = title.trim();
    title
        .strip_suffix(app)
        .and_then(|t| t.strip_suffix(" - "))
        .unwrap_or(title)
}

/// A window title's parts, without the app's name at the end, an unsaved-changes dot, "Edited"
/// or a terminal's size: "● main.rs — fatfish — Cursor" is ["main.rs", "fatfish"], and
/// "fatfish — -zsh — 80×24" is ["fatfish", "-zsh"].
fn parts<'a>(title: &'a str, app: &str) -> Vec<&'a str> {
    let size = |p: &str| {
        p.split_once('×').is_some_and(|(w, h)| {
            [w, h]
                .iter()
                .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
    };
    let mut parts: Vec<&str> = title
        .split(" — ")
        .flat_map(|p| p.split(" – "))
        .flat_map(|p| p.split(" - "))
        .map(|p| p.trim().trim_start_matches('●').trim())
        .filter(|p| !p.is_empty() && *p != "Edited" && !size(p))
        .collect();
    // Several parts: drop the last if it contains the app ("Visual Studio Code"
    // for Code, "Obsidian v1.9.12" for Obsidian). One part: drop it if it equals,
    // starts with or ends with the app; keep it when the name sits in the middle
    // ("FAT6 xterm synth").
    if !app.is_empty() {
        let drop = match parts.as_slice() {
            [] => false,
            [p] => {
                *p == app
                    || p.strip_prefix(app)
                        .is_some_and(|rest| rest.starts_with(' '))
                    || p.strip_suffix(app).is_some_and(|rest| rest.ends_with(' '))
            }
            [.., p] => p.contains(app),
        };
        if drop {
            parts.pop();
        }
    }
    parts
}

/// A browser's address field, when its page carries no URL.
fn address(nodes: &[Node]) -> &str {
    nodes
        .iter()
        .find(|n| n.role == "AXTextField" && n.description.to_lowercase().contains("address"))
        .map_or("", |n| n.value.trim())
}

fn start(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn tail(s: &str, max: usize) -> &str {
    let mut begin = s.len().saturating_sub(max);
    while !s.is_char_boundary(begin) {
        begin += 1;
    }
    &s[begin..]
}

#[cfg(test)]
#[path = "tests/lens.rs"]
mod tests;

#[cfg(test)]
mod security_tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn text_only_window_enforces_layer1_exclusions() {
        let excluded_bundle = json!({
            "v": 1,
            "app": "1Password",
            "bundle": "com.1password.1password",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "Main Vault"},
                {"depth": 1, "role": "AXStaticText", "value": "My login notes"}
            ]
        });
        assert_eq!(
            Window::parse(excluded_bundle.to_string().as_bytes()).err(),
            Some(Reject::from("appshot_excluded_app"))
        );

        let excluded_app_name = json!({
            "v": 1,
            "app": "KeePassXC",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "Passwords.kdbx"},
                {"depth": 1, "role": "AXStaticText", "value": "Work entry"}
            ]
        });
        assert_eq!(
            Window::parse(excluded_app_name.to_string().as_bytes()).err(),
            Some(Reject::from("appshot_excluded_app"))
        );

        let private_title = json!({
            "v": 1,
            "app": "Google Chrome",
            "bundle": "com.google.Chrome",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "Docs - Google Chrome (Incognito)"},
                {"depth": 1, "role": "AXStaticText", "value": "Private search"}
            ]
        });
        assert_eq!(
            Window::parse(private_title.to_string().as_bytes()).err(),
            Some(Reject::from("appshot_private_window"))
        );

        let private_flag = json!({
            "v": 1,
            "app": "Safari",
            "bundle": "com.apple.Safari",
            "private_mode": true,
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "Example"},
                {"depth": 1, "role": "AXStaticText", "value": "Private page"}
            ]
        });
        assert_eq!(
            Window::parse(private_flag.to_string().as_bytes()).err(),
            Some(Reject::from("appshot_private_window"))
        );
    }

    #[test]
    fn text_only_window_rejects_secrets_before_truncation_and_in_secure_fields() {
        // Secret placed past the 30 KiB start-truncation boundary in a Document.
        let pad = "benign line of notes\n".repeat(2000);
        let past_cap = format!("{pad}sk-proj-AbCdEfGhIjKlMnOpQrStUvWx_yz0123456789");
        let doc = json!({
            "v": 1,
            "app": "TextEdit",
            "bundle": "com.apple.TextEdit",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "notes.txt - TextEdit"},
                {"depth": 1, "role": "AXTextArea", "value": past_cap}
            ]
        });
        assert_eq!(
            Window::parse(doc.to_string().as_bytes()).err(),
            Some(Reject::from("secret_detected"))
        );

        // Secret placed before the 30 KiB tail-kept window in a Terminal.
        let early_secret = format!("sk-proj-AbCdEfGhIjKlMnOpQrStUvWx_yz0123456789\n{pad}");
        let term = json!({
            "v": 1,
            "app": "Terminal",
            "bundle": "com.apple.Terminal",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "fatfish — zsh"},
                {"depth": 1, "role": "AXTextArea", "value": early_secret}
            ]
        });
        assert_eq!(
            Window::parse(term.to_string().as_bytes()).err(),
            Some(Reject::from("secret_detected"))
        );

        // Secret split across two inline AXStaticText nodes past the 30 KiB boundary.
        let mut nodes = vec![
            json!({"depth": 0, "role": "AXWindow", "title": "Docs - Google Chrome"}),
            json!({"depth": 1, "role": "AXWebArea", "title": "Docs"}),
            json!({"depth": 2, "role": "AXStaticText", "value": pad}),
            json!({"depth": 2, "role": "AXStaticText", "value": "Authorization: Bearer "}),
            json!({"depth": 2, "role": "AXStaticText", "value": "FAKEFAKEFAKEFAKEFAKEFAKEFAKE"}),
        ];
        let joined = json!({
            "v": 1,
            "app": "Google Chrome",
            "bundle": "com.google.Chrome",
            "nodes": nodes
        });
        assert_eq!(
            Window::parse(joined.to_string().as_bytes()).err(),
            Some(Reject::from("secret_detected"))
        );

        // Non-empty AXSecureTextField value rejected even if value itself is short.
        nodes.truncate(2);
        nodes.push(json!({
            "depth": 2,
            "role": "AXTextField",
            "subrole": "AXSecureTextField",
            "value": "pw"
        }));
        let secure_field = json!({
            "v": 1,
            "app": "Google Chrome",
            "bundle": "com.google.Chrome",
            "nodes": nodes
        });
        assert_eq!(
            Window::parse(secure_field.to_string().as_bytes()).err(),
            Some(Reject::from("secret_detected"))
        );
    }
}
