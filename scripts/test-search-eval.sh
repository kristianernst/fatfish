#!/bin/sh
# Offline proofs for FAT-5 search-eval P2s: not a product bin, exclusive temp
# dir (pre-planted path survives). Does not run the full eval scoring.
# Usage: sh scripts/test-search-eval.sh
set -eu
cd "$(dirname "$0")/.."
root="$PWD"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/test-search-eval.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
fails=0

ok() { echo "ok   $1"; }
fail() {
  echo "FAIL $1: $2" >&2
  fails=$((fails + 1))
}

# --- not a product bin ---
export PATH="${HOME}/.cargo/bin:${PATH:-}"
bins="$(cargo metadata --no-deps --format-version 1 \
  | python3 -c 'import json,sys; m=json.load(sys.stdin)
for p in m["packages"]:
  if p["name"]=="fatfish-spikes":
    print(" ".join(sorted(t["name"] for t in p["targets"] if "bin" in t["kind"])))')"
case " $bins " in
  *" search-eval "*) fail "not-a-bin" "search-eval still a bin target: $bins" ;;
  *) ok "not-a-bin: search-eval absent from bin targets ($bins)" ;;
esac
examples="$(cargo metadata --no-deps --format-version 1 \
  | python3 -c 'import json,sys; m=json.load(sys.stdin)
for p in m["packages"]:
  if p["name"]=="fatfish-spikes":
    print(" ".join(sorted(t["name"] for t in p["targets"] if "example" in t["kind"])))')"
case " $examples " in
  *" search-eval "*) ok "example-target: search-eval listed ($examples)" ;;
  *) fail "example-target" "search-eval missing from examples: $examples" ;;
esac

# Source must not remove_dir_all a predictable eval path before create.
if grep -n 'remove_dir_all.*fatfish-search-eval\|fatfish-search-eval.*remove_dir_all' \
  examples/search-eval.rs >/dev/null 2>&1; then
  fail "no-rm-predictable" "examples/search-eval.rs still remove_dir_alls fatfish-search-eval-*"
else
  ok "no-rm-predictable: no remove_dir_all of fatfish-search-eval-*"
fi
if grep -n 'create_exclusive_0700\|DirBuilder.*mode(0o700)' examples/search-eval.rs >/dev/null; then
  ok "exclusive-0700: create_exclusive_0700 / mode 0o700 present"
else
  fail "exclusive-0700" "exclusive 0700 create helper missing"
fi

# --- pre-planted FATFISH_SEARCH_EVAL_TEMP must not be followed or removed ---
planted="$tmp/victim"
mkdir -p "$planted"
echo "do-not-delete" >"$planted/precious.txt"
# Existing path (directory): exclusive create must fail; contents survive.
set +e
FATFISH_SEARCH_EVAL_TEMP="$planted" cargo run --locked --quiet --example search-eval \
  >"$tmp/out-dir" 2>"$tmp/err-dir"
ec=$?
set -e
if [ "$ec" -ne 0 ] && grep -q "create $planted" "$tmp/err-dir"; then
  ok "planted-dir: exclusive create refused existing dir"
else
  fail "planted-dir" "expected non-zero and create error, got exit $ec"
  sed 's/^/  err: /' "$tmp/err-dir" >&2
fi
if [ -f "$planted/precious.txt" ] && [ "$(cat "$planted/precious.txt")" = "do-not-delete" ]; then
  ok "planted-dir: contents survived"
else
  fail "planted-dir-survive" "precious.txt missing or changed"
fi

# Existing symlink to victim: must refuse, not follow and wipe.
link="$tmp/eval-link"
ln -s "$planted" "$link"
set +e
FATFISH_SEARCH_EVAL_TEMP="$link" cargo run --locked --quiet --example search-eval \
  >"$tmp/out-link" 2>"$tmp/err-link"
ec=$?
set -e
if [ "$ec" -ne 0 ]; then
  ok "planted-symlink: exclusive create refused existing symlink"
else
  fail "planted-symlink" "expected non-zero when temp is a symlink, got 0"
fi
if [ -f "$planted/precious.txt" ] && [ "$(cat "$planted/precious.txt")" = "do-not-delete" ]; then
  ok "planted-symlink: victim contents survived"
else
  fail "planted-symlink-survive" "symlink target was disturbed"
fi

# Old predictable name pattern must not be wiped as a side effect of a normal run.
old_style="$tmp/fatfish-search-eval-$$"
mkdir -p "$old_style"
echo "keep-me" >"$old_style/marker.txt"
# Run with a forced unique empty path under $tmp so we do not need the full
# score path's wall time beyond a successful create+ingest… still runs full eval.
fresh="$tmp/fresh-eval-home"
set +e
FATFISH_SEARCH_EVAL_TEMP="$fresh" cargo run --locked --quiet --example search-eval \
  >"$tmp/out-ok" 2>"$tmp/err-ok"
ec=$?
set -e
if [ "$ec" -eq 0 ] && grep -q 'search-eval v1 mode=lexical model=none' "$tmp/out-ok"; then
  ok "fresh-temp: eval ok with exclusive empty path + lexical header"
else
  fail "fresh-temp" "expected exit 0 and 'search-eval v1 mode=lexical model=none', got $ec"
  sed 's/^/  err: /' "$tmp/err-ok" >&2
  sed 's/^/  out: /' "$tmp/out-ok" >&2
fi

# Hybrid without an on-disk model must fail clearly (never downloads).
set +e
FATFISH_SEARCH_EVAL_TEMP="$tmp/hybrid-missing"   FATFISH_EVAL_MODEL="$tmp/no-such-model"   FATFISH_EVAL_RUNTIME="$tmp/no-such-runtime.so"   cargo run --locked --quiet --example search-eval -- --mode hybrid   >"$tmp/out-hyb" 2>"$tmp/err-hyb"
ec=$?
set -e
if [ "$ec" -ne 0 ] && grep -qiE 'hybrid model missing|not a directory|never downloads' "$tmp/err-hyb"; then
  ok "hybrid-missing-model: clear refuse, no download"
else
  fail "hybrid-missing-model" "expected non-zero and missing-model message, got $ec"
  sed 's/^/  err: /' "$tmp/err-hyb" >&2
fi
if [ -f "$old_style/marker.txt" ] && [ "$(cat "$old_style/marker.txt")" = "keep-me" ]; then
  ok "old-style-name: sibling fatfish-search-eval-\$\$ untouched"
else
  fail "old-style-name" "old predictable path was disturbed"
fi

if [ "$fails" -ne 0 ]; then
  echo "test-search-eval: $fails failure(s)" >&2
  exit 1
fi
echo "test-search-eval: ok"
exit 0
