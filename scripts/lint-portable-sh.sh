#!/bin/sh
# Fail closed on common GNU-only shell patterns in scripts/*.sh so macOS /
# BSD check.sh does not stop early on sed -i, grep -P, readlink -f, date -d,
# or stat -c.
#
# Allowlist: put "portable-sh:allow" on the same line as a deliberate,
# guarded use (for example documenting the ban).
#
# Usage:
#   sh scripts/lint-portable-sh.sh           # self-test + scan
#   sh scripts/lint-portable-sh.sh --scan    # scan only
#   sh scripts/lint-portable-sh.sh --self-test
set -eu
cd "$(dirname "$0")/.."
root=$PWD
mode=${1:-}
fails=0

ok() { echo "ok   $1"; }
fail() {
  echo "FAIL $1: $2" >&2
  fails=$((fails + 1))
}

# Scan one file. Exit 0 if clean, 1 if hits found (messages on stderr).
scan_file() {
  f=$1
  rel=${f#"$root/"}
  case "$rel" in
    "$f") rel=$f ;;
  esac
  # mawk-safe patterns (avoid [[:alnum:]] inside [^..._]).
  # Token checks via field splitting on a normalized line.
  awk -v rel="$rel" '
    /portable-sh:allow/ { next }
    /^[ \t]*#/ { next }
    {
      line = $0
      # Drop quoted strings roughly so sed "s/.../i" flags are less noisy:
      # we only care about the sed/grep argv form.
      n = split(line, toks, /[ \t]+/)
      for (i = 1; i <= n; i++) {
        t = toks[i]
        if (t == "sed") {
          for (j = i + 1; j <= n; j++) {
            o = toks[j]
            if (o ~ /^-/) {
              # -i, -i.bak, -i"", -ei, -n i mixed: any option whose letters
              # include a lone in-place i after the dash group starts.
              # Match -i, -iSUFFIX, or -Xi where X are other short opts and
              # i is present as GNU in-place (common: -i, -i.bak).
              if (o ~ /^-i/ || o == "-i") {
                printf "FAIL portable-sh %s:%d: sed -i (use temp+mv)\n", rel, NR > "/dev/stderr"
                bad++
                break
              }
            } else if (o ~ /^[^-]/ && o != "") {
              break
            }
          }
        }
        if (t == "grep") {
          for (j = i + 1; j <= n; j++) {
            o = toks[j]
            if (o ~ /^-/ ) {
              if (o ~ /P/ || o == "--perl-regexp") {
                printf "FAIL portable-sh %s:%d: grep -P\n", rel, NR > "/dev/stderr"
                bad++
                break
              }
            } else {
              break
            }
          }
        }
        if (t == "readlink") {
          for (j = i + 1; j <= n; j++) {
            o = toks[j]
            if (o ~ /^-/) {
              if (o ~ /f/ || o == "--canonicalize" || o == "--canonicalize-existing" || o == "--canonicalize-missing") {
                printf "FAIL portable-sh %s:%d: readlink -f\n", rel, NR > "/dev/stderr"
                bad++
                break
              }
            } else {
              break
            }
          }
        }
        if (t == "date") {
          for (j = i + 1; j <= n; j++) {
            o = toks[j]
            if (o ~ /^-/) {
              if (o == "-d" || o ~ /^-d/ || o == "--date" || o ~ /^--date=/) {
                printf "FAIL portable-sh %s:%d: date -d\n", rel, NR > "/dev/stderr"
                bad++
                break
              }
            } else {
              break
            }
          }
        }
        if (t == "stat") {
          for (j = i + 1; j <= n; j++) {
            o = toks[j]
            if (o ~ /^-/) {
              if (o == "-c" || o ~ /^-c/ || o == "--format" || o ~ /^--format=/) {
                printf "FAIL portable-sh %s:%d: stat -c\n", rel, NR > "/dev/stderr"
                bad++
                break
              }
            } else {
              break
            }
          }
        }
      }
    }
    END { exit(bad + 0) }
  ' "$f"
}

scan_tree() {
  for f in scripts/*.sh; do
    [ -f "$f" ] || continue
    # This file documents the bans in prose and argv examples; skip self.
    case "$f" in
      scripts/lint-portable-sh.sh) continue ;;
    esac
    if ! scan_file "$root/$f"; then
      fails=$((fails + 1))
    fi
  done
}

self_test() {
  st=$(mktemp -d "${TMPDIR:-/tmp}/lint-portable-sh.XXXXXX")
  printf '%s\n' '#!/bin/sh' "sed -i 's/a/b/' f" >"$st/bad.sh"
  if scan_file "$st/bad.sh" 2>"$st/bad.err"; then
    fail "self-test-sed-i" "planted sed -i was not caught"
    sed 's/^/  /' "$st/bad.err" >&2
  else
    if grep -q 'sed -i' "$st/bad.err"; then
      ok "self-test-sed-i: caught planted sed -i 's/a/b/' f"
    else
      fail "self-test-sed-i" "failed for another reason"
      sed 's/^/  /' "$st/bad.err" >&2
    fi
  fi
  printf '%s\n' '#!/bin/sh' 'sed "s/a/b/" f >tmp && mv tmp f' >"$st/good.sh"
  if scan_file "$st/good.sh" 2>"$st/good.err"; then
    ok "self-test-clean: temp+mv sed passes"
  else
    fail "self-test-clean" "clean file was rejected"
    sed 's/^/  /' "$st/good.err" >&2
  fi
  printf '%s\n' '#!/bin/sh' "sed -i 's/a/b/' f  # portable-sh:allow test fixture" >"$st/allow.sh"
  if scan_file "$st/allow.sh" 2>"$st/allow.err"; then
    ok "self-test-allow: portable-sh:allow skips sed -i"
  else
    fail "self-test-allow" "allowlist did not skip"
    sed 's/^/  /' "$st/allow.err" >&2
  fi
  printf '%s\n' '#!/bin/sh' 'grep -P foo bar' >"$st/grepp.sh"
  if scan_file "$st/grepp.sh" 2>"$st/grepp.err"; then
    fail "self-test-grep-P" "planted grep -P was not caught"
  else
    ok "self-test-grep-P: caught planted grep -P"
  fi
  printf '%s\n' '#!/bin/sh' 'pgrep -P "$$" python3' >"$st/pgrep.sh"
  if scan_file "$st/pgrep.sh" 2>"$st/pgrep.err"; then
    ok "self-test-pgrep: pgrep -P not treated as grep -P"
  else
    fail "self-test-pgrep" "pgrep -P was wrongly flagged"
    sed 's/^/  /' "$st/pgrep.err" >&2
  fi
  rm -rf "$st"
}

case "$mode" in
  --self-test) self_test ;;
  --scan) scan_tree ;;
  "")
    self_test
    scan_tree
    ;;
  *)
    echo "usage: sh scripts/lint-portable-sh.sh [--self-test|--scan]" >&2
    exit 64
    ;;
esac

if [ "$fails" -ne 0 ]; then
  echo "lint-portable-sh: $fails failure(s)" >&2
  exit 1
fi
echo "lint-portable-sh: ok"
exit 0
