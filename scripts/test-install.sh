#!/bin/sh
# Offline test of scripts/install.sh and scripts/smoke.sh. Run by
# scripts/check.sh: no real cargo build, no network. Checks:
#   - both scripts parse (sh -n, and dash -n where dash exists);
#   - no cargo on PATH: install.sh exits non-zero and prints the rustup line;
#   - an unsupported OS (fake uname): install.sh refuses;
#   - fake rustc older than the rust-toolchain.toml pin: exit 1 before cargo
#     runs; equal or newer (numeric compare): builds; no rustc: exit 1;
#   - fake cargo + fake built binary: install.sh installs it atomically into
#     FATFISH_BIN_DIR (on Linux with fatfish-walker beside it) and prints its --version; twice (rerun = upgrade, by
#     rename: the inode changes);
#   - a binary whose --version prints nothing, installed over a good one:
#     install.sh fails, the old binary stays, no temp file is left;
#   - a binary without --version (exit 64): the version command is used,
#     silently (no note on stderr), and must print something too;
#   - a binary that prints JSON (as the CLI does when piped): the install line
#     is the terminal form "fatfish 0.1.0 (bae07250)", never raw JSON; JSON
#     with no version fails and installs nothing;
#   - TERM during the version check (under dash): no temp file is left;
#   - PATH hint: none when the dir is on PATH with a trailing slash or through
#     a symlink; otherwise it names ~/.profile (Linux) or ~/.zshrc (Darwin)
#     first, and the export line;
#   - install-release.sh (file:// release, fake uname): installs a tarball
#     whose sha256 matches, with fatfish.app into ~/Applications on macOS;
#     a sha256 mismatch installs nothing; an unsupported machine is refused;
#   - the default download stays on latest and a pinned alpha fetches both
#     the archive and checksum from its own tag on macOS and Linux;
#   - smoke.sh runs fatfish with XDG_RUNTIME_DIR in its temp dir, mode 700.
set -eu
cd "$(dirname "$0")/.."
root="$(pwd -P)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fails=0
bad() {
  echo "test-install: FAIL $*" >&2
  sed 's/^/  /' "$tmp/err" >&2
  fails=$((fails + 1))
}

for s in scripts/install.sh scripts/install-bin.sh scripts/install-release.sh scripts/package.sh scripts/smoke.sh; do
  sh -n "$s" || bad "sh -n $s"
  if command -v dash >/dev/null 2>&1; then
    dash -n "$s" || bad "dash -n $s"
  fi
done

# A PATH dir with only the tools install.sh uses, plus fakes.
bin="$tmp/bin"
mkdir -p "$bin"
for tool in sh dirname uname sed mkdir mktemp cp chmod mv rm; do
  ln -s "$(command -v "$tool")" "$bin/$tool"
done
fake() {
  printf '#!/bin/sh\n%s\n' "$2" >"$bin/$1"
  chmod +x "$bin/$1"
}
# install [ENV...]: run install.sh with HOME and PATH faked; status in $st.
install() {
  st=0
  env -i HOME="$tmp/home" PATH="$bin" CARGO_TARGET_DIR="$tmp/target" \
    FATFISH_BIN_DIR="$tmp/dest" "$@" /bin/sh "$root/scripts/install.sh" \
    >"$tmp/out" 2>"$tmp/err" || st=$?
}

install
if [ "$st" -eq 0 ] || ! grep -q 'https://sh.rustup.rs | sh' "$tmp/err"; then
  bad "no cargo: want non-zero exit and the rustup line (exit $st)"
fi

mv "$bin/uname" "$bin/uname.real"
fake uname 'echo MINGW64_NT-10.0'
install
[ "$st" -ne 0 ] && grep -q 'Linux and macOS only' "$tmp/err" || bad "fake Windows: want a refusal (exit $st)"
rm "$bin/uname"
mv "$bin/uname.real" "$bin/uname"

# Fake toolchain: cargo "builds" by leaving $tmp/target/release/fatfish alone.
# The fake cargo leaves a mark, to prove when install.sh never got that far.
# The fake rustc reports the rust-toolchain.toml pin.
pin="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$root/rust-toolchain.toml")"
fake cargo ": >\"$tmp/cargo.ran\""
fake rustup 'exit 0'
rustc_says() { fake rustc "echo '$1'"; }
rustc_says "rustc $pin (fake 2025-11-07)"
for tool in cc make perl; do fake "$tool" 'exit 0'; done
fake xcode-select 'echo /Library/Developer/CommandLineTools'
mkdir -p "$tmp/target/release"
printf '#!/bin/sh\necho "fatfish 9.9.9 (test)"\n' >"$tmp/target/release/fatfish"
chmod +x "$tmp/target/release/fatfish"
# On Linux the walker is installed beside fatfish.
printf '#!/bin/sh\n[ "$1" = --help ]\n' >"$tmp/target/release/fatfish-walker"
chmod +x "$tmp/target/release/fatfish-walker"
installed=fatfish
if [ "$(uname -s)" = Linux ]; then
  installed="$(printf 'fatfish\nfatfish-walker')"
