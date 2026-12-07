#!/bin/sh
# Offline test of scripts/supply-chain.sh tool lookup (BRA-215) and of the
# no-network guard it runs first (BRA-220). Fake cargo / cargo-deny /
# cargo-audit log which copy ran; no network, no real cargo tools (the guard
# needs rg). Usage: sh scripts/test-supply-chain.sh [path/to/supply-chain.sh]
set -eu
cd "$(dirname "$0")/.."
script="${1:-scripts/supply-chain.sh}"
case "$script" in /*) ;; *) script="$PWD/$script" ;; esac
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
log="$tmp/log"
fails=0

# fake DIR NAME...: each NAME prints "NAME fake $*", logs
# "NAME@DIR CARGO=$CARGO args=$*" (CARGO=<unset> if unset) and exits 0.
fake() {
  dir="$1"
  shift
  mkdir -p "$dir"
  for name in "$@"; do
    printf '#!/bin/sh\necho "%s fake $*"\necho "%s@%s CARGO=${CARGO-<unset>} args=$*" >>"%s"\n' \
      "$name" "$name" "$dir" "$log" >"$dir/$name"
    chmod +x "$dir/$name"
  done
}

# run CASE [DIR]: run the script from DIR (default: repo root) with fake
# HOME and PATH ($run_home, $run_path); FATFISH_CARGO_TOOLS, CARGO from env.
run_home="$tmp/home"
run_path="$tmp/path:/usr/bin:/bin"
run() {
  : >"$log"
  if ! (cd "${2:-.}" && env HOME="$run_home" PATH="$run_path" \
    sh "$script") >"$tmp/out" 2>"$tmp/err"; then
    echo "FAIL $1: script exited non-zero" >&2
    sed 's/^/  err: /' "$tmp/err" >&2
    fails=$((fails + 1))
  fi
}

# expect CASE PATTERN FILE: FILE must contain a line matching PATTERN.
expect() {
  if grep -q -- "$2" "$3"; then
    echo "ok   $1: $2"
  else
    echo "FAIL $1: no '$2' in $(basename "$3")" >&2
    sed 's/^/  log: /' "$log" >&2
    fails=$((fails + 1))
  fi
}

# Cases set CARGO themselves; never inherit the caller's.
unset CARGO
home_bin="$tmp/home/.cargo/bin"
fake "$home_bin" cargo cargo-deny cargo-audit
fake "$tmp/path" cargo cargo-deny cargo-audit
# supply-chain.sh runs the no-network guard, which needs the real rg; the
# runs' PATH is fake, so link it in (rg may live outside /usr/bin, e.g. macOS).
if ! rg_bin="$(command -v rg)"; then
  echo "test-supply-chain: rg (ripgrep) not found; the no-network guard needs it." >&2
  exit 2
fi
ln -s "$rg_bin" "$tmp/path/rg"
# The override dir also carries a cargo: it must not shadow rustup's.
fake "$tmp/override" cargo cargo-deny cargo-audit

# The checks themselves (not the --version calls) must run from the right copy.
deny_args="args=deny --locked check advisories bans licenses sources\$"
audit_args="args=audit --deny warnings\$"

# 1. FATFISH_CARGO_TOOLS beats ~/.cargo/bin and PATH for the tools;
#    cargo stays ~/.cargo/bin's.
FATFISH_CARGO_TOOLS="$tmp/override" run override
expect override "^cargo-deny@$tmp/override CARGO=$home_bin/cargo $deny_args" "$log"
expect override "^cargo-audit@$tmp/override CARGO=$home_bin/cargo $audit_args" "$log"
# The version line names the binary that ran.
expect override "^supply-chain: cargo-deny fake --version ($tmp/override/cargo-deny)\$" "$tmp/out"
expect override "^supply-chain: cargo-audit fake --version ($tmp/override/cargo-audit)\$" "$tmp/out"
# The no-network guard ran (on this repo) and passed.
expect override "^no-network: ok\$" "$tmp/out"

# 2. Unset: ~/.cargo/bin beats PATH.
unset FATFISH_CARGO_TOOLS
run default
expect default "^cargo-deny@$home_bin .* $deny_args" "$log"
expect default "^cargo-audit@$home_bin .* $audit_args" "$log"

# 3. A relative FATFISH_CARGO_TOOLS is taken from the caller's cwd.
FATFISH_CARGO_TOOLS=override run relative "$tmp"
expect relative "^cargo-deny@$tmp/override .* $deny_args" "$log"
expect relative "^cargo-audit@$tmp/override .* $audit_args" "$log"
# From /, the resolved path is /tmp/..., not //tmp/....
FATFISH_CARGO_TOOLS="${tmp#/}/override" run relative-root /
expect relative-root "^supply-chain: cargo-deny fake --version ($tmp/override/cargo-deny)\$" "$tmp/out"
expect relative-root "^supply-chain: cargo-audit fake --version ($tmp/override/cargo-audit)\$" "$tmp/out"
unset FATFISH_CARGO_TOOLS

# 4. No cargo anywhere (no ~/.cargo/bin, PATH without /usr/bin): CARGO is
#    left as the caller had it, never exported empty. The override dir's
#    cargo is not used. The no-network guard needs mktemp and rm; the
#    openssl-lts lock check (BRA-211) needs sed.
mkdir -p "$tmp/nocargo"
for tool in sh dirname sed mktemp rm; do
  ln -s "$(command -v "$tool")" "$tmp/nocargo/$tool"
done
ln -s "$rg_bin" "$tmp/nocargo/rg"
run_home="$tmp/nohome"
run_path="$tmp/nocargo"
if PATH="$run_path" command -v cargo >/dev/null 2>&1; then
  echo "FAIL no-cargo: cargo on $run_path" >&2
  fails=$((fails + 1))
fi
export FATFISH_CARGO_TOOLS="$tmp/override"
run no-cargo
expect no-cargo "^cargo-deny@$tmp/override CARGO=<unset> $deny_args" "$log"
expect no-cargo "^cargo-audit@$tmp/override CARGO=<unset> $audit_args" "$log"
export CARGO=/inherited/cargo
run no-cargo-inherited
expect no-cargo-inherited "^cargo-deny@$tmp/override CARGO=/inherited/cargo $deny_args" "$log"
expect no-cargo-inherited "^cargo-audit@$tmp/override CARGO=/inherited/cargo $audit_args" "$log"
unset CARGO FATFISH_CARGO_TOOLS
run_home="$tmp/home"
run_path="$tmp/path:/usr/bin:/bin"

# 5. No cargo-audit anywhere: WARNING on stderr, still exit 0.
rm "$home_bin/cargo-audit" "$tmp/path/cargo-audit" "$tmp/override/cargo-audit"
FATFISH_CARGO_TOOLS="$tmp/override" run no-audit
expect no-audit "^WARNING: supply-chain: cargo-audit not found" "$tmp/err"
if grep -q "cargo-audit not found" "$tmp/out"; then
  echo "FAIL no-audit: skip note on stdout" >&2
  fails=$((fails + 1))
fi

# 6. no-network guard (BRA-220) on throwaway trees. guard CASE WANT FILE
#    TEXT [FILE2 TEXT2]: put TEXT in FILE of a fresh tree (src/owner_ui/http.rs
#    always holds the allowed listener), then overwrite FILE2 with TEXT2 if
#    given, and expect exit WANT.
guard_script="$(dirname "$script")/no-network.sh"
guard() {
  rm -rf "$tmp/tree"
  mkdir -p "$tmp/tree/src/owner_ui"
  printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind(("127.0.0.1", 0)); }\n' \
    >"$tmp/tree/src/owner_ui/http.rs"
  mkdir -p "$(dirname "$tmp/tree/$3")"
  # \001 in TEXT stands for a NUL byte (a shell string cannot hold one).
  printf '%s\n' "$4" | tr '\001' '\000' >>"$tmp/tree/$3"
  if [ $# -gt 4 ]; then
    mkdir -p "$(dirname "$tmp/tree/$5")"
    printf '%s\n' "$6" >"$tmp/tree/$5"
  fi
  status=0
  sh "$guard_script" "$tmp/tree" >"$tmp/out" 2>"$tmp/err" || status=$?
  if [ "$status" -eq "$2" ]; then
    echo "ok   guard-$1: exit $2"
  else
    echo "FAIL guard-$1: exit $status, want $2" >&2
    sed 's/^/  err: /' "$tmp/err" >&2
    fails=$((fails + 1))
  fi
}
guard clean 0 src/lib.rs 'fn main() { std::process::Command::new("cc"); }'
guard target 0 target/x.rs 'use std::net::TcpStream;'
guard vendor 0 vendor/x.rs 'use std::net::TcpStream;'
guard tcp-stream 1 src/lib.rs 'fn f() { std::net::TcpStream::connect("10.0.0.1:80"); }'
guard udp 1 tests/t.rs 'use std::net::UdpSocket;'
guard to-socket-addrs 1 build.rs 'use std::net::ToSocketAddrs;'
guard tokio-net 1 src/lib.rs 'use tokio::net::TcpStream;'
guard listener-elsewhere 1 src/x.rs 'use std::net::TcpListener;'
guard allowlist-other 1 src/owner_ui/http.rs 'use std::net::UdpSocket;'
guard allowlist-ipaddr 1 src/owner_ui/http.rs 'use std::net::IpAddr;'
for tool in curl wget nc ssh scp; do
  guard "cmd-$tool" 1 src/lib.rs "fn f() { Command::new(\"$tool\"); }"
done
guard cmd-path 1 src/lib.rs 'fn f() { Command::new("/usr/bin/curl"); }'
guard cmd-multiline 1 src/lib.rs "$(printf 'fn f() {\n    Command::new(\n        "wget",\n    );\n}')"
guard cmd-ncat 0 src/lib.rs 'fn f() { Command::new("ncat-not-nc"); }'
# rg flags: an .ignore / .rgignore, a hidden dir or an rg config hides nothing.
guard rg-ignore 1 src/lib.rs 'use std::net::TcpStream;' .ignore 'src/lib.rs'
guard rg-rgignore 1 src/lib.rs 'use std::net::TcpStream;' .rgignore '*.rs'
guard rg-hidden 1 .hidden/x.rs 'use std::net::TcpStream;'
printf -- '--glob=!*.rs\n' >"$tmp/rgconfig"
RIPGREP_CONFIG_PATH="$tmp/rgconfig" guard rg-config 1 src/lib.rs 'use std::net::TcpStream;'
# Any string literal whose first word is a network tool, not only Command::new.
guard str-let 1 src/lib.rs 'fn f() { let t = "curl"; }'
guard str-alias 1 src/lib.rs 'use std::process::Command as Cmd; fn f() { Cmd::new("curl"); }'
guard str-sh-c 1 src/lib.rs 'fn f() { Command::new("sh").args(["-c", "curl -s https://example.com"]); }'
guard str-ssh-path 1 src/lib.rs 'const T: &str = "/usr/bin/ssh";'
guard str-not-first 0 src/lib.rs 'const T: &str = "no curl here";'
# libc sockets.
guard libc-socket 1 src/lib.rs 'fn f() { unsafe { libc::socket(libc::AF_UNIX, 1, 0) }; }'
guard libc-af-inet 1 src/lib.rs 'const D: i32 = libc::AF_INET;'
guard libc-af-inet6 1 src/lib.rs 'const D: i32 = libc::AF_INET6;'
guard libc-getaddrinfo 1 src/lib.rs 'fn f() { unsafe { libc::getaddrinfo(p, p, p, p) }; }'
guard libc-socketpair 0 src/lib.rs 'fn f() { unsafe { libc::socketpair(libc::AF_UNIX, 1, 0, p) }; }'
# Local Unix-domain IPC allowlist: only src/journal/embed_ipc.rs and src/onboard/ipc.rs in src/, and IP/DNS stay banned there too.
guard unix-ipc-allowed 0 src/journal/embed_ipc.rs 'use std::os::unix::net::{UnixListener, UnixStream};'
guard unix-ipc-onboard-allowed 0 src/onboard/ipc.rs 'use std::os::unix::net::{UnixListener, UnixStream};'
guard unix-ipc-elsewhere 1 src/lib.rs 'use std::os::unix::net::UnixStream;'
guard unix-ipc-no-inet 1 src/journal/embed_ipc.rs 'use std::net::TcpStream;'
guard unix-ipc-onboard-no-inet 1 src/onboard/ipc.rs 'use std::net::TcpStream;'
guard unix-ipc-no-af-inet 1 src/journal/embed_ipc.rs 'const D: i32 = libc::AF_INET;'
guard unix-ipc-no-af-inet6 1 src/journal/embed_ipc.rs 'const D: i32 = libc::AF_INET6;'
guard unix-ipc-no-dns 1 src/journal/embed_ipc.rs 'fn f() { unsafe { libc::getaddrinfo(p, p, p, p) }; }'
# Loopback lock in the allowlisted file.
guard bind-any 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind(("0.0.0.0", 0)); }')"
guard bind-var 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f(a: &str) { TcpListener::bind((a, 0)); }')"
guard bind-loopback-str 0 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind("127.0.0.1:0"); }')"
# A bind not called directly as bind( (BRA-223): the loopback lock misses it.
guard bind-fn-pointer 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f(p: u16) { let b = TcpListener::bind; b(("0.0.0.0", p)); }')"
guard bind-turbofish 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind::<(&str, u16)>(("0.0.0.0", 0)); }')"
guard bind-space 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind (("0.0.0.0", 0)); }')"
# include!/include_str!/include_bytes! (BRA-223): files the Rust scan misses.
guard include-txt 1 src/lib.rs 'include!("evil.txt");'
guard include-concat 1 src/lib.rs 'include!(concat!(env!("OUT_DIR"), "/net.rs"));'
guard include-rs 0 src/lib.rs 'include!("other.rs");' src/other.rs 'fn g() {}'
guard include-str-curl 1 src/lib.rs 'const C: &str = include_str!("cmd.txt");' src/cmd.txt 'set -e; curl -s https://example.com'
guard include-bytes-ssh 1 src/lib.rs 'const C: &[u8] = include_bytes!("../payload.bin");' payload.bin 'ssh host'
guard include-str-missing 1 src/lib.rs 'const C: &str = include_str!("gone.txt");'
guard include-str-var 1 src/lib.rs 'const C: &str = include_str!(concat!(env!("OUT_DIR"), "/c.txt"));'
guard include-str-data 0 src/lib.rs 'const C: &str = include_str!("../data.json");' data.json '{"ncat": "sshd"}'
# BRA-234: include_str!/include_bytes! targets get the whole-file $net scan too,
# so a #![doc = include_str!("../R.md")] README doctest cannot open a socket.
guard include-str-tcp 1 src/lib.rs 'const C: &str = include_str!("net.txt");' src/net.txt 'use std::net::TcpStream;'
guard docinc-tcp 1 src/lib.rs '#![doc = include_str!("../R.md")]' R.md "$(printf '# x\n\n```rust\nlet _ = std::net::TcpStream::connect("127.0.0.1:1");\n```\n')"
guard docinc-indent 1 src/lib.rs '#![doc = include_str!("../R.md")]' R.md "$(printf 'A doctest:\n\n    let _ = std::net::TcpStream::connect("127.0.0.1:1");\n')"
guard docinc-cfg-attr 1 src/lib.rs '#[cfg_attr(all(), doc = include_str!("../R.md"))] pub struct X;' R.md "$(printf '```rust\nuse std::net::UdpSocket;\n```\n')"
guard docinc-clean 0 src/lib.rs '#![doc = include_str!("../R.md")]' R.md "$(printf '```sh\necho hi\n```\n')"
# BRA-225 (#164 P3s). #[path] loads code too: an in-tree "*.rs" file only.
guard path-txt 1 src/lib.rs '#[path = "net.txt"] mod net;' src/net.txt 'fn f() {}'
guard path-cfg-attr 1 src/lib.rs "$(printf '#[cfg_attr(\n    unix,\n    path = "net.txt"\n)]\nmod net;')" src/net.txt 'fn f() {}'
guard path-missing 1 src/lib.rs '#[path = "gen.rs"] mod gen;'
guard path-rs 0 src/lib.rs '#[path = "other.rs"] mod other;' src/other.rs 'fn g() {}'
# BRA-226: a "]" in a string does not end the attribute.
guard path-bracket-str 1 src/lib.rs '#[cfg_attr(all(), doc = "]", path = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-bracket-str-rs 0 src/lib.rs '#[cfg_attr(all(), doc = "]", path = "other.rs")] mod other;' src/other.rs 'fn g() {}'
# Included code under target/ or vendor/ is scanned; absolute, out-of-tree
# or missing (e.g. generated at build time) fails.
guard include-vendor-net 1 src/lib.rs 'include!("../vendor/net.rs");' vendor/net.rs 'use std::net::TcpStream;'
guard include-target-curl 1 src/lib.rs 'include!("../target/gen.rs");' target/gen.rs 'fn f() { Command::new("curl"); }'
guard include-vendor-nested 1 src/lib.rs 'include!("../vendor/a.rs");' vendor/a.rs 'include!("b.rs");'
guard path-vendor-net 1 src/lib.rs '#[path = "../vendor/net.rs"] mod net;' vendor/net.rs 'use std::net::TcpStream;'
guard include-vendor-clean 0 src/lib.rs 'include!("../vendor/ok.rs");' vendor/ok.rs 'fn ok() {}'
# ../net.rs is next to the tree, outside it.
guard include-abs 1 src/lib.rs "include!(\"$tmp/net.rs\");" ../net.rs 'use std::net::TcpStream;'
guard include-outside 1 src/lib.rs 'include!("../../net.rs");' ../net.rs 'use std::net::TcpStream;'
guard include-str-abs 1 src/lib.rs "const C: &str = include_str!(\"$tmp/data.txt\");" ../data.txt 'plain text'
guard include-rs-missing 1 src/lib.rs 'include!("gone.rs");'
# A renamed or split include macro fails.
guard rename-use-as 1 src/lib.rs 'use std::include_str as inc; const C: &str = inc!("cmd.txt");' src/cmd.txt 'curl -s https://example.com'
guard rename-brace 1 src/lib.rs 'use std::{include_bytes as inc};'
guard rename-multiline 1 src/lib.rs "$(printf 'use core::{\n    include\n    as inc,\n};')"
guard rename-reexport 1 src/lib.rs 'pub use std::include_str;'
# BRA-226 (#165 P3s): a raw-identifier rename fails; a field or argument
# named include is not a rename.
guard rename-raw 1 src/lib.rs 'use std::r#include_str as inc; const C: &str = inc!("cmd.txt");' src/cmd.txt 'curl -s https://example.com'
guard rename-raw-list 1 src/lib.rs 'use std::{fs, r#include_bytes};'
guard include-field 0 src/lib.rs 'struct Opt { include: bool } fn f() -> Opt { Opt { include: true } }'
guard include-arg 0 src/lib.rs 'fn h(_: u8, _: bool) {} fn f(include: bool) { h(1, include) }'
# BRA-226 (#166 review): quoting or comments before path, and a comment
# or a macro token around include_str, hide nothing (rustc 1.91.1 builds all).
guard path-raw-str-backslash 1 src/lib.rs '#[cfg_attr(all(), doc = r"\", path = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-comment-quote 1 src/lib.rs '#[cfg_attr(all(), /* " */ path = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-raw-ident 1 src/lib.rs '#[r#path = "net.txt"] mod netx;' src/net.txt 'fn f() {}'
guard path-comment-eq 1 src/lib.rs '#[cfg_attr(all(), path /* c */ = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-second 1 src/lib.rs '#[cfg_attr(all(), path = "lib.rs", path = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard rename-comment-as 1 src/lib.rs 'use std::include_str /* c */ as inc; const C: &str = inc!("cmd.txt");' src/cmd.txt 'curl -s https://example.com'
guard rename-line-comment-as 1 src/lib.rs "$(printf 'use std::include_str // c\nas inc; const C: &str = inc!("cmd.txt");')" src/cmd.txt 'curl -s https://example.com'
guard rename-include-comment-as 1 src/lib.rs 'use core::include /* c */ as inc;'
guard macro-token-brace 1 src/lib.rs 'macro_rules! m { {$n:ident} => { const C: &str = $n!("cmd.txt"); } } m!{include_str}' src/cmd.txt 'curl -s https://example.com'
guard macro-token-arg 1 src/lib.rs 'macro_rules! m { ($x:tt, $n:ident) => { const C: &str = $n!("cmd.txt"); } } m!(0, include_str);' src/cmd.txt 'curl -s https://example.com'
guard macro-token-bytes 1 src/lib.rs "$(printf 'm!(\n    include_bytes\n);')"
guard include-split-bang 1 src/lib.rs "$(printf 'const C: &str = include_str\n    !("cmd.txt");')" src/cmd.txt 'curl -s https://example.com'
# BRA-227 (#166 follow-up): a format argument named path passes; after a
# comma, path = then a string literal or a macro variable is still read as
# #[path] (rustc builds each of these). Neither break form hides it.
guard path-format-named 0 src/lib.rs 'fn f(p: &str) -> String { format!("{path}", path = p) }'
guard path-format-named-wrapped 0 src/lib.rs "$(printf 'fn f(p: &str) -> String {\n    format!(\n        "{path}/x",\n        path = p,\n    )\n}')"
guard path-format-literal 1 src/lib.rs 'fn f() -> String { format!("{path}", path = "x") }'
guard path-format-then-raw-str 1 src/lib.rs 'fn f(p: &str) -> String { format!("{path}", path = p) } #[cfg_attr(all(), doc = r"\", path = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-format-then-comment-quote 1 src/lib.rs 'fn f(p: &str) -> String { format!("{path}", path = p) } #[cfg_attr(all(), /* " */ path = "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-cfg-attr-raw-lit 1 src/lib.rs '#[cfg_attr(all(), path = r"net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-cfg-attr-comment-lit 1 src/lib.rs '#[cfg_attr(all(), path = /* c */ "net.txt")] mod netx;' src/net.txt 'fn f() {}'
guard path-cfg-attr-wrapped-lit 1 src/lib.rs "$(printf '#[cfg_attr(all(), path =\n    "net.txt")]\nmod netx;')" src/net.txt 'fn f() {}'
guard path-cfg-attr-macro-var 1 src/lib.rs 'macro_rules! m { ($p:literal) => { #[cfg_attr(all(), path = $p)] mod netx; } } m!("net.txt");' src/net.txt 'fn f() {}'
# A comment-only line (// first, no " or */ after it) naming include_str,
# include_bytes or a use of include passes; code after a string or /* */
# that ends on such a line, or a hit running on into code, still fails.
guard comment-use-include 0 src/lib.rs "$(printf '// we use include, include_str and include_bytes as needed\nfn f() {}')"
guard comment-include-str 0 src/lib.rs "$(printf 'fn f() {\n    // include_str is called by g\n}')"
guard comment-str-close 1 src/lib.rs "$(printf 'const S: &str = "\n// "; use std::include_str as inc; const C: &str = inc!("cmd.txt");')" src/cmd.txt 'curl -s https://example.com'
guard comment-block-close 1 src/lib.rs "$(printf '/*\n// */ use core::include as inc;')"
guard comment-use-spill 1 src/lib.rs "$(printf '// we use {\npub use core::include as inc;')"
guard comment-after-code 1 src/lib.rs 'use std::include_bytes as inc; // include_bytes'
# A /// or //! doc comment is not comment-only: its ``` block is a doctest
# that compiles and runs (BRA-227 review). //// is a plain comment again.
guard doctest-use-as 1 src/lib.rs "$(printf '/// ```\n/// use std::include_str as inc;\n/// let c = inc!("cmd.txt");\n/// ```\npub fn f() {}')" src/cmd.txt 'curl -s https://example.com'
guard doctest-macro-token 1 src/lib.rs "$(printf '/// ```\n/// macro_rules! m { ($n:ident) => { $n!("cmd.txt") } }\n/// let c = m!(include_str);\n/// ```\npub fn f() {}')" src/cmd.txt 'curl -s https://example.com'
guard doctest-use-include 1 src/lib.rs "$(printf '/// ```\n/// use core::include as inc;\n/// inc!("net.txt");\n/// ```\npub fn f() {}')" src/net.txt 'fn g() {}'
guard doctest-inner-use-as 1 src/lib.rs "$(printf '//! ```\n//! use std::include_str as inc;\n//! let c = inc!("cmd.txt");\n//! ```\npub fn f() {}')" src/cmd.txt 'curl -s https://example.com'
guard doctest-inner-macro-token 1 src/lib.rs "$(printf '//! ```\n//! macro_rules! m { ($n:ident) => { $n!("cmd.txt") } }\n//! let c = m!(include_str);\n//! ```\npub fn f() {}')" src/cmd.txt 'curl -s https://example.com'
guard doctest-inner-use-include 1 src/lib.rs "$(printf '//! ```\n//! use core::include as inc;\n//! inc!("net.txt");\n//! ```\npub fn f() {}')" src/net.txt 'fn g() {}'
guard doctest-indented 1 src/lib.rs "$(printf 'mod m {\n    /// ```\n    /// use std::include_bytes as inc;\n    /// ```\n    pub fn f() {}\n}')"
guard comment-four-slash 0 src/lib.rs "$(printf '//// use std::include_str as inc; include_bytes too\nfn f() {}')"
guard comment-empty 0 src/lib.rs "$(printf '//\n// include_str\n//\nfn f() {}')"
# NUL byte makes rg skip a .rs file as binary without --text (BRA-230).
guard nul-tcp 1 src/lib.rs "$(printf 'use std::net::TcpStream; // \001')"
guard nul-curl 1 src/lib.rs "$(printf 'fn f() { std::process::Command::new("curl"); } // \001')"
guard nul-include 1 src/lib.rs "$(printf 'include!("evil.txt"); // \001')" src/evil.txt 'fn g() {}'
guard nul-only 1 src/lib.rs "$(printf 'fn f() {} // \001')"
# Macro-split path forms (BRA-230): #[$a] / $k = ".." must not slip through.
guard path-macro-meta 1 src/lib.rs 'macro_rules! m { ($a:meta) => { #[$a] mod netx; } } m!(path = "net.txt");' src/net.txt 'fn f() {}'
guard path-macro-ident 1 src/lib.rs 'macro_rules! m { ($k:ident) => { #[$k = "net.txt"] mod netx; } } m!(path);' src/net.txt 'fn f() {}'
guard path-macro-meta-rs 0 src/lib.rs 'macro_rules! m { ($a:meta) => { #[$a] mod netx; } } m!(path = "net.rs");' src/net.rs 'fn f() {}'
guard path-macro-brace 1 src/lib.rs 'macro_rules! m { ($a:meta) => { #[$a] mod netx; } } m!{path = "net.txt"};' src/net.txt 'fn f() {}'
# #[$k = ..] (dynamic attribute key) fails closed, even naming an in-repo
# .rs file (BRA-232).
guard path-macro-ident-rs 1 src/lib.rs 'macro_rules! m { ($k:ident) => { #[$k = "net.rs"] mod netx; } } m!(path);' src/net.rs 'fn f() {}'
# BRA-232 accepted gap (do not chase with regex): these leave no path =
# literal where the guard looks, so they pass today (rustc 1.91.1 builds
# each and loads src/net.txt as code). A change in the guard shows up here.
guard path-macro-split-ke 0 src/lib.rs 'macro_rules! m { ($k:ident $e:tt) => { #[$k $e "net.txt"] mod netx; } } m!(path =);' src/net.txt 'fn f() {}'
guard path-macro-cfg-attr-k 0 src/lib.rs 'macro_rules! m { ($k:ident) => { #[cfg_attr(all(), $k = "net.txt")] mod netx; } } m!(path);' src/net.txt 'fn f() {}'
guard path-macro-paren 0 src/lib.rs 'macro_rules! m { (($a:meta)) => { #[$a] mod netx; } } m!((path = "net.txt"));' src/net.txt 'fn f() {}'
guard path-macro-semi 0 src/lib.rs 'macro_rules! m { ($x:tt; $a:meta) => { #[$a] mod netx; } } m!(0; path = "net.txt");' src/net.txt 'fn f() {}'
guard path-macro-ident-sep 0 src/lib.rs 'macro_rules! m { ($x:ident $a:meta) => { #[$a] mod netx; } } m!(x path = "net.txt");' src/net.txt 'fn f() {}'
guard path-macro-arrow 0 src/lib.rs 'macro_rules! m { ($x:tt => $a:meta) => { #[$a] mod netx; } } m!(0 => path = "net.txt");' src/net.txt 'fn f() {}'
guard macro-token-include 0 src/lib.rs 'macro_rules! m { ($x:tt, $n:ident) => { $n!("net.txt"); } } m!(0, include);' src/net.txt 'fn f() {}'
# rustfmt wraps a long call: include_str!(\n "path"\n) is read as written.
guard include-str-wrapped 0 src/lib.rs "$(printf 'const C: &str = include_str!(\n    "../data.json"\n);')" data.json '{}'
guard include-str-wrapped-curl 1 src/lib.rs "$(printf 'const C: &str = include_str!(\n    "cmd.txt"\n);')" src/cmd.txt 'curl -s https://example.com'
guard include-split-paren 1 src/lib.rs "$(printf 'const C: &str = include_str!\n    ("cmd.txt");')" src/cmd.txt 'curl -s https://example.com'
# Loopback lock: the whole bind( argument, not only its start.
guard bind-replace 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind("127.0.0.1:0".replace("127.0.0.1", "0.0.0.0")); }')"
guard bind-tuple-expr 1 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind(("127.0.0.1".replace("127.0.0.1", "0.0.0.0"), 0)); }')"
guard bind-loopback-port 0 src/lib.rs 'fn g() {}' src/owner_ui/http.rs "$(printf 'use std::net::TcpListener;\nfn f(port: u16) { TcpListener::bind(("127.0.0.1", port)); }')"
# BRA-211: openssl-src must stay on OpenSSL 3.5 LTS (300.5.x).
openssl_lts="$PWD/scripts/check-openssl-lts.sh"
if ! sh "$openssl_lts" "$PWD/Cargo.lock" >"$tmp/out" 2>"$tmp/err"; then
  echo "FAIL openssl-lts-ok: real Cargo.lock rejected" >&2
  cat "$tmp/err" >&2
  fails=$((fails + 1))
