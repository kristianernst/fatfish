#!/bin/sh
# Reproducible synthetic benchmark runner for the Fatfish /onboard roadmap.
#
# Measures:
#   1. Warm Mac native app `/onboard` opening latency, offscreen 2x SwiftUI rasterization,
#      and real process memory (`phys_footprint` / RSS) and CPU across idle phases
#      (via `fatfish.app --synthetic --bench-onboard`, strictly synthetic mode).
#   2. Optional isolated real-engine recall latency (`fatfish mcp` warm ReaderCache + cold CLI)
#      and initial context budget (`onboard start`, `context`, `onboard review`) seeded strictly
#      from existing synthetic fixtures under `tests/fixtures/` inside an exclusive 0700 temp home.
#
# Safety:
#   - Never touches `~/.config/fatfish`, `~/.local/share/fatfish`, Keychain, host permissions,
#     live desktop capture, or network.
#   - Run with an isolated home, including for the app, preflight and version checks.
#   - Aspirational targets are informational only and never gate exit status.
#
# Usage: sh scripts/bench-onboard.sh [options]
#   --app <path>            Path to fatfish.app bundle or binary
#                           (default: target/native/fatfish.app/Contents/MacOS/fatfish)
#   --fatfish <path>        Path to fatfish CLI binary
#                           (default: up-to-date target/release/fatfish, else target/debug/fatfish)
#   --skip-app              Skip native Mac app benchmark
#   --skip-engine           Skip isolated real engine benchmark
#   --samples <N>           Warm latency sample count (default: 15)
#   --warmup <N>            Warmup iteration count (default: 3)
#   --idle-ms <ms>          Idle window per phase in ms (default: 2000)
#   --render-samples <N>    Offscreen 2x ImageRenderer sample count (default: 5)
#   --cli-samples <N>       Cold CLI subprocess sample count (default: 5)
#   --json-out <path>       Write combined JSON report to <path>
#   --format <text|json>    Stdout output format: text (default) or json
#   -h, --help              Show this help
set -eu

repo_root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$repo_root"

app_arg=""
fatfish_arg=""
skip_app=0
skip_engine=0
samples=15
warmup=3
idle_ms=2000
render_samples=5
cli_samples=5
json_out=""
format="text"

usage() {
  cat <<'EOF'
Usage: sh scripts/bench-onboard.sh [options]
  --app <path>            Path to fatfish.app bundle or binary
                          (default: target/native/fatfish.app/Contents/MacOS/fatfish)
  --fatfish <path>        Path to fatfish CLI binary
                          (default: up-to-date target/release/fatfish, else target/debug/fatfish)
  --skip-app              Skip native Mac app benchmark
  --skip-engine           Skip isolated real engine benchmark
  --samples <N>           Warm latency sample count (default: 15)
  --warmup <N>            Warmup iteration count (default: 3)
  --idle-ms <ms>          Idle window per phase in ms (default: 2000)
  --render-samples <N>    Offscreen 2x ImageRenderer sample count (default: 5)
  --cli-samples <N>       Cold CLI subprocess sample count (default: 5)
  --json-out <path>       Write combined JSON report to <path>
  --format <text|json>    Stdout output format: text (default) or json
  -h, --help              Show this help
EOF
}

need_val() {
  if [ "$2" -lt 2 ]; then
    echo "bench-onboard: $1 requires a value" >&2
    exit 64
  fi
}

while [ $# -gt 0 ]; do
  case "$1" in
    --app)
      need_val "$1" "$#"
      app_arg="$2"
      shift 2
      ;;
    --fatfish)
      need_val "$1" "$#"
      fatfish_arg="$2"
      shift 2
      ;;
    --skip-app)
      skip_app=1
      shift
      ;;
    --skip-engine)
      skip_engine=1
      shift
      ;;
    --samples)
      need_val "$1" "$#"
      samples="$2"
      shift 2
      ;;
    --warmup)
      need_val "$1" "$#"
      warmup="$2"
      shift 2
      ;;
    --idle-ms)
      need_val "$1" "$#"
      idle_ms="$2"
      shift 2
      ;;
    --render-samples)
      need_val "$1" "$#"
      render_samples="$2"
      shift 2
      ;;
    --cli-samples)
      need_val "$1" "$#"
      cli_samples="$2"
      shift 2
      ;;
    --json-out)
      need_val "$1" "$#"
      json_out="$2"
      shift 2
      ;;
    --format)
      need_val "$1" "$#"
      format="$2"
      shift 2
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "bench-onboard: unknown option: $1" >&2
      usage >&2
      exit 64
      ;;
  esac