fi
inodes=""
for n in 1 2; do
  install
  if [ "$st" -ne 0 ] || ! grep -q 'fatfish 9.9.9 (test)' "$tmp/out"; then
    bad "fake build run $n: want exit 0 and the version (exit $st)"
  fi
  inodes="$inodes $(ls -i "$tmp/dest/fatfish" | sed 's/^ *\([0-9]*\).*/\1/')"
done
# A rename gives the rerun a new inode; a copy in place would not.
set -- $inodes
[ "$1" != "$2" ] || bad "rerun replaced the binary in place, not by rename"
[ -x "$tmp/dest/fatfish" ] || bad "fake build: $tmp/dest/fatfish missing"
if [ "$(uname -s)" = Linux ]; then
  [ -x "$tmp/dest/fatfish-walker" ] && grep -qx "Installed $tmp/dest/fatfish-walker" "$tmp/out" ||
    bad "fake build: want fatfish-walker installed on Linux"
fi
[ "$(ls -A "$tmp/dest")" = "$installed" ] || bad "fake build: temp file left in $tmp/dest"
[ ! -e "$tmp/home/.config" ] && [ ! -e "$tmp/home/.local/share" ] ||
  bad "install.sh wrote under HOME"

# Rust version, checked before cargo runs: older than the pin dies (exit 1,
# cargo never invoked, the old binary kept); equal and newer build. Versions
# compare numerically, field by field (1.100.0 is newer than 1.91.1).
case "$pin" in
  [0-9]*.[0-9]*.[0-9]*)
    maj="${pin%%.*}"
    min="${pin#*.}"
    pat="${min#*.}"
    min="${min%%.*}"
    cp "$tmp/dest/fatfish" "$tmp/prev"
    olds="$maj.$((min - 1)).$pat $maj.0.0"
    [ "$pat" -eq 0 ] || olds="$olds $maj.$min.$((pat - 1))"
    for v in $olds; do
      rm -f "$tmp/cargo.ran"
      rustc_says "rustc $v (4eb161250 2025-03-15) (built from a source tarball)"
      install
      want="install: Rust $v is older than the required $pin (rust-toolchain.toml). Install rustup (https://rustup.rs) and run: rustup toolchain install $pin"
      if [ "$st" -ne 1 ] || [ -e "$tmp/cargo.ran" ] || ! grep -qxF "$want" "$tmp/err" ||
        ! cmp -s "$tmp/prev" "$tmp/dest/fatfish"; then
        bad "rustc $v < $pin: want exit 1 before cargo runs, with the rustup line (exit $st)"
      fi
    done
    for v in "$pin" "$maj.$min.$((pat + 1))" "$maj.$((min + 1)).0" "$maj.$((min + 100)).0" "$((maj + 1)).0.0"; do
      rm -f "$tmp/cargo.ran"
      rustc_says "rustc $v (fake 2025-11-07)"
      install
      if [ "$st" -ne 0 ] || [ ! -e "$tmp/cargo.ran" ] || grep -q 'older than' "$tmp/err"; then
        bad "rustc $v >= $pin: want a build and exit 0 (exit $st)"
      fi
    done
    ;;
  *) echo "test-install: note: pin '$pin' is not x.y.z; Rust version cases skipped" >&2 ;;
esac
rm -f "$tmp/cargo.ran" "$bin/rustc"
install
[ "$st" -eq 1 ] && [ ! -e "$tmp/cargo.ran" ] && grep -qF "rustc not found. Install rustup (https://rustup.rs) and run: rustup toolchain install $pin" "$tmp/err" ||
  bad "no rustc: want exit 1 before cargo runs (exit $st)"
rustc_says "rustc from somewhere"
install
[ "$st" -eq 0 ] && grep -q "cannot read a version from 'rustc from somewhere'" "$tmp/err" ||
  bad "unparseable rustc --version: want a warning and the build (exit $st)"
rustc_says "rustc $pin (fake 2025-11-07)"

# A build that fails the check must not replace a working install: the
# 9.9.9 binary stays, and no .fatfish.* temp file is left behind.
printf '#!/bin/sh\nexit 0\n' >"$tmp/target/release/fatfish"
install
if [ "$st" -eq 0 ] || ! grep -q "printed nothing; $tmp/dest/fatfish left unchanged\$" "$tmp/err" ||
  [ "$("$tmp/dest/fatfish" --version)" != "fatfish 9.9.9 (test)" ] || [ "$(ls -A "$tmp/dest")" != "$installed" ]; then
  ls -A "$tmp/dest" | sed 's/^/  dest: /' >>"$tmp/err"
  bad "silent build over a good install: want a failure, the old 9.9.9 kept, no temp file (exit $st)"
