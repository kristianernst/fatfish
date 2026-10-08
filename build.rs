//! Compiles the vendored, pinned SQLCipher amalgamation into the crate.
use sha2::{Digest, Sha256};

const AMALGAMATION: &str = "vendor/sqlcipher-4.19.0/sqlite3.c";
/// Must equal `linked.amalgamation_sha256` in native/sqlcipher-build.json.
const AMALGAMATION_SHA256: &str =
    "8640c653acadf665cce6331646f60b5b74a4690746f2c4a2d8f688a0570a0c0c";
/// Must equal `linked.defines` in native/sqlcipher-build.json.
const DEFINES: &[(&str, Option<&str>)] = &[
    ("SQLITE_HAS_CODEC", None),
    ("SQLITE_TEMP_STORE", Some("3")),
    ("SQLITE_THREADSAFE", Some("1")),
    ("SQLITE_ENABLE_FTS5", None),
    ("SQLITE_OMIT_LOAD_EXTENSION", None),
    ("SQLITE_ENABLE_DBPAGE_VTAB", None),
    ("SQLITE_ENABLE_MATH_FUNCTIONS", None),
    ("SQLITE_ENABLE_PERCENTILE", None),
    ("HAVE_ISNAN", Some("1")),
    ("HAVE_USLEEP", Some("1")),
    ("HAVE_LOCALTIME_R", Some("1")),
    ("HAVE_GMTIME_R", Some("1")),
    ("SQLITE_EXTRA_INIT", Some("sqlcipher_extra_init")),
    ("SQLITE_EXTRA_SHUTDOWN", Some("sqlcipher_extra_shutdown")),
];

fn main() {
    git_sha();

    println!("cargo:rerun-if-changed={AMALGAMATION}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC_WORKSPACE_WRAPPER");
    let bytes = std::fs::read(AMALGAMATION).expect("BLOCKED: vendored SQLCipher missing");
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if digest != AMALGAMATION_SHA256 {
        panic!("BLOCKED: vendored SQLCipher sha256 {digest} does not match the pin");
    }
    println!("cargo:rustc-env=FATFISH_SQLCIPHER_AMALGAMATION_SHA256={AMALGAMATION_SHA256}");
    // An unoptimised Cargo profile (dev/test, OPT_LEVEL=0) compiles SQLCipher at
    // -O0 to keep cold builds short (BRA-179). Every other profile, including
    // release (OPT_LEVEL=3), keeps exactly the previous -O2.
    let level = if std::env::var("OPT_LEVEL").as_deref() == Ok("0") {
        0
    } else {
        2
    };
    let mut build = cc::Build::new();
    build.file(AMALGAMATION).opt_level(level).warnings(false);
    for (name, value) in DEFINES {
        build.define(name, *value);
    }
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            build.define("SQLCIPHER_CRYPTO_CC", None);
            println!("cargo:rustc-link-lib=framework=Security");
            println!("cargo:rustc-link-lib=framework=CoreFoundation");
        }
        Ok("windows") => panic!("BLOCKED: unsupported target"),
        _ => {
            build.define("SQLCIPHER_CRYPTO_OPENSSL", None);
            build.include(std::env::var("DEP_OPENSSL_INCLUDE").expect("BLOCKED: vendored OpenSSL"));
        }
    }
    if !clippy_check() {
        build.compile("fatfish_sqlcipher");
    }
}

/// True when this run belongs to `cargo clippy`. Cargo hashes
/// RUSTC_WORKSPACE_WRAPPER (clippy-driver) into the metadata of every
/// workspace-member unit, this build script's run included, so clippy gets its
/// own OUT_DIR and would compile the amalgamation a second time. That run only
/// feeds check-mode rustc, which never links, so the archive is skipped there.
/// Build and test runs have no wrapper and still compile and link it (BRA-213).
fn clippy_check() -> bool {
    std::env::var_os("RUSTC_WORKSPACE_WRAPPER").is_some_and(|wrapper| {
        std::path::Path::new(&wrapper).file_stem() == Some("clippy-driver".as_ref())
    })
}

/// The commit `fatfish version` reports. Rebuilt when HEAD moves.
fn git_sha() {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        out.status.success().then(|| text.trim().to_owned())
    };
    for name in ["HEAD", "refs/heads", "packed-refs"] {
        let path = git(&["rev-parse", "--git-path", name]);
        if let Some(path) = path.filter(|p| std::path::Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let sha = git(&["rev-parse", "HEAD"])
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    println!(
        "cargo:rustc-env=FATFISH_GIT_SHA={}",
        sha.as_deref().unwrap_or("unknown")
    );
}

/// The commit `fatfish version` reports. Rebuilt when HEAD moves.
fn git_sha() {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        out.status.success().then(|| text.trim().to_owned())
    };
    for name in ["HEAD", "refs/heads", "packed-refs"] {
        let path = git(&["rev-parse", "--git-path", name]);
        if let Some(path) = path.filter(|p| std::path::Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let sha = git(&["rev-parse", "HEAD"])
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    println!(
        "cargo:rustc-env=FATFISH_GIT_SHA={}",
        sha.as_deref().unwrap_or("unknown")
    );
}