done

case "$format" in
  text | json) ;;
  *)
    echo "bench-onboard: --format must be text or json (got $format)" >&2
    exit 64
    ;;
esac

if ! command -v python3 >/dev/null 2>&1; then
  echo "bench-onboard: python3 is required" >&2
  exit 2
fi
export PYTHONDONTWRITEBYTECODE=1

umask 077
tmp="$(mktemp -d /tmp/fatfish-bench.XXXXXXXX)"
cleanup() {
  rm -rf "$tmp"
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

mkdir -p "$tmp/home/Library/Application Support" "$tmp/run"
export HOME="$tmp/home" CFFIXED_USER_HOME="$tmp/home" FATFISH_HOME="$tmp/journal"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache" XDG_RUNTIME_DIR="$tmp/run"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 ORT_DISABLE_TELEMETRY=1
app_json="$tmp/app.json"
engine_json="$tmp/engine.json"
app_status="skipped"
app_skip_reason=""
engine_status="skipped"
engine_skip_reason=""

# ---------------------------------------------------------------------------
# Lane 1: Mac Native App (/onboard) synthetic benchmark
# ---------------------------------------------------------------------------
if [ "$skip_app" -eq 1 ]; then
  app_skip_reason="skipped by --skip-app"
elif [ "$(uname -s)" != "Darwin" ]; then
  app_skip_reason="native Mac app benchmark requires macOS (Darwin)"
else
  if [ -n "$app_arg" ]; then
    if [ -d "$app_arg" ] && [ -x "$app_arg/Contents/MacOS/fatfish" ]; then
      app_bin="$app_arg/Contents/MacOS/fatfish"
    else
      app_bin="$app_arg"
    fi
    if [ ! -x "$app_bin" ]; then
      echo "bench-onboard: specified --app is not executable: $app_arg" >&2
      exit 64
    fi
  else
    app_bin="$repo_root/target/native/fatfish.app/Contents/MacOS/fatfish"
  fi

  if [ ! -x "$app_bin" ]; then
    app_skip_reason="native app binary not found at $app_bin (build with: sh scripts/build-app.sh)"
  else
    # Verify the binary links OnboardBenchmark before launching so a stale/unwired fatfish.app
    # never opens a GUI window. Swift stores >15-byte string literals in __TEXT,__cstring
    # (retained across `strip -x` whenever OnboardBenchmark.run() is wired in FatfishApp.swift).
    has_bench="$(python3 - "$app_bin" <<'PY'
from pathlib import Path
import sys
data = Path(sys.argv[1]).read_bytes()
print("yes" if b"fatfish.bench.onboard.app.v1" in data else "no")
PY
)"
    if [ "$has_bench" != "yes" ]; then
      msg="native app binary at $app_bin does not include OnboardBenchmark (--bench-onboard); wire OnboardBenchmark.run() in FatfishApp.swift and rebuild with sh scripts/build-app.sh"
      if [ -n "$app_arg" ]; then
        echo "bench-onboard: $msg" >&2
        exit 2
      fi
      app_skip_reason="$msg"
    else
      preflight_json="$tmp/app-preflight.json"
      # Bounded warm-cache preflight: warms dyld/buffer cache and verifies --bench-onboard responds.
      preflight_rc=0
      python3 - "$app_bin" "$preflight_json" <<'PY' || preflight_rc=$?
import json, os, subprocess, sys

app_bin, out_path = sys.argv[1], sys.argv[2]
env = dict(os.environ)
env["FATFISH_SYNTHETIC"] = "1"
cmd = [
    app_bin,
    "--synthetic",
    "--bench-onboard",
    "--bench-warmup", "0",
    "--bench-samples", "1",
    "--bench-idle-ms", "200",
    "--bench-render-samples", "1",
    "--bench-json", out_path,
    "--bench-format", "json",
]
try:
    proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=25)
