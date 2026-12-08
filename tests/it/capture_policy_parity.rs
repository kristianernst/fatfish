use fatfish::appshot::{
    AppshotInput, ExcludeReason as CoreExcludeReason, ImageInput, MAX_OPAQUE_MASKS, MAX_PNG_BYTES,
    MAX_STORED_LONG_EDGE, REDACT_PADDING_PX, REDACT_RGBA, TiledDhash,
    check_window_exclusion_with_app, prepare_appshot, webp::synthetic_webp_vp8l,
};
use fatfish::engine::looks_secret as core_looks_secret;
use fatfish_walker::image::{
    ExcludeReason as WalkerExcludeReason, MAX_MASKS as WALKER_MAX_MASKS,
    MAX_PNG_BYTES as WALKER_MAX_PNG_BYTES, MAX_STORED_LONG_EDGE as WALKER_MAX_STORED_LONG_EDGE,
    REDACT_PADDING_PX as WALKER_REDACT_PADDING_PX, REDACT_RGBA as WALKER_REDACT_RGBA,
    check_window_exclusion as walker_check_window_exclusion, looks_secret as walker_looks_secret,
    tiled_dhash_4x4 as walker_tiled_dhash_4x4,
};
use zeroize::Zeroizing;

#[test]
fn capture_policy_constants_match_between_core_and_walker() {
    assert_eq!(REDACT_RGBA, WALKER_REDACT_RGBA);
    assert_eq!(REDACT_PADDING_PX as i32, WALKER_REDACT_PADDING_PX);
    assert_eq!(MAX_OPAQUE_MASKS, WALKER_MAX_MASKS);
    assert_eq!(MAX_STORED_LONG_EDGE, WALKER_MAX_STORED_LONG_EDGE);
    assert_eq!(MAX_PNG_BYTES, WALKER_MAX_PNG_BYTES);
    assert_eq!(
        CoreExcludeReason::ExcludedApp.code(),
        "appshot_excluded_app"
    );
    assert_eq!(
        CoreExcludeReason::PrivateWindow.code(),
        "appshot_private_window"
    );
}

#[test]
fn core_window_exclusion_is_superset_of_walker_table() {
    // Every ExcludedApp case from walker/src/image/policy.rs plus additional core-superset checks.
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
        // App-name-only check when bundle_id is empty or generic.
        ("", "1Password", "Main"),
        ("org.unknown.Wrapper", "Keychain Access", "Login"),
        ("org.unknown.Wrapper", "Ledger Live 2.8", "Portfolio"),
    ];
    for (bundle, app, title) in excluded_app_cases {
        assert_eq!(
            walker_check_window_exclusion(bundle, app, title),
            Some(WalkerExcludeReason::ExcludedApp),
            "walker should exclude ({bundle}, {app}, {title})"
        );
        assert_eq!(
            check_window_exclusion_with_app(bundle, app, title, false),
            Some(CoreExcludeReason::ExcludedApp),
            "core must exclude ({bundle}, {app}, {title}) as ExcludedApp"
        );
    }

    // Every PrivateWindow case from walker/src/image/policy.rs.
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
    ];
    for (bundle, app, title) in private_window_cases {
        assert_eq!(
            walker_check_window_exclusion(bundle, app, title),
            Some(WalkerExcludeReason::PrivateWindow),
            "walker should mark PrivateWindow ({bundle}, {app}, {title})"
        );
        assert_eq!(
            check_window_exclusion_with_app(bundle, app, title, false),
            Some(CoreExcludeReason::PrivateWindow),
            "core must mark PrivateWindow ({bundle}, {app}, {title})"
        );
    }

    // Normal dev/work windows must pass cleanly in both crates.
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
    ];
    for (bundle, app, title) in allowed_cases {
        assert_eq!(
            walker_check_window_exclusion(bundle, app, title),
            None,
            "walker falsely excluded ({bundle}, {app}, {title})"
        );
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
fn tiled_dhash_4x4_matches_between_core_and_walker_on_random_and_edge_sizes() {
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
        let core_bytes = TiledDhash::from_rgba(&rgba, w, h).unwrap().to_bytes();
        let walker_bytes = walker_tiled_dhash_4x4(&rgba, w, h).unwrap();
        assert_eq!(
            core_bytes, walker_bytes,
            "tiled_dhash mismatch on {w}x{h} frame"
        );
    }
}

#[test]
fn walker_looks_secret_catches_all_core_secret_patterns() {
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
        // Shared cloud / GitHub / Slack / OpenAI / Anthropic / PEM patterns
        "ghp_1234567890abcdef1234567890abcdef",
        "gho_1234567890abcdef1234567890abcdef",
        "ghs_1234567890abcdef1234567890abcdef",
        "github_pat_11ABCDEFG_0123456789",
        "sk-ant-api03-abcdef1234567890",
        "sk-1234567890abcdefghij1234",
        "xoxb-1234567890-abcdef",
        "xoxs-1234567890-abcdef",
        "AKIAIOSFODNN7EXAMPLE",
        "ASIAIOSFODNN7EXAMPLE",
        "AIzaSyD-0123456789abcdefGHIJKLMNOPQRSTU",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
    ];
    for sample in secret_cases {
        assert!(
            core_looks_secret(sample),
            "core looks_secret expected true for {sample:?}"
        );
        assert!(
            walker_looks_secret(sample),
            "walker looks_secret must catch core pattern {sample:?}"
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
        assert!(
            !walker_looks_secret(sample),
            "walker looks_secret false positive on {sample:?}"
        );
    }
}

#[test]
#[ignore = "X-2 handled in Stream B"]
fn core_looks_secret_matches_walker_ghu_ghr_bearer_x2() {
    for sample in [
        "ghu_1234567890abcdef1234567890abcdef",
        "ghr_1234567890abcdef1234567890abcdef",
        "Authorization: Bearer super_secret_token_value_12345",
    ] {
        assert!(
            walker_looks_secret(sample),
            "walker catches X-2 sample {sample:?}"
        );
        assert!(
            core_looks_secret(sample),
            "core misses X-2 sample {sample:?}"
        );
    }
}
