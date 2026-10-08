#!/bin/sh
# Offline test of scripts/install.sh and scripts/smoke.sh (BRA-235). Run by
# scripts/check.sh: no real cargo build, no network. Checks:
#   - both scripts parse (sh -n, and dash -n where dash exists);
#   - no cargo on PATH: install.sh exits non-zero and prints the rustup line;
#   - an unsupported OS (fake uname): install.sh refuses;
#   - fake cargo + fake built binary: install.sh installs it atomically into
#     FATFISH_BIN_DIR and prints its --version; twice (rerun = upgrade, by
#     rename: the inode changes);
#   - a binary whose --version prints nothing: install.sh fails;
#   - a binary without --version (exit 64): the version command is used,
#     and must print something too.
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

for s in scripts/install.sh scripts/smoke.sh; do
  sh -n "$s" || bad "sh -n $s"
  if command -v dash >/dev/null 2>&1; then
    dash -n "$s" || bad "dash -n $s"
  fi
done

# A PATH dir with only the tools install.sh uses, plus fakes.
bin="$tmp/bin"
mkdir -p "$bin"
for tool in dirname uname sed mkdir mktemp cp chmod mv rm; do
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
fake cargo 'exit 0'
fake rustup 'exit 0'
for tool in cc make perl; do fake "$tool" 'exit 0'; done
fake xcode-select 'echo /Library/Developer/CommandLineTools'
mkdir -p "$tmp/target/release"
printf '#!/bin/sh\necho "fatfish 9.9.9 (test)"\n' >"$tmp/target/release/fatfish"
chmod +x "$tmp/target/release/fatfish"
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
[ "$(ls -A "$tmp/dest")" = fatfish ] || bad "fake build: temp file left in $tmp/dest"
[ ! -e "$tmp/home/.config" ] && [ ! -e "$tmp/home/.local/share" ] ||
  bad "install.sh wrote under HOME"

printf '#!/bin/sh\nexit 0\n' >"$tmp/target/release/fatfish"
install
[ "$st" -ne 0 ] && grep -q 'printed nothing' "$tmp/err" || bad "silent --version: want a failure (exit $st)"

# A build without --version (usage, exit 64) falls back to the version command.
printf '#!/bin/sh\n[ "$1" = version ] || exit 64\necho "fatfish 9.9.8 (old)"\n' \
  >"$tmp/target/release/fatfish"
install
[ "$st" -eq 0 ] && grep -q 'fatfish 9.9.8 (old)' "$tmp/out" || bad "no --version: want the version command (exit $st)"
printf '#!/bin/sh\n[ "$1" = version ] || exit 64\n' >"$tmp/target/release/fatfish"
install
[ "$st" -ne 0 ] && grep -q 'version printed nothing' "$tmp/err" || bad "no --version, silent version: want a failure (exit $st)"

if [ "$fails" -ne 0 ]; then
  echo "test-install: $fails check(s) failed" >&2
  exit 1
fi
echo "test-install: ok"