except subprocess.TimeoutExpired:
    print(
        "bench-onboard: native app timed out on --bench-onboard preflight; "
        "ensure FatfishApp.swift wires --bench-onboard to OnboardBenchmark.run() and rebuild with sh scripts/build-app.sh",
        file=sys.stderr,
    )
    sys.exit(2)
if proc.returncode != 0:
    sys.stderr.write(proc.stderr or proc.stdout)
    sys.exit(proc.returncode)
try:
    data = json.load(open(out_path, encoding="utf-8"))
except Exception as exc:
    print(f"bench-onboard: preflight did not produce valid JSON ({exc})", file=sys.stderr)
    sys.exit(2)
if data.get("schema") != "fatfish.bench.onboard.app.v1":
    print(f"bench-onboard: unexpected app benchmark schema: {data.get('schema')!r}", file=sys.stderr)
    sys.exit(2)
PY
      if [ "$preflight_rc" -ne 0 ]; then
        exit "$preflight_rc"
      fi

      # Measured native app run (warm cache, strictly synthetic mode).
      run_rc=0
      python3 - "$app_bin" "$app_json" "$warmup" "$samples" "$idle_ms" "$render_samples" <<'PY' || run_rc=$?
import os, subprocess, sys

app_bin, out_path, warmup, samples, idle_ms, render_samples = sys.argv[1:7]
env = dict(os.environ)
env["FATFISH_SYNTHETIC"] = "1"
timeout_s = max(60, int(idle_ms) * 10 // 1000 + int(samples) * 2 + int(render_samples) * 3 + 45)
cmd = [
    app_bin,
    "--synthetic",
    "--bench-onboard",
    "--bench-warmup", warmup,
    "--bench-samples", samples,
    "--bench-idle-ms", idle_ms,
    "--bench-render-samples", render_samples,
    "--bench-json", out_path,
    "--bench-format", "json",
]
try:
    proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=timeout_s)
except subprocess.TimeoutExpired:
    print(f"bench-onboard: native app benchmark timed out after {timeout_s}s", file=sys.stderr)
    sys.exit(2)
if proc.returncode != 0:
    sys.stderr.write(proc.stderr or proc.stdout)
    sys.exit(proc.returncode)
PY
      if [ "$run_rc" -ne 0 ]; then
        exit "$run_rc"
      fi
      app_status="ok"
    fi
  fi
fi

# ---------------------------------------------------------------------------
# Lane 2: Optional Isolated Real-Engine Recall & Initial Context Budget
# ---------------------------------------------------------------------------
if [ "$skip_engine" -eq 1 ]; then
  engine_skip_reason="skipped by --skip-engine"
else
  resolved_info="$(python3 - "$repo_root" "$fatfish_arg" <<'PY'
import json, os, re, subprocess, sys
from pathlib import Path

root = Path(sys.argv[1])
explicit = sys.argv[2]

def cargo_version() -> str:
    txt = (root / "Cargo.toml").read_text(encoding="utf-8", errors="replace")
    in_pkg = False
    for raw in txt.splitlines():
        line = raw.split("#", 1)[0].strip()
        if line.startswith("["):
            in_pkg = (line == "[package]")
            continue
        if in_pkg:
            m = re.match(r'^version\s*=\s*"([^"]+)"$', line)
            if m:
                return m.group(1)
    return ""

def bin_version(path: Path) -> str:
    try:
        out = subprocess.check_output([str(path), "--version"], text=True, stderr=subprocess.DEVNULL, timeout=5).strip()
        if out.startswith("{"):
            data = json.loads(out)
            ver = data.get("version")
            if isinstance(ver, str):
                return ver
        m = re.search(r"fatfish\s+([0-9]+\.[0-9]+\.[0-9]+[^\s]*)", out)
        return m.group(1) if m else ""
    except Exception:
        return ""

