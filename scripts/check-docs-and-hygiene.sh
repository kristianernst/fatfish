#!/bin/sh
# Repo hygiene, markdown path integrity, synthetic-test isolation, and Swift
# zero-network / zero-WebKit / zero-Keychain source guard.
# Offline; needs sh, rg, and python3. Run by scripts/check.sh and CI.
# Usage: sh scripts/check-docs-and-hygiene.sh [repo-root]
# Exit: 0 clean, 1 on any violation, 2 if rg/python3 is missing.
set -eu
if [ $# -gt 0 ]; then
  cd "$1"
else
  cd "$(dirname "$0")/.."
fi
if ! command -v rg >/dev/null 2>&1; then
  echo "hygiene: ripgrep (rg) is required" >&2
  exit 2
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "hygiene: python3 is required" >&2
  exit 2
fi

fails=0

# 1. Legacy names, ticket tags, and leaked internal paths/names.
# Excluded: CHANGELOG.md (historical release notes), vendor/, target/, .git/,
# and the hygiene guard + its self-test.
legacy_pat='(fatfish-spikes|owner-ui|SHA256SUMS\.txt|\b(?:BRA|FAT)-[0-9]+\b|/opt/cursor|/workspace/lars|Carbon H6|\bGeorge\b|\bRyan\b|\bformat-2\b)'
status=0
hits="$(rg --no-config --no-heading --line-number --color never -i \
  --glob '!/target/' --glob '!/vendor/' --glob '!/.git/' \
  --glob '!/native/FatfishApp/.build/' --glob '!/dist/' \
  --glob '!/CHANGELOG.md' \
  --glob '!/scripts/check-docs-and-hygiene.sh' \
  --glob '!/scripts/test-hygiene.sh' \
  -e "$legacy_pat" . 2>/dev/null)" || status=$?
if [ "$status" -eq 0 ]; then
  echo "hygiene: FAIL legacy or internal identifier leaked:" >&2
  printf '%s\n' "$hits" | sed 's/^/  /' >&2
  fails=$((fails + 1))
elif [ "$status" -ne 1 ]; then
  echo "hygiene: rg failed (exit $status) on legacy scan" >&2
  exit 2
fi

# 2. Markdown relative link and concrete repo-path integrity.
if ! python3 - <<'PY'
import os, re, sys

root = os.getcwd()
skip_dirs = {".git", "target", "vendor", ".build", "dist"}
link_re = re.compile(r'\[[^\]]*\]\(([^)\s]+)\)')
code_re = re.compile(r'`([^`\n]+)`')
path_re = re.compile(
    r'^(?:\./)?((?:src|walker|native|scripts|tests|docs|plugins|\.agents|vendor)/[A-Za-z0-9._/@-]+)$'
)
errors = []

for dirpath, dirnames, filenames in os.walk(root):
    rel_dir = os.path.relpath(dirpath, root)
    dirnames[:] = [
        d for d in dirnames
        if d not in skip_dirs and not (rel_dir == "tests" and d == "fixtures")
    ]
    for fname in sorted(filenames):
        if not fname.endswith(".md"):
            continue
        full = os.path.join(dirpath, fname)
        rel = os.path.relpath(full, root)
        if rel.startswith("tests/fixtures/") or rel == "CHANGELOG.md":
            continue
        with open(full, "r", encoding="utf-8", errors="replace") as f:
            in_fence = False
            for lineno, line in enumerate(f, 1):
                stripped = line.lstrip()
                if stripped.startswith("```"):
                    in_fence = not in_fence
                    continue
                if in_fence:
                    continue
                for m in link_re.finditer(line):
                    target = m.group(1)
                    if target.startswith(("http://", "https://", "mailto:", "#")):
                        continue
                    path_part = target.split("#", 1)[0].split("?", 1)[0]
                    if not path_part:
                        continue
                    resolved = os.path.normpath(os.path.join(dirpath, path_part))
                    if not os.path.exists(resolved):
                        errors.append(f"  {rel}:{lineno}: broken link ({target})")
                for m in code_re.finditer(line):
                    token = m.group(1).strip()
                    if any(ch in token for ch in ("*", "<", ">", "{", "}", " ", "\t", "$", "...")):
                        continue
                    pm = path_re.match(token)
                    if not pm:
                        continue
                    candidate = pm.group(1).rstrip("/")
                    if not os.path.exists(os.path.join(root, candidate)):
                        errors.append(f"  {rel}:{lineno}: dead repo path `{token}`")

if errors:
    print("hygiene: FAIL dead markdown link or repo path:", file=sys.stderr)
    for e in errors:
        print(e, file=sys.stderr)
    sys.exit(1)
PY
then
  fails=$((fails + 1))
fi

# 3. Synthetic test isolation: no Keychain API calls in Rust or Swift tests.
keychain_pat='\b(SecItem[A-Za-z0-9_]*|kSecClass[A-Za-z0-9_]*|SecKeychain[A-Za-z0-9_]*|SecAccessControl[A-Za-z0-9_]*)\b'
for dir in tests native/FatfishApp/Tests; do
  [ -d "$dir" ] || continue
  status=0
  hits="$(rg --no-config --no-heading --line-number --color never -e "$keychain_pat" "$dir" 2>/dev/null)" || status=$?
  if [ "$status" -eq 0 ]; then
    echo "hygiene: FAIL Keychain API referenced in $dir (tests must stay synthetic):" >&2
    printf '%s\n' "$hits" | sed 's/^/  /' >&2
    fails=$((fails + 1))
  elif [ "$status" -ne 1 ]; then
    echo "hygiene: rg failed (exit $status) on keychain scan" >&2
    exit 2
  fi
done

# 4. Swift zero-WebKit, zero-Keychain, and isolated-network source guard.
# WebKit, Network, and Keychain APIs are banned everywhere in Swift app/library sources.
# URLSession is banned everywhere except the single opt-in ReleaseUpdater.swift, which must
# never touch journal/key state or plain HTTP.
swift_hard_ban='(\bimport\s+(WebKit|Network)\b|\b(WKWebView|NWConnection|NWListener|CFStreamCreatePairWithSocketToHost|SecItem[A-Za-z0-9_]*|kSecClass[A-Za-z0-9_]*)\b)'
for dir in native/FatfishApp/App native/FatfishApp/Sources; do
  [ -d "$dir" ] || continue
  status=0
  hits="$(rg --no-config --no-heading --line-number --color never --glob '*.swift' -e "$swift_hard_ban" "$dir" 2>/dev/null)" || status=$?
  if [ "$status" -eq 0 ]; then
    echo "hygiene: FAIL forbidden Swift WebKit/Network/Keychain API in $dir:" >&2
    printf '%s\n' "$hits" | sed 's/^/  /' >&2
    fails=$((fails + 1))
  elif [ "$status" -ne 1 ]; then
    echo "hygiene: rg failed (exit $status) on Swift hard guard" >&2
    exit 2
  fi
  status=0
  hits="$(rg --no-config --no-heading --line-number --color never --glob '*.swift' \
    --glob '!**/ReleaseUpdater.swift' -e '\bURLSession\b' "$dir" 2>/dev/null)" || status=$?
  if [ "$status" -eq 0 ]; then
    echo "hygiene: FAIL URLSession outside audited ReleaseUpdater.swift in $dir:" >&2
    printf '%s\n' "$hits" | sed 's/^/  /' >&2
    fails=$((fails + 1))
  elif [ "$status" -ne 1 ]; then
    echo "hygiene: rg failed (exit $status) on Swift URLSession guard" >&2
    exit 2
  fi
done
updater_file="native/FatfishApp/Sources/FatfishAppKit/ReleaseUpdater.swift"
if [ -f "$updater_file" ]; then
  status=0
  hits="$(rg --no-config --no-heading --line-number --color never \
    -e '(\bFatfishClient\b|\bFatfishTransport\b|agents\.key|http://)' "$updater_file" 2>/dev/null)" || status=$?
  if [ "$status" -eq 0 ]; then
    echo "hygiene: FAIL ReleaseUpdater.swift must stay isolated from journal/key state and plain HTTP:" >&2
    printf '%s\n' "$hits" | sed 's/^/  /' >&2
    fails=$((fails + 1))
  elif [ "$status" -ne 1 ]; then
    echo "hygiene: rg failed (exit $status) on ReleaseUpdater isolation guard" >&2
    exit 2
  fi
fi

# 5. Rust JSON serialization must propagate errors, never silently turn into null.
if [ -d src ]; then
  status=0
  hits="$(rg --no-config --no-heading --line-number --color never --glob '*.rs' \
    -e 'to_value\([^)]*\)\.unwrap_or\((serde_json::)?Value::Null\)' src 2>/dev/null)" || status=$?
  if [ "$status" -eq 0 ]; then
    echo "hygiene: FAIL serde_json::to_value(...).unwrap_or(Value::Null) swallows serialization errors:" >&2
    printf '%s\n' "$hits" | sed 's/^/  /' >&2
    fails=$((fails + 1))
  elif [ "$status" -ne 1 ]; then
    echo "hygiene: rg failed (exit $status) on Rust serialization guard" >&2
    exit 2
  fi
fi

# 6. Headless Swift AppKit tests: NSMenu.performActionForItem silently no-ops
# unless NSApplication.shared is initialized (order-dependent flake under swift test).
if [ -d native/FatfishApp/Tests ]; then
  if ! python3 - <<'PY'
import os, sys

errors = []
for dirpath, _, filenames in os.walk("native/FatfishApp/Tests"):
    for fn in sorted(filenames):
        if not fn.endswith(".swift"):
            continue
        path = os.path.join(dirpath, fn)
        txt = open(path, "r", encoding="utf-8", errors="replace").read()
        if "performActionForItem" in txt and "NSApplication.shared" not in txt:
            errors.append(f"  {path}: calls performActionForItem without initializing NSApplication.shared")
if errors:
    print("hygiene: FAIL headless AppKit menu test flake:", file=sys.stderr)
    for e in errors:
        print(e, file=sys.stderr)
    sys.exit(1)
PY
  then
    fails=$((fails + 1))
  fi
fi

if [ "$fails" -ne 0 ]; then
  echo "hygiene: $fails check(s) failed" >&2
  exit 1
fi
echo "hygiene: ok"