fi

# A build without --version (usage, exit 64) falls back to the version command.
printf '#!/bin/sh\n[ "$1" = version ] || exit 64\necho "fatfish 9.9.8 (old)"\n' \
  >"$tmp/target/release/fatfish"
install
if grep -q 'no --version' "$tmp/out" "$tmp/err" || grep -qv '^install: building fatfish' "$tmp/err"; then
  bad "version fallback: want it silent (stderr: only the building line)"
fi
[ "$st" -eq 0 ] && grep -q 'fatfish 9.9.8 (old)' "$tmp/out" || bad "no --version: want the version command (exit $st)"
printf '#!/bin/sh\n[ "$1" = version ] || exit 64\n' >"$tmp/target/release/fatfish"
install
[ "$st" -ne 0 ] && grep -q 'version printed nothing' "$tmp/err" || bad "no --version, silent version: want a failure (exit $st)"

# The CLI answers in JSON when stdout is a pipe, as it is for install.sh: the
# install line must be the terminal form, never raw JSON, both for a JSON
# --version and for the exit-64 fallback to the version command.
json='{"v":1,"ok":true,"version":"0.1.0","git_sha":"bae072505cf4b2d57055ad041056d2e7b41f0801","journal_format":3,"cipher_version":"4.19.0 community"}'
printf '#!/bin/sh\necho '"'%s'"'\n' "$json" >"$tmp/target/release/fatfish"
install
if [ "$st" -ne 0 ] || ! grep -q 'Installed .*: fatfish 0.1.0 (bae07250)$' "$tmp/out" || grep -q '{' "$tmp/out"; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "JSON --version: want 'fatfish 0.1.0 (bae07250)' and no JSON (exit $st)"
fi
printf '#!/bin/sh\n[ "$1" = version ] || exit 64\necho '"'%s'"'\n' "$json" >"$tmp/target/release/fatfish"
install
if [ "$st" -ne 0 ] || ! grep -q 'Installed .*: fatfish 0.1.0 (bae07250)$' "$tmp/out" || grep -q '{' "$tmp/out"; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "JSON version fallback: want 'fatfish 0.1.0 (bae07250)' and no JSON (exit $st)"
fi
# JSON with no version field is not a working build either: fail, install
# nothing.
cp "$tmp/dest/fatfish" "$tmp/prev"
printf '#!/bin/sh\necho '"'%s'"'\n' '{"v":1,"ok":true}' >"$tmp/target/release/fatfish"
install
if [ "$st" -eq 0 ] || grep -q 'Installed' "$tmp/out" ||
  ! grep -q "printed JSON with no version; $tmp/dest/fatfish left unchanged\$" "$tmp/err" ||
  ! cmp -s "$tmp/prev" "$tmp/dest/fatfish" || [ "$(ls -A "$tmp/dest")" != "$installed" ]; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "JSON without a version: want a failure and the old binary kept (exit $st)"
fi

# Interrupted (TERM) while the new build's --version runs: the EXIT cleanup
# still removes the temp file. dash skips EXIT traps on a signal unless the
# signal is trapped, so run this one under dash where it exists. The fake
# blocks on a FIFO until the TERM has been sent.
cp "$tmp/dest/fatfish" "$tmp/prev"
mkfifo "$tmp/fifo"
printf '#!/bin/sh\n: >"%s"\nread x <"%s"\necho "fatfish 9.9.6 (slow)"\n' "$tmp/started" "$tmp/fifo" \
  >"$tmp/target/release/fatfish"
shell=/bin/sh
if command -v dash >/dev/null 2>&1; then shell="$(command -v dash)"; fi
env -i HOME="$tmp/home" PATH="$bin" CARGO_TARGET_DIR="$tmp/target" FATFISH_BIN_DIR="$tmp/dest" \
  "$shell" "$root/scripts/install.sh" >"$tmp/out" 2>"$tmp/err" &
pid=$!
while [ ! -e "$tmp/started" ] && kill -0 "$pid" 2>/dev/null; do :; done
kill -TERM "$pid" 2>/dev/null || :
if [ -e "$tmp/started" ]; then echo go >"$tmp/fifo"; fi
st=0
wait "$pid" || st=$?
if [ "$st" -eq 0 ] || [ "$(ls -A "$tmp/dest")" != "$installed" ] || ! cmp -s "$tmp/prev" "$tmp/dest/fatfish"; then
  ls -A "$tmp/dest" | sed 's/^/  dest: /' >>"$tmp/err"
  bad "TERM during the check ($shell): want a failure, no temp file, the old binary kept (exit $st)"