if explicit:
    p = Path(explicit)
    if not (p.is_file() and os.access(p, os.X_OK)):
        print("ERR|specified --fatfish is not executable: " + explicit)
        sys.exit(0)
    prof = "release" if "release" in p.parts else ("debug" if "debug" in p.parts else "custom")
    print(f"OK|{p.resolve()}|{prof}")
    sys.exit(0)

want = cargo_version()
rel = root / "target" / "release" / "fatfish"
dbg = root / "target" / "debug" / "fatfish"
rel_ok = rel.is_file() and os.access(rel, os.X_OK)
dbg_ok = dbg.is_file() and os.access(dbg, os.X_OK)

rel_ver = bin_version(rel) if rel_ok else ""
dbg_ver = bin_version(dbg) if dbg_ok else ""

if rel_ok and (not want or rel_ver == want) and (not dbg_ok or rel.stat().st_mtime >= dbg.stat().st_mtime or dbg_ver != want):
    print(f"OK|{rel.resolve()}|release")
elif dbg_ok and (not want or dbg_ver == want):
    print(f"OK|{dbg.resolve()}|debug")
elif rel_ok:
    print(f"OK|{rel.resolve()}|release")
elif dbg_ok:
    print(f"OK|{dbg.resolve()}|debug")
else:
    print("SKIP|no built fatfish CLI found in target/release/fatfish or target/debug/fatfish (build with: cargo build --release --bin fatfish)")
PY
)"
  kind="${resolved_info%%|*}"
  rest="${resolved_info#*|}"
  case "$kind" in
    ERR)
      echo "bench-onboard: $rest" >&2
      exit 64
      ;;
    SKIP)
      engine_skip_reason="$rest"
      ;;
    OK)
      ff_bin="${rest%%|*}"
      ff_profile="${rest#*|}"
      python3 "$repo_root/scripts/bench-onboard-engine.py" \
        --fatfish "$ff_bin" \
        --repo-root "$repo_root" \
        --warmup "$warmup" \
        --samples "$samples" \
        --cli-samples "$cli_samples" \
        --build-profile "$ff_profile" \
        --json-out "$engine_json" \
        --format json >/dev/null
      engine_status="ok"
      ;;
    *)
      echo "bench-onboard: unexpected binary resolution output: $resolved_info" >&2
      exit 2
      ;;
  esac
fi

if [ "$app_status" != "ok" ] && [ "$engine_status" != "ok" ]; then
  echo "bench-onboard: nothing ran (app: $app_skip_reason; engine: $engine_skip_reason)" >&2
  exit 2
fi

# Combine into unified JSON and emit requested format.
python3 - "$app_status" "$app_json" "$app_skip_reason" \
  "$engine_status" "$engine_json" "$engine_skip_reason" \
  "$json_out" "$format" "$repo_root" <<'PY'
import json, sys
from pathlib import Path

(
    app_status,
    app_json_path,
    app_skip_reason,
    engine_status,
    engine_json_path,
    engine_skip_reason,
    json_out,
    fmt,
    repo_root,
) = sys.argv[1:10]

combined = {
    "schema": "fatfish.bench.onboard.v1",
    "synthetic_only": True,
    "isolated_home": True,
    "app": json.loads(Path(app_json_path).read_text(encoding="utf-8"))
    if app_status == "ok"
    else {"status": "skipped", "reason": app_skip_reason},
    "engine": json.loads(Path(engine_json_path).read_text(encoding="utf-8"))
    if engine_status == "ok"
    else {"status": "skipped", "reason": engine_skip_reason},
}

serialized = json.dumps(combined, indent=2, sort_keys=True) + "\n"
if json_out:
    out_p = Path(json_out)
    out_p.parent.mkdir(parents=True, exist_ok=True)
    out_p.write_text(serialized, encoding="utf-8")

if fmt == "json":
    sys.stdout.write(serialized)
    sys.exit(0)

# Human-readable combined report
print("========================================================================")
print("Fatfish /onboard Synthetic Benchmark Report")
print("Safety: synthetic_only=true | isolated_home=true | gating=false")
print("========================================================================")
print()