else
  echo "ok   openssl-lts-ok: $(sed -n 's/^openssl-lts: ok //p' "$tmp/out")"
fi
# Drift: a lock on 300.6.x must fail (scratch file, not committed).
sed 's/version = "300\.5\.[^"]*"/version = "300.6.1+3.6.3"/' "$PWD/Cargo.lock" >"$tmp/openssl-drift.lock"
if sh "$openssl_lts" "$tmp/openssl-drift.lock" >"$tmp/out" 2>"$tmp/err"; then
  echo "FAIL openssl-lts-drift: non-3.5 lock was accepted" >&2
  fails=$((fails + 1))
else
  echo "ok   openssl-lts-drift: $(tr -d '\n' <"$tmp/err")"
fi
# Two openssl-src stanzas: a 300.5.x plus a 300.6.x must fail (hidden second version).
cp "$PWD/Cargo.lock" "$tmp/openssl-mixed.lock"
printf '\n[[package]]\nname = "openssl-src"\nversion = "300.6.1+3.6.3"\n' >>"$tmp/openssl-mixed.lock"
if sh "$openssl_lts" "$tmp/openssl-mixed.lock" >"$tmp/out" 2>"$tmp/err"; then
  echo "FAIL openssl-lts-mixed: two stanzas (300.5 + 300.6) were accepted" >&2
  fails=$((fails + 1))