fi

# PATH hint: none when the dir is on PATH, even with a trailing slash or
# through a symlink; otherwise it says where the export line goes.
printf '#!/bin/sh\necho "fatfish 9.9.9 (test)"\n' >"$tmp/target/release/fatfish"
nohint() {
  if [ "$st" -ne 0 ] || grep -q 'not on your PATH' "$tmp/out"; then
    sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
    bad "$1: want exit 0 and no PATH hint (exit $st)"
  fi
}
install PATH="$bin:$tmp/dest"
nohint "dir on PATH"
install PATH="$bin:$tmp/dest/"
nohint "dir on PATH with a trailing slash"
install PATH="$bin:$tmp/dest//:/nowhere"
nohint "dir on PATH with two trailing slashes"
ln -s "$tmp/dest" "$tmp/link"
install PATH="$bin:$tmp/link"
nohint "symlink to the dir on PATH"
install PATH="$bin:$tmp/link/"
nohint "symlink to the dir on PATH, trailing slash"
# Linux (fake uname, so this holds on a Mac too): ~/.profile comes first.
mv "$bin/uname" "$bin/uname.real"
fake uname 'echo Linux'
install
if [ "$st" -ne 0 ] || ! grep -qx "$tmp/dest is not on your PATH. Add this line to ~/.profile or your shell's rc file (~/.bashrc, ~/.zshrc), then open a new terminal:" "$tmp/out" ||
  ! grep -qx "  export PATH=\"$tmp/dest:\$PATH\"" "$tmp/out"; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "dir not on PATH: want the ~/.profile hint naming $tmp/dest (exit $st)"
fi
# macOS (fake uname Darwin): zsh is the default shell, so ~/.zshrc comes first.
fake uname 'echo Darwin'
install
if [ "$st" -ne 0 ] || ! grep -qx "$tmp/dest is not on your PATH. Add this line to ~/.zshrc (zsh is the macOS default) or your shell's rc file (~/.bash_profile, ~/.profile), then open a new terminal:" "$tmp/out" ||
  ! grep -qx "  export PATH=\"$tmp/dest:\$PATH\"" "$tmp/out"; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "Darwin, dir not on PATH: want the ~/.zshrc-first hint (exit $st)"
fi
rm "$bin/uname"
mv "$bin/uname.real" "$bin/uname"
# Default dir (FATFISH_BIN_DIR empty = unset): the hint shows $HOME/.local/bin
# literally, as the README does.
install FATFISH_BIN_DIR=
if [ "$st" -ne 0 ] || [ ! -x "$tmp/home/.local/bin/fatfish" ] ||
  ! grep -qx '  export PATH="$HOME/.local/bin:$PATH"' "$tmp/out"; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "default dir: want ~/.local/bin and the \$HOME/.local/bin hint (exit $st)"
fi

# install-release.sh against a file:// release, as package.sh lays it out.
# uname is faked so every case runs on any host.
rel="$tmp/rel"
mkdir -p "$rel/fatfish-linux-x86_64" "$rel/fatfish-macos-arm64/fatfish.app/Contents" "$tmp/relbin"
for t in linux-x86_64 macos-arm64; do
  printf '#!/bin/sh\necho "fatfish 9.9.5 (release)"\n' >"$rel/fatfish-$t/fatfish"
  cp "$root/scripts/install-bin.sh" "$rel/fatfish-$t/install.sh"
done
printf '#!/bin/sh\n[ "$1" = --help ]\n' >"$rel/fatfish-linux-x86_64/fatfish-walker"
chmod +x "$rel"/fatfish-*/fatfish*
: >"$rel/fatfish-macos-arm64/fatfish.app/Contents/Info.plist"
for t in linux-x86_64 macos-arm64; do
  tar -czf "$rel/fatfish-$t.tar.gz" -C "$rel" "fatfish-$t"
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$rel" && sha256sum "fatfish-$t.tar.gz" >"fatfish-$t.tar.gz.sha256")
  else
    (cd "$rel" && shasum -a 256 "fatfish-$t.tar.gz" >"fatfish-$t.tar.gz.sha256")
  fi
