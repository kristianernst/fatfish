use fatfish::appshot::{
    AppshotInput, ExcludeReason, ImageInput, MAX_OPAQUE_MASKS, MAX_PNG_BYTES, MAX_STORED_LONG_EDGE,
    REDACT_PADDING_PX, REDACT_RGBA, TiledDhash, check_window_exclusion_with_app, prepare_appshot,
    webp::synthetic_webp_vp8l,
};
use fatfish::engine::looks_secret as core_looks_secret;
use zeroize::Zeroizing;

#[test]
fn capture_policy_constants_and_reason_codes() {
    assert_eq!(REDACT_RGBA, [8, 8, 8, 255]);
    assert_eq!(REDACT_PADDING_PX, 4);
    assert_eq!(MAX_OPAQUE_MASKS, 128);
    assert_eq!(MAX_STORED_LONG_EDGE, 1568);
    assert_eq!(MAX_PNG_BYTES, 4 * 1024 * 1024);
    assert_eq!(ExcludeReason::ExcludedApp.code(), "appshot_excluded_app");
    assert_eq!(
        ExcludeReason::PrivateWindow.code(),
        "appshot_private_window"
    );
}

#[test]
fn core_window_exclusion_covers_password_managers_auth_prompts_and_private_windows() {
    let excluded_app_cases = [
        ("com.1password.1password", "1Password", "Vault"),
        ("1password", "1Password", "Main"),
        ("com.bitwarden.desktop", "Bitwarden", "Bitwarden"),
        ("org.keepassxc.KeePassXC", "KeePassXC", "Passwords.kdbx"),
        ("org.keepassxc.KeePassXC", "KeePassXC", "Vault"),
        ("me.proton.pass", "Proton Pass", "Vault"),
        ("in.sinew.enpass", "Enpass", "Enpass"),
        ("com.dashlane.dashlanephonefinal", "Dashlane", "Vault"),
        ("com.lastpass.LastPass", "LastPass", "Vault"),
        ("org.torproject.torbrowser", "Tor Browser", "Start"),
        ("tor browser", "Navigator", "Home"),
        (
            "org.gnome.seahorse.Application",
            "Passwords and Keys",
            "Login",
        ),
        ("seahorse", "Seahorse", "Keyring"),
        ("gnome-keyring", "GNOME Keyring", "Unlock"),
        ("com.chase.bank.mobile", "Chase", "Accounts"),
        ("firefox", "Firefox", "Unlock Login Keyring"),
        ("ledger-live-desktop", "Ledger Live", "Portfolio"),
        ("pinentry-gtk-2", "pinentry", "Passphrase"),
        ("ssh-askpass", "askpass", "Enter"),
        ("com.keepersecurity.passwordmanager", "Keeper", "Vault"),
        ("com.roboform.desktop", "RoboForm", "Vault"),
        ("com.apple.CoreAuthUI", "CoreAuthUI", "Prompt"),
        ("io.trezor.suite", "Trezor Suite", "Wallet"),
        ("com.strongboxsafe.strongbox", "Strongbox", "Vault"),
        ("com.strongboxsafe.mac.pro", "Helper", "Main"),
        ("com.mstarke.macpass", "MacPass", "Vault"),
        ("org.example.strongbox.viewer", "Viewer", "Main"),
        ("org.example.macpass.helper", "Helper", "Main"),
        ("org.fatfish.app", "fatfish", "Timeline"),
        ("sh.fatfish.inspector", "Fatfish Inspector", "Debug"),
        // Auth prompt titles aligned with WindowExclusion.swift.
        ("com.apple.Finder", "Finder", "Unlock Login Keychain"),
        (
            "com.apple.installer",
            "Installer",
            "Installer wants to make changes",
        ),
        ("com.apple.Safari", "Safari", "Touch ID"),
        ("com.apple.Terminal", "Terminal", "Enter your password"),
        ("com.apple.Terminal", "Terminal", "Enter passphrase for key"),
        // App-name-only check when bundle_id is empty or generic.
        ("", "1Password", "Main"),
        ("", "Passwords", "All Passwords"),
        ("", "Wallet", "Cards"),
        ("", "Strongbox", "Passwords"),
        ("", "MacPass", "Passwords.kdbx"),
        ("org.unknown.Wrapper", "1Password 8", "Vault"),
        ("org.unknown.Wrapper", "Keychain Access", "Login"),
        ("org.unknown.Wrapper", "Ledger Live 2.8", "Portfolio"),
        ("org.unknown.Wrapper", "Strongbox Pro", "Vault"),
        ("org.unknown.Wrapper", "MacPass 0.8", "Vault"),
    ];
    for (bundle, app, title) in excluded_app_cases {
        assert_eq!(
            check_window_exclusion_with_app(bundle, app, title, false),
            Some(ExcludeReason::ExcludedApp),
            "core must exclude ({bundle}, {app}, {title}) as ExcludedApp"
        );
    }

    let private_window_cases = [
        (
            "google-chrome",
            "Google Chrome",
            "Docs - Google Chrome (Incognito)",
        ),
        (
            "org.mozilla.firefox",
            "Firefox",
            "Search — Private Browsing",
        ),
        ("firefox", "Firefox", "Search — Private Browsing"),
        ("brave-browser", "Brave", "Page - Brave (Private)"),
        ("com.apple.Safari", "Safari", "Example — Private Browsing"),
        ("firefox", "Firefox", "Page — Navigation privée"),
        ("chromium", "Chromium", "Suchen — Privates Surfen"),
        ("google-chrome", "Chrome", "Página — Modo incógnito"),
        ("microsoft-edge", "Microsoft Edge", "Docs [InPrivate]"),
        ("epiphany", "Web", "Docs — Privat vindue"),
        ("", "Firefox", "Page - Private"),
        // Explicit private markers across any app.
        ("org.unknown.Browser", "Browser", "New Incognito Tab"),
        ("org.unknown.Browser", "Browser", "Docs [Incognito]"),
        // Modern macOS browsers + browser-scoped private/Tor markers.
        (
            "com.apple.SafariTechnologyPreview",
            "Safari Technology Preview",
            "Search — Private",
        ),
        (
            "org.mozilla.firefoxdeveloperedition",
            "Firefox Developer Edition",
            "Docs — Private — Firefox Developer Edition",
        ),
        ("org.mozilla.nightly", "Firefox Nightly", "New Private Tab"),
        (
            "com.duckduckgo.macos.browser",
            "DuckDuckGo",
            "Page - Private - DuckDuckGo",
        ),
        (
            "net.mullvad.mullvadbrowser",
            "Mullvad Browser",
            "Search [Private]",
        ),
        ("company.thebrowser.dia", "Dia", "New Private Window"),
        ("company.thebrowser.dia", "Dia", "Docs - Private"),
        ("com.brave.Browser", "Brave", "New Tor Window"),
        ("com.kagi.kagimacos", "Orion", "Docs (Private) - Orion"),
        // App-name-only browser detection for browser-scoped private markers.
        ("", "Firefox Developer Edition", "Page - Private"),
        ("", "Safari Technology Preview", "Page — Private"),
        ("", "Orion", "Docs [Private]"),
        ("", "DuckDuckGo", "New Private Tab"),
        ("", "Mullvad Browser", "Page - Private - Mullvad"),
        ("", "Dia", "Page — Private — Dia"),
    ];
    for (bundle, app, title) in private_window_cases {
        assert_eq!(
            check_window_exclusion_with_app(bundle, app, title, false),
            Some(ExcludeReason::PrivateWindow),
            "core must mark PrivateWindow ({bundle}, {app}, {title})"
        );
    }

    // Normal dev/work windows must pass cleanly.
    let allowed_cases = [
        ("org.fatfish.Fixture", "Fixture", "Fixture notes"),
        (
            "com.microsoft.VSCode",
            "VS Code",
            "private_key.rs — fatfish",
        ),
        ("com.apple.Terminal", "Terminal", "fatfish — cargo test"),
        ("xterm", "xterm", "Fixture terminal"),
        (
            "org.mozilla.firefox",
            "Firefox",
            "Release notes — Mozilla Firefox",
        ),
        ("company.thebrowser.dia", "Dia", "Release notes — Dia"),
        (
            "com.duckduckgo.macos.browser",
            "DuckDuckGo",
            "Private repo — GitHub",
        ),
        (
            "com.microsoft.VSCode",
            "VS Code",
            "notes - private - draft.md",
        ),
        (
            "com.apple.Terminal",
            "Terminal",
            "tor window manager docs — zsh",
        ),
    ];
    for (bundle, app, title) in allowed_cases {
        assert_eq!(
            check_window_exclusion_with_app(bundle, app, title, false),
            None,
            "core falsely excluded ({bundle}, {app}, {title})"
        );
    }

    // Verify prepare_appshot feeds AppshotInput.app into the Layer 1 exclusion gate.
    let err = prepare_appshot(AppshotInput {
        app: "KeePassXC".into(),
        bundle_id: String::new(),
        window_title: "Main".into(),
        private_mode: false,
        ax_text: Zeroizing::new("Normal window text".into()),
        ocr_text: None,
        reference: None,
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/webp".into(),
            bytes: Zeroizing::new(synthetic_webp_vp8l(32, 32)),
            original_width: 32,
            original_height: 32,
            pixels_per_unit: 1.0,
            secure_rects: vec![],
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    })
    .err()
    .expect("excluded app name must be rejected by prepare_appshot");
    assert_eq!(err.code, "appshot_excluded_app");
}