else
  echo "ok   openssl-lts-mixed: $(tr -d '\n' <"$tmp/err")"
fi
# Two 300.5.x stanzas must also fail (duplicate package entries).
cp "$PWD/Cargo.lock" "$tmp/openssl-dup.lock"
printf '\n[[package]]\nname = "openssl-src"\nversion = "300.5.4+3.5.4"\n' >>"$tmp/openssl-dup.lock"
if sh "$openssl_lts" "$tmp/openssl-dup.lock" >"$tmp/out" 2>"$tmp/err"; then
  echo "FAIL openssl-lts-dup: two 300.5.x stanzas were accepted" >&2
  fails=$((fails + 1))
else
  echo "ok   openssl-lts-dup: $(tr -d '\n' <"$tmp/err")"
fi

# The guard runs before cargo-deny: a hit stops supply-chain.sh there.
mkdir -p "$tmp/repo/scripts" "$tmp/repo/src"
cp "$script" "$tmp/repo/scripts/supply-chain.sh"
cp "$guard_script" "$tmp/repo/scripts/no-network.sh"
echo 'fn f() { Command::new("curl"); }' >"$tmp/repo/src/lib.rs"
: >"$log"
if (env HOME="$run_home" PATH="$run_path" FATFISH_CARGO_TOOLS="$tmp/override" \
  sh "$tmp/repo/scripts/supply-chain.sh") >"$tmp/out" 2>"$tmp/err"; then
  echo "FAIL guard-gate: supply-chain.sh exited 0 with a guard hit" >&2
  fails=$((fails + 1))
elif [ -s "$log" ]; then
  echo "FAIL guard-gate: cargo tools ran after a guard hit" >&2
  fails=$((fails + 1))
else
  echo "ok   guard-gate: supply-chain.sh stops at the guard"
fi

if [ "$fails" -ne 0 ]; then
  echo "test-supply-chain: $fails failure(s)" >&2
  exit 1
fi
echo "test-supply-chain: ok"