done
# release OS ARCH [ENV...]: run install-release.sh as uname -s OS, uname -m ARCH.
release() {
  printf '#!/bin/sh\ncase "$1" in -m) echo %s ;; *) echo %s ;; esac\n' "$2" "$1" >"$tmp/relbin/uname"
  chmod +x "$tmp/relbin/uname"
  shift 2
  rm -rf "$tmp/rhome"
  st=0
  env -i HOME="$tmp/rhome" PATH="$tmp/relbin:$PATH" FATFISH_RELEASE_URL="file://$rel" \
    FATFISH_BIN_DIR="$tmp/rdest" "$@" /bin/sh "$root/scripts/install-release.sh" >"$tmp/out" 2>"$tmp/err" || st=$?
}
rm -rf "$tmp/rdest"
release Linux x86_64
if [ "$st" -ne 0 ] || ! grep -q "Installed $tmp/rdest/fatfish: fatfish 9.9.5 (release)" "$tmp/out" ||
  [ ! -x "$tmp/rdest/fatfish-walker" ] || [ -e "$tmp/rhome/Applications" ]; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "release, Linux: want fatfish and fatfish-walker installed, no app (exit $st)"
fi
grep -qx "Next: run fatfish init to set up your encrypted journal on this machine." "$tmp/out" &&
  ! grep -q '^Then open fatfish' "$tmp/out" ||
  bad "release, Linux first install: want fatfish init next, no app step"
rm -rf "$tmp/rdest"
release Darwin arm64
if [ "$st" -ne 0 ] || ! grep -q "fatfish 9.9.5 (release)" "$tmp/out" ||
  [ ! -f "$tmp/rhome/Applications/fatfish.app/Contents/Info.plist" ] || [ -e "$tmp/rdest/fatfish-walker" ]; then
  sed 's/^/  out: /' "$tmp/out" >>"$tmp/err"
  bad "release, macOS: want fatfish and fatfish.app installed, no walker (exit $st)"
fi
grep -qx "Next: open ~/Applications/fatfish.app to set up your encrypted journal (or run fatfish init)." "$tmp/out" &&
  grep -qx "It shows in the Dock (right-click -> Options -> Keep in Dock to pin it) and stays in the menu bar." "$tmp/out" ||
  bad "release, macOS first install: want in-app setup and Dock hint"
# An upgrade (a key file exists, here under XDG_CONFIG_HOME) says nothing more.
mkdir -p "$tmp/xdg/fatfish"
: >"$tmp/xdg/fatfish/agents.key"
rm -rf "$tmp/rdest"
release Darwin arm64 XDG_CONFIG_HOME="$tmp/xdg"
[ "$st" -eq 0 ] && ! grep -q '^Next:' "$tmp/out" && ! grep -q '^It shows in the Dock' "$tmp/out" ||
  bad "release, macOS upgrade: want no next steps (exit $st)"
# FATFISH_APP_DIR overrides where macOS fatfish.app is installed.
rm -rf "$tmp/rdest" "$tmp/custom-apps"
release Darwin arm64 FATFISH_APP_DIR="$tmp/custom-apps"
[ "$st" -eq 0 ] && [ -f "$tmp/custom-apps/fatfish.app/Contents/Info.plist" ] &&
  [ ! -e "$tmp/rhome/Applications" ] &&
  grep -qx "Next: open $tmp/custom-apps/fatfish.app to set up your encrypted journal (or run fatfish init)." "$tmp/out" ||
  bad "release, macOS FATFISH_APP_DIR: want app installed into custom dir (exit $st)"

# Exercise the public download URLs without contacting GitHub. Serve the
# same fixture for either channel so the requested URLs decide the test.
cat >"$tmp/relbin/curl" <<'EOF'
#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) shift; dest=$1 ;;
    https://*) url=$1 ;;
  esac
  shift
done
printf '%s\n' "$url" >>"$REQUESTS"
cp "$FIXTURES/${url##*/}" "$dest"
EOF
chmod +x "$tmp/relbin/curl"
check_release_urls() {
  archive="https://github.com/kristianernst/fatfish/releases/$4/fatfish-$3.tar.gz"
  printf '%s\n' "$archive" "$archive.sha256" >"$tmp/expected"
  : >"$tmp/requests"
  rm -rf "$tmp/rdest"
  release "$1" "$2" FATFISH_RELEASE_URL= FATFISH_SKIP_CODESIGN=1 \
    FIXTURES="$rel" REQUESTS="$tmp/requests" ${5+"FATFISH_VERSION=$5"}
  if [ "$st" -ne 0 ] || ! cmp -s "$tmp/expected" "$tmp/requests"; then
    diff -u "$tmp/expected" "$tmp/requests" >>"$tmp/err" || :
    bad "release, $3: expected archive and checksum under $4 (exit $st)"
  fi
}
check_release_urls Darwin arm64 macos-arm64 latest/download
check_release_urls Linux x86_64 linux-x86_64 latest/download
check_release_urls Darwin arm64 macos-arm64 download/v9.9.5-alpha.1 v9.9.5-alpha.1
check_release_urls Linux x86_64 linux-x86_64 download/v9.9.5-alpha.1 v9.9.5-alpha.1
rm "$tmp/relbin/curl"

