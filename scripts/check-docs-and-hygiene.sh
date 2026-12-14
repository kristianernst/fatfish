#!/bin/sh
# Repo hygiene, markdown path integrity, synthetic-test isolation, and Swift
# network isolation / zero-WebKit / zero-Keychain source guard.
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

scan() {
  label="$1"
  message="$2"
  shift 2
  if [ "${1:-}" = "--" ]; then
    shift
  fi
  status=0
  hits="$(rg --no-config --no-heading --line-number --color never "$@" 2>/dev/null)" || status=$?
  if [ "$status" -eq 0 ]; then
    echo "$message" >&2
    printf '%s\n' "$hits" | sed 's/^/  /' >&2
    fails=$((fails + 1))
  elif [ "$status" -ne 1 ]; then
    echo "hygiene: rg failed (exit $status) on $label" >&2
    exit 2
  fi
}

# 1. Legacy names, ticket tags, and leaked internal paths/names.
# Excluded: CHANGELOG.md (historical release notes), vendor/, target/, .git/,
# and the hygiene guard + its self-test.
legacy_pat='(fatfish-spikes|owner-ui|SHA256SUMS\.txt|\b(?:BRA|FAT)-[0-9]+\b|/opt/cursor|/workspace/lars|Carbon H6|\bGeorge\b|\bRyan\b|\bformat-2\b)'
scan "legacy scan" "hygiene: FAIL legacy or internal identifier leaked:" -- -i \
  --glob '!/target/' --glob '!/vendor/' --glob '!/.git/' \
  --glob '!/native/FatfishApp/.build/' --glob '!/dist/' \
  --glob '!/CHANGELOG.md' \
  --glob '!/scripts/check-docs-and-hygiene.sh' \
  --glob '!/scripts/test-hygiene.sh' \
  -e "$legacy_pat" .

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
  scan "keychain scan" \
    "hygiene: FAIL Keychain API referenced in $dir (tests must stay synthetic):" \
    -- -e "$keychain_pat" "$dir"
done

# 4. Swift zero-WebKit, zero-Keychain, and isolated-network source guard.
# WebKit, Network, and Keychain APIs are banned everywhere in Swift app/library sources.
# The main app may only use URLSession in its opt-in release updater.
swift_hard_ban='(\bimport\s+(WebKit|Network)\b|\b(WKWebView|NWConnection|NWListener|CFStreamCreatePairWithSocketToHost|SecItem[A-Za-z0-9_]*|kSecClass[A-Za-z0-9_]*)\b)'
for dir in native/FatfishApp/App native/FatfishApp/Sources; do
  [ -d "$dir" ] || continue
  scan "Swift hard guard" \
    "hygiene: FAIL forbidden Swift WebKit/Network/Keychain API in $dir:" \
    -- --glob '*.swift' -e "$swift_hard_ban" "$dir"
  scan "Swift URLSession guard" \
    "hygiene: FAIL URLSession outside audited ReleaseUpdater.swift in $dir:" \
    -- --glob '*.swift' --glob '!**/ReleaseUpdater.swift' -e '\bURLSession\b' "$dir"
done
updater_file="native/FatfishApp/Sources/FatfishAppKit/ReleaseUpdater.swift"
if [ -f "$updater_file" ]; then
  scan "ReleaseUpdater isolation guard" \
    "hygiene: FAIL ReleaseUpdater.swift must stay isolated from journal/key state and plain HTTP:" \
    -- -e '(\bFatfishClient\b|\bFatfishTransport\b|agents\.key|http://)' "$updater_file"
fi

# The separate opt-in interview helper is a leaf executable. It receives
# reviewed text and at most one chosen PNG on stdin, never a journal handle.
interview_dir=native/FatfishApp/Interview
if [ -d "$interview_dir" ]; then
  scan "Interview helper isolation guard" \
    "hygiene: FAIL interview helper imports app state, capture, or host credentials:" \
    -- --glob '*.swift' -e "$swift_hard_ban" -e "$keychain_pat" \
    -e '\b(FatfishCore|FatfishAppKit|FatfishOnboard|ScreenCaptureKit|AVFoundation|Speech|NSPasteboard|UserDefaults|Process|ProcessInfo|SQLite3)\b|agents\.key|hot\.db|FATFISH_HOME' "$interview_dir"
  scan "Interview helper network guard" \
    "hygiene: FAIL network access outside the audited OpenAI transport or browser callback:" \
    -- --glob '*.swift' --glob "!$interview_dir/OpenAITransport.swift" -e '\bURLSession\b|https://' "$interview_dir"
  scan "Interview helper callback guard" \
    "hygiene: FAIL unaudited loopback listener or browser access:" \
    -- --glob '*.swift' --glob "!$interview_dir/SignIn.swift" -e 'http://|\b(socket|connect|bind|listen|accept|NSWorkspace)\b' "$interview_dir"
  if ! python3 - "$interview_dir" <<'PY'
from pathlib import Path
import re, sys