#[test]
fn tiled_dhash_4x4_handles_random_and_edge_sizes() {
    let mut rng = 0xD1A5_4040_1234_ABCDu64;
    let mut next_u8 = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 56) as u8
    };
    for &(w, h) in &[
        (1u32, 1u32),
        (3, 3),
        (17, 19),
        (36, 32),
        (64, 64),
        (127, 83),
        (320, 240),
        (640, 400),
    ] {
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for b in &mut rgba {
            *b = next_u8();
        }
        let hash = TiledDhash::from_rgba(&rgba, w, h).unwrap();
        let bytes = hash.to_bytes();
        assert_eq!(bytes.len(), 128, "expected 128-byte dHash for {w}x{h}");
        assert_eq!(TiledDhash::from_bytes(&bytes), hash);
        assert_eq!(hash.normalized_distance(&hash), 0.0);

        // Inverting channels flips horizontal gradient signs on multi-column frames.
        if w >= 17 && h >= 19 {
            let inverted: Vec<u8> = rgba
                .chunks_exact(4)
                .flat_map(|px| [255 - px[0], 255 - px[1], 255 - px[2], px[3]])
                .collect();
            let inv_hash = TiledDhash::from_rgba(&inverted, w, h).unwrap();
            assert!(
                hash.normalized_distance(&inv_hash) > 0.2,
                "inverted {w}x{h} frame must diverge in tiled dHash"
            );
        }
    }
    assert!(TiledDhash::from_rgba(&[], 0, 0).is_err());
    assert!(TiledDhash::from_rgba(&[0u8; 3], 1, 1).is_err());
}