rm -rf "$tmp/rdest"
echo "0000000000000000000000000000000000000000000000000000000000000000  fatfish-linux-x86_64.tar.gz" \
  >"$rel/fatfish-linux-x86_64.tar.gz.sha256"
release Linux x86_64
[ "$st" -ne 0 ] && grep -q 'sha256 mismatch' "$tmp/err" && [ ! -e "$tmp/rdest" ] ||
  bad "release, bad sha256: want a refusal and nothing installed (exit $st)"
release Linux aarch64
[ "$st" -ne 0 ] && grep -q 'no prebuilt fatfish for Linux aarch64' "$tmp/err" ||
  bad "release, Linux aarch64: want a refusal (exit $st)"

# smoke.sh gives fatfish its own XDG_RUNTIME_DIR, mode 700, inside its temp
# dir (not the caller's). The fake records its env and fails init, so smoke
# stops at the first step.
cat >"$tmp/envfish" <<EOF
#!/bin/sh
{ echo "\$FATFISH_HOME"; echo "\$XDG_RUNTIME_DIR"; ls -ld "\$XDG_RUNTIME_DIR"; } >"$tmp/env.rec" 2>&1
exit 1
EOF
chmod +x "$tmp/envfish"
mkdir -p "$tmp/smokehome" "$tmp/callerrun"
st=0
env -i PATH="$PATH" HOME="$tmp/smokehome" XDG_RUNTIME_DIR="$tmp/callerrun" \
  /bin/sh "$root/scripts/smoke.sh" "$tmp/envfish" >"$tmp/out" 2>"$tmp/err" || st=$?
ffhome="$(sed -n 1p "$tmp/env.rec" 2>/dev/null)"
rundir="$(sed -n 2p "$tmp/env.rec" 2>/dev/null)"
if [ "$st" -ne 1 ] || ! grep -q '^FAIL init' "$tmp/out" || [ -z "$ffhome" ] ||
  [ "$rundir" != "${ffhome%/ff}/run" ] || ! sed -n 3p "$tmp/env.rec" | grep -q '^drwx------'; then
  sed 's/^/  env: /' "$tmp/env.rec" >>"$tmp/err" 2>/dev/null || :
  bad "smoke.sh: want XDG_RUNTIME_DIR=<its temp dir>/run, mode 700 (exit $st)"
fi

# macOS install-bin.sh preserves local signing identities across ad-hoc updates
# without touching the host keychain (verified via stubbed uname/codesign/security).
cs_tmp="$tmp/codesign-test"
mkdir -p "$cs_tmp/stub" "$cs_tmp/pkg/fatfish.app/Contents/MacOS" "$cs_tmp/apps" "$cs_tmp/bin" "$cs_tmp/home"
cat >"$cs_tmp/pkg/fatfish" <<'EOF'
#!/bin/sh
echo "fatfish 0.2.4 (synthetic)"
EOF
chmod +x "$cs_tmp/pkg/fatfish"
printf '#!/bin/sh\nexit 0\n' >"$cs_tmp/pkg/fatfish.app/Contents/MacOS/fatfish"
chmod +x "$cs_tmp/pkg/fatfish.app/Contents/MacOS/fatfish"
cat >"$cs_tmp/stub/uname" <<'EOF'
#!/bin/sh
if [ "${1:-}" = -s ] || [ $# -eq 0 ]; then echo Darwin; else echo arm64; fi
EOF
chmod +x "$cs_tmp/stub/uname"
cat >"$cs_tmp/stub/security" <<'EOF'
#!/bin/sh
if [ -n "${STUB_IDENTITIES:-}" ]; then
  printf '%s\n' "$STUB_IDENTITIES"
  exit 0
fi
cat <<'OUT'
  1) 0000000000000000000000000000000000000000 "Apple Development: dev@example.com (TEAM123)" (CSSMERR_TP_CERT_EXPIRED)
  2) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Apple Development: dev@example.com (TEAM123)"
  3) BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB "fatfish" (CSSMERR_TP_NOT_TRUSTED)
  4) CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC "expired-cert" (CSSMERR_TP_CERT_EXPIRED)