root = Path(sys.argv[1])
allowed = {
    root / "OpenAITransport.swift": {'"https://auth.openai.com"', '"https://api.openai.com/v1"'},
    root / "SignIn.swift": {r'"http://127.0.0.1:\(port)/auth/callback"'},
}
for source in root.rglob("*.swift"):
    code = source.read_text(encoding="utf-8")
    for literal in allowed.get(source, ()):
        code = code.replace(literal, "")
    if re.search(r"https?://", code, re.IGNORECASE):
        sys.exit(f"hygiene: FAIL unexpected interview helper URL in {source}")
PY
  then
    fails=$((fails + 1))
  fi
fi

# 5. Rust JSON serialization must propagate errors, never silently turn into null.
if [ -d src ]; then
  scan "Rust serialization guard" \
    "hygiene: FAIL serde_json::to_value(...).unwrap_or(Value::Null) swallows serialization errors:" \
    -- --glob '*.rs' \
    -e 'to_value\([^)]*\)\.unwrap_or\((serde_json::)?Value::Null\)' src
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

# 7. Version-sync guard across Cargo.toml, walker/Cargo.toml, project.yml, plugin
# manifests, and any non-0.0.0 semver fallback in AppModel.swift.
if [ -f Cargo.toml ]; then
  if ! python3 - <<'PY'
import json, os, re, sys

def cargo_package_version(path):
    in_pkg = False
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        for raw in f:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            if line.startswith("["):
                in_pkg = (line == "[package]")
                continue
            if in_pkg:
                m = re.match(r'^version\s*=\s*"([^"]+)"$', line)
                if m:
                    return m.group(1)
    return None

errors = []
root_ver = cargo_package_version("Cargo.toml")
if not root_ver:
    errors.append("  Cargo.toml: missing [package] version")
else:
    if os.path.isfile("walker/Cargo.toml"):
        wver = cargo_package_version("walker/Cargo.toml")
        if wver != root_ver:
            errors.append(f"  walker/Cargo.toml: version {wver!r} != Cargo.toml {root_ver!r}")

    proj_path = "native/FatfishApp/project.yml"
    if os.path.isfile(proj_path):
        proj_txt = open(proj_path, "r", encoding="utf-8", errors="replace").read()
        m = re.search(r'^\s*MARKETING_VERSION\s*:\s*["\']?([^\s"\'#]+)["\']?', proj_txt, re.M)
        mver = m.group(1) if m else None
        # macOS keeps a numeric marketing version. Only a separate, explicit
        # alpha field may extend it, and the complete version must match Cargo.
        markers = re.findall(r'^\s*FatfishPrerelease\s*:[ \t]*([^\n#]*)', proj_txt, re.M)
        if not mver or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", mver):
            errors.append(f"  {proj_path}: expected a numeric MARKETING_VERSION, found {mver!r}")
        version = mver
        if markers:
            channel = markers[0].strip().strip("\"'")
            if len(markers) != 1 or not re.fullmatch(r"alpha\.[1-9][0-9]*", channel):
                errors.append(f"  {proj_path}: invalid FatfishPrerelease {markers!r}")
            version = f"{mver}-{channel}"
        if version != root_ver:
            errors.append(f"  {proj_path}: app version {version!r} != Cargo.toml {root_ver!r}")

    for manifest in (
        "plugins/fatfish/.claude-plugin/plugin.json",
        "plugins/fatfish/.codex-plugin/plugin.json",
    ):
        if os.path.isfile(manifest):
            try:
                data = json.load(open(manifest, "r", encoding="utf-8"))
                pver = data.get("version")
            except Exception as exc:
                errors.append(f"  {manifest}: invalid JSON ({exc})")
                continue
            if pver != root_ver:
                errors.append(f"  {manifest}: version {pver!r} != Cargo.toml {root_ver!r}")

    app_model = "native/FatfishApp/App/AppModel.swift"
    if os.path.isfile(app_model):
        semver_str_re = re.compile(r'"(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)"')
        app_ver_ctor_re = re.compile(
            r'AppVersion\s*\(\s*major\s*:\s*(\d+)\s*,\s*minor\s*:\s*(\d+)\s*,\s*patch\s*:\s*(\d+)\s*\)'
        )
        with open(app_model, "r", encoding="utf-8", errors="replace") as f:
            for lineno, raw in enumerate(f, 1):
                code = raw.split("//", 1)[0]
                if not code.strip():
                    continue
                for m in app_ver_ctor_re.finditer(code):
                    ver = f"{m.group(1)}.{m.group(2)}.{m.group(3)}"
                    if ver != "0.0.0" and ver != root_ver:
                        errors.append(
                            f"  {app_model}:{lineno}: AppVersion fallback {ver!r} != Cargo.toml {root_ver!r} (use 0.0.0 sentinel or match Cargo.toml)"
                        )
                if any(tok in code for tok in ("??", "Version", "CFBundleShortVersionString")):
                    for m in semver_str_re.finditer(code):
                        ver = m.group(1)
                        if ver != "0.0.0" and ver != root_ver:
                            errors.append(
                                f"  {app_model}:{lineno}: semver fallback {ver!r} != Cargo.toml {root_ver!r} (use 0.0.0 sentinel or match Cargo.toml)"
                            )

if errors:
    print("hygiene: FAIL version sync mismatch:", file=sys.stderr)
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