#[test]
fn core_looks_secret_catches_all_secret_patterns_without_false_positives() {
    let secret_cases = [
        // JSON Web Token
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        // GitLab, npm, PyPI tokens
        "glpat-abcdef1234567890",
        "npm_AbCdEf1234567890XyZ",
        "pypi-AgEIcHlwaS5vcmcCJDEyMzQ1Njc4",
        // Inline KEY=value tokens (including gutter prefixes & exports)
        "prefix API_KEY=supersecretvalue999 suffix",
        "12 | SECRET_TOKEN=my_real_secret_token_42",
        "export DATABASE_PASSWORD=\"hunter2_prod_pass\"",
        "env KEY=mysecretval123 cmd",
        // Cloud / GitHub / Slack / OpenAI / Anthropic / PEM / Bearer patterns
        "ghp_1234567890abcdef1234567890abcdef",
        "gho_1234567890abcdef1234567890abcdef",
        "ghs_1234567890abcdef1234567890abcdef",
        "ghu_1234567890abcdef1234567890abcdef",
        "ghr_1234567890abcdef1234567890abcdef",
        "github_pat_11ABCDEFG_0123456789",
        "sk-ant-api03-abcdef1234567890",
        "sk-1234567890abcdefghij1234",
        "xoxb-1234567890-abcdef",
        "xoxs-1234567890-abcdef",
        "AKIAIOSFODNN7EXAMPLE",
        "ASIAIOSFODNN7EXAMPLE",
        "AIzaSyD-0123456789abcdefGHIJKLMNOPQRSTU",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        "Authorization: Bearer super_secret_token_value_12345",
    ];
    for sample in secret_cases {
        assert!(
            core_looks_secret(sample),
            "core looks_secret expected true for {sample:?}"
        );
    }

    let safe_cases = [
        "",
        "Release notes for checkout",
        "MAX_TOKENS == 4096 // note",
        "API_KEY = os.getenv(\"API_KEY\")",
        "API_KEY=changeme",
        "SECRET_TOKEN=placeholder",
        "PASSWORD=xxxxxxxx",
        "KEY=short",
    ];
    for sample in safe_cases {
        assert!(
            !core_looks_secret(sample),
            "core looks_secret false positive on {sample:?}"
        );
    }
}