OUT
EOF
chmod +x "$cs_tmp/stub/security"
cat >"$cs_tmp/stub/codesign" <<'EOF'
#!/bin/sh
case "$1" in
  -dvv)
    if [ -f "$2/Contents/sig" ]; then
      cat "$2/Contents/sig" >&2
    else
      echo "Signature=adhoc" >&2
    fi
    exit 0
    ;;
  -dr)
    if [ -f "$3/Contents/req" ]; then
      cat "$3/Contents/req"
    fi
    exit 0
    ;;
  -d)
    echo '<plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/></dict></plist>'
    exit 0
    ;;
  --force)
    [ "${STUB_CODESIGN_FAIL:-0}" = 1 ] && exit 1
    printf '%s\n' "$@" >"$STUB_LOG"
    sign_id=""
    ent_seen=no
    prev=""
    for arg in "$@"; do
      if [ "$prev" = --sign ]; then sign_id="$arg"; fi
      if [ "$prev" = --entitlements ] && [ -s "$arg" ] && grep -q 'audio-input' "$arg"; then ent_seen=yes; fi
      prev="$arg"
    done
    # Last argument is the bundle path.
    for last in "$@"; do :; done
    auth="$sign_id"
    case "$sign_id" in
      AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA) auth="Apple Development: dev@example.com (TEAM123)" ;;
      BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB) auth="fatfish" ;;
      DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD) auth="Developer ID Application: Example Corp (DEV999)" ;;
    esac
    printf 'Authority=%s\nSignArg=%s\nEntitlements=%s\n' "$auth" "$sign_id" "$ent_seen" >"$last/Contents/sig"
    exit 0
    ;;
  --verify)
    exit 0
    ;;
esac
exit 1
EOF
chmod +x "$cs_tmp/stub/codesign"

run_cs_install() {
  rm -f "$cs_tmp/cs.log"
  st=0
  env -i PATH="$cs_tmp/stub:$PATH" HOME="$cs_tmp/home" \
    FATFISH_BIN_DIR="$cs_tmp/bin" FATFISH_APP_DIR="$cs_tmp/apps" \
    STUB_LOG="$cs_tmp/cs.log" "$@" \
    /bin/sh "$root/scripts/install-bin.sh" "$cs_tmp/pkg" >"$tmp/out" 2>"$tmp/err" || st=$?
}

# 1. Existing Apple Development authority is preserved via unambiguous SHA-1 (skipping expired duplicate CN) + entitlements kept.
rm -rf "$cs_tmp/apps/fatfish.app"
mkdir -p "$cs_tmp/apps/fatfish.app/Contents"
printf 'Authority=Apple Development: dev@example.com (TEAM123)\n' >"$cs_tmp/apps/fatfish.app/Contents/sig"
rm -f "$cs_tmp/pkg/fatfish.app/Contents/sig"
run_cs_install
if [ "$st" -ne 0 ] || ! grep -qx 'Authority=Apple Development: dev@example.com (TEAM123)' "$cs_tmp/apps/fatfish.app/Contents/sig" ||
  ! grep -qx 'SignArg=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' "$cs_tmp/apps/fatfish.app/Contents/sig" ||
  ! grep -qx 'Entitlements=yes' "$cs_tmp/apps/fatfish.app/Contents/sig"; then
  bad "install-bin.sh codesign: want existing Apple Development authority via non-expired SHA-1 + entitlements preserved (exit $st)"
fi

# 2. Fresh install (no existing app) falls back to local "fatfish" cert when present.
rm -rf "$cs_tmp/apps/fatfish.app"
run_cs_install
if [ "$st" -ne 0 ] || ! grep -qx 'Authority=fatfish' "$cs_tmp/apps/fatfish.app/Contents/sig" ||
  ! grep -qx 'SignArg=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB' "$cs_tmp/apps/fatfish.app/Contents/sig" ||
  ! grep -qx 'Entitlements=yes' "$cs_tmp/apps/fatfish.app/Contents/sig"; then
  bad "install-bin.sh codesign: want fresh install to sign with local fatfish cert SHA-1 (exit $st)"
fi

# 3. Ad-hoc upgrade with no "fatfish" cert prefers valid Developer ID Application over Apple Development.
rm -rf "$cs_tmp/apps/fatfish.app"
mkdir -p "$cs_tmp/apps/fatfish.app/Contents"
printf 'Signature=adhoc\n' >"$cs_tmp/apps/fatfish.app/Contents/sig"
run_cs_install STUB_IDENTITIES="$(printf '  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Apple Development: dev@example.com (TEAM123)"\n  2) DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD "Developer ID Application: Example Corp (DEV999)"')"
if [ "$st" -ne 0 ] || ! grep -qx 'Authority=Developer ID Application: Example Corp (DEV999)' "$cs_tmp/apps/fatfish.app/Contents/sig" ||
  ! grep -qx 'SignArg=DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD' "$cs_tmp/apps/fatfish.app/Contents/sig"; then
  bad "install-bin.sh codesign: want ad-hoc upgrade to prefer valid Developer ID Application cert (exit $st)"
fi