if app_status == "ok":
    a = combined["app"]
    h = a["host"]
    s = a["startup"]
    o = a["onboard_open"]

    def fstat(label: str, st: dict) -> str:
        return (
            f"  {label:<32} : p50={st['p50_ms']:6.2f} ms  p95={st['p95_ms']:6.2f} ms  "
            f"min={st['min_ms']:6.2f} ms  max={st['max_ms']:6.2f} ms  mean={st['mean_ms']:6.2f} ms  (n={st['samples']})"
        )

    print("== 1. Mac Native App (/onboard, synthetic mode) ==")
    print(f"Host: macOS {h['os_version']} | arch={h['arch']} | cpus={h['logical_cpus']} | ram={h['physical_memory_gb']}GiB")
    print(f"App:  v{h['app_version']} | build={h['build_configuration']} | synthetic_mode={str(h['synthetic_mode']).lower()}")
    launch = f"{s['launch_to_entry_ms']:7.2f} ms" if s.get("launch_to_entry_ms") is not None else "unavailable"
    print(f"  {'launch_to_did_finish_launching':<32} : {launch}")
    print(f"  {'synthetic_model_refresh':<32} : {s['synthetic_model_refresh_ms']:7.2f} ms")
    print(f"  {'timeline_window_create_layout':<32} : {s['timeline_window_create_and_layout_ms']:7.2f} ms")
    print(f"  {'first_open_to_layout':<32} : {o['first_open_to_layout_ms']:7.2f} ms")
    print(f"  {'first_open_to_session_ready':<32} : {o['first_open_to_session_ready_ms']:7.2f} ms")
    print(fstat("warm_open_to_layout", o["warm_open_to_layout"]))
    print(fstat("warm_open_to_session_ready", o["warm_open_to_session_ready"]))
    print(fstat("warm_close_to_timeline", o["warm_close_to_timeline"]))
    print(f"  {'open_close_footprint_delta':<32} : {o['open_close_cycles_phys_footprint_delta_mb']:+7.2f} MiB (across {o['measured_samples']} cycles)")
    print(fstat("walkthrough_share_synthetic", o["walkthrough_share_synthetic"]))
    print(fstat("stop_and_review_synthetic", o["stop_and_review_synthetic"]))
    print(f"  {'first_render_2x (' + o['rendered_pixel_size'] + ')':<32} : {o['first_render_2x_ms']:7.2f} ms")
    print(fstat("warm_render_2x", o["warm_render_2x"]))
    print("  Idle phases (real wall clock, task_vm_info + getrusage):")
    for ph in a["idle_phases"]:
        vs = ph.get("phys_footprint_delta_vs_timeline_mb")
        vs_txt = f" (vs timeline: {vs:+.2f} MiB)" if vs is not None else ""
        print(
            f"    {ph['phase']:<24} wall={ph['wall_ms']:6.0f}ms  cpu={ph['cpu_percent_single_core']:5.2f}% "
            f"({ph['cpu_total_ms']:5.2f}ms)  footprint={ph['memory_end']['phys_footprint_mb']:6.2f}MiB "
            f"(delta {ph['phys_footprint_delta_mb']:+.2f}MiB){vs_txt}  rss={ph['memory_end']['rss_mb']:6.2f}MiB"
        )
    print("  Aspirational targets (non-gating):")
    for t in a["aspirational_targets"]:
        print(f"    {t['metric']:<42} measured={t['measured']:<18} target={t['target']:<24} [{t['status']}]")
    print("  Not covered (app):")
    for item in a["not_covered"]:
        print(f"    - {item}")
else:
    print("== 1. Mac Native App (/onboard) ==")
    print(f"  SKIPPED: {app_skip_reason}")

print()

if engine_status == "ok":
    sys.path.insert(0, str(Path(repo_root) / "scripts"))
    import importlib.util

    spec = importlib.util.spec_from_file_location("bench_onboard_engine", Path(repo_root) / "scripts" / "bench-onboard-engine.py")
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    print(mod.format_text(combined["engine"]))
else:
    print("== 2. Isolated Real-Engine Recall & Initial Context Budget ==")
    print(f"  SKIPPED: {engine_skip_reason}")
PY