# 4. Ad-hoc upgrade with no "fatfish" or Developer ID cert falls back to valid Apple Development cert.
rm -rf "$cs_tmp/apps/fatfish.app"
mkdir -p "$cs_tmp/apps/fatfish.app/Contents"
printf 'Signature=adhoc\n' >"$cs_tmp/apps/fatfish.app/Contents/sig"
run_cs_install STUB_IDENTITIES='  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Apple Development: dev@example.com (TEAM123)"'
if [ "$st" -ne 0 ] || ! grep -qx 'Authority=Apple Development: dev@example.com (TEAM123)' "$cs_tmp/apps/fatfish.app/Contents/sig" ||
  ! grep -qx 'SignArg=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' "$cs_tmp/apps/fatfish.app/Contents/sig"; then
  bad "install-bin.sh codesign: want ad-hoc upgrade to fall back to valid Apple Development cert (exit $st)"
fi

# 5. Untrusted or expired Apple Development certs are NOT selected as fallback (bundle stays ad-hoc).
rm -rf "$cs_tmp/apps/fatfish.app"
run_cs_install STUB_IDENTITIES="$(printf '  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Apple Development: untrusted@example.com (T1)" (CSSMERR_TP_NOT_TRUSTED)\n  2) CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC "Developer ID Application: Expired (T2)" (CSSMERR_TP_CERT_EXPIRED)')"
if [ "$st" -ne 0 ] || [ -e "$cs_tmp/cs.log" ]; then
  bad "install-bin.sh codesign: must skip untrusted/expired Apple Development and Developer ID fallbacks (exit $st)"
fi

# 6. Developer ID signed release bundle is NOT overwritten with local self-signed cert.
printf 'Authority=Developer ID Application: Example Corp (DEV999)\n' >"$cs_tmp/pkg/fatfish.app/Contents/sig"
run_cs_install
if [ "$st" -ne 0 ] || [ -e "$cs_tmp/cs.log" ] ||
  ! grep -qx 'Authority=Developer ID Application: Example Corp (DEV999)' "$cs_tmp/apps/fatfish.app/Contents/sig"; then
  bad "install-bin.sh codesign: must not overwrite certificate-signed release bundle (exit $st)"
fi
rm -f "$cs_tmp/pkg/fatfish.app/Contents/sig"

# 7. Locked keychain / failed codesign falls back cleanly on fresh install.
rm -rf "$cs_tmp/apps/fatfish.app"
run_cs_install STUB_CODESIGN_FAIL=1
if [ "$st" -ne 0 ] || [ ! -x "$cs_tmp/apps/fatfish.app/Contents/MacOS/fatfish" ]; then
  bad "install-bin.sh codesign: failed local re-sign should fall back to release bundle cleanly (exit $st)"
fi

# 8. Exact leaf certificate hash from existing designated requirement wins over another cert with same CN.
rm -rf "$cs_tmp/apps/fatfish.app"
mkdir -p "$cs_tmp/apps/fatfish.app/Contents"
printf 'Authority=fatfish\n' >"$cs_tmp/apps/fatfish.app/Contents/sig"
printf 'designated => identifier "org.fatfish.app" and certificate leaf = H"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"\n' >"$cs_tmp/apps/fatfish.app/Contents/req"
run_cs_install STUB_IDENTITIES="$(printf '  1) BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB "fatfish" (CSSMERR_TP_NOT_TRUSTED)\n  2) EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE "fatfish" (CSSMERR_TP_NOT_TRUSTED)')"
if [ "$st" -ne 0 ] || ! grep -qx 'SignArg=EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE' "$cs_tmp/apps/fatfish.app/Contents/sig"; then
  bad "install-bin.sh codesign: want exact previous leaf SHA-1 preserved when multiple certs share CN (exit $st)"
fi

# 9. With FATFISH_REQUIRE_CODESIGN_PRESERVE=1, failed re-sign over cert-signed app aborts and preserves old app.
rm -rf "$cs_tmp/apps/fatfish.app"
mkdir -p "$cs_tmp/apps/fatfish.app/Contents"
printf 'Authority=fatfish\n' >"$cs_tmp/apps/fatfish.app/Contents/sig"
printf 'keep-existing\n' >"$cs_tmp/apps/fatfish.app/Contents/marker"
run_cs_install STUB_CODESIGN_FAIL=1 FATFISH_REQUIRE_CODESIGN_PRESERVE=1
if [ "$st" -eq 0 ] || ! grep -qx 'keep-existing' "$cs_tmp/apps/fatfish.app/Contents/marker" ||
  ! grep -q 'could not re-sign' "$tmp/err"; then
  bad "install-bin.sh codesign: FATFISH_REQUIRE_CODESIGN_PRESERVE=1 must abort without downgrading existing cert-signed app (exit $st)"
fi

if [ "$fails" -ne 0 ]; then
  echo "test-install: $fails check(s) failed" >&2
  exit 1
fi
echo "test-install: ok"
