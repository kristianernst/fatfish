#!/usr/bin/env python3
"""Isolated synthetic real-engine benchmark for Fatfish /onboard recall and initial context budget.

Seeds an exclusive 0700 temp journal strictly from existing repository synthetic fixtures:
  - tests/fixtures/golden/corpus.jsonl
  - tests/fixtures/search-eval/corpus.jsonl
  - tests/fixtures/journal/image-payload.png

Never touches the host user's ~/.config/fatfish, ~/.local/share/fatfish, ~/.gitconfig,
Keychain, live desktop capture, or network. Uses a fresh temporary home even when run directly.

Aspirational targets are reported for context only and never fail the exit code.
"""

from __future__ import annotations

import argparse
import base64
import json
import math
import os
import pty
import select
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

SCHEMA_VERSION = "fatfish.bench.onboard.engine.v1"

RECALL_QUERIES = [
    "oauth token refresh",
    "stripe webhook signature",
    "sqlcipher amalgamation",
    "token refresh timer",
    "Apple Pay card form",
]

SYNTHETIC_BRIEF_MD = """\
## Goal
Move Apple Pay above the card form on the checkout payment step.

## Why
A buyer who already has a wallet configured should not scroll past card fields they will not fill.

## Decisions
Keep ManualClock deterministic tests and validate checkout layout at desktop width.

## Do not touch
The shipping step and order summary column stay unchanged.

## Open questions
Does the CVC hint stay visible once the CVC field is valid?

## Anchors
- repo:checkout-web
- file:src/PaymentForm.tsx
- app:Design
- host:checkout.internal.test
"""


def round2(val: float) -> float:
    return round(val, 2)


def round3(val: float) -> float:
    return round(val, 3)


def approx_tokens(num_bytes: int) -> int:
    return math.ceil(num_bytes / 4)


def percentile(sorted_vals: list[float], pct: int) -> float:
    idx = max(0, min(len(sorted_vals) - 1, ((pct * len(sorted_vals) + 99) // 100) - 1))
    return sorted_vals[idx]


def summarize_ms(values: list[float]) -> dict[str, Any]:
    if not values:
        return {"samples": 0, "min_ms": 0.0, "p50_ms": 0.0, "p95_ms": 0.0, "max_ms": 0.0, "mean_ms": 0.0}
    ordered = sorted(values)
    return {
        "samples": len(ordered),
        "min_ms": round3(ordered[0]),
        "p50_ms": round3(percentile(ordered, 50)),
        "p95_ms": round3(percentile(ordered, 95)),
        "max_ms": round3(ordered[-1]),
        "mean_ms": round3(sum(ordered) / len(ordered)),
    }


def build_isolated_env(tmp_root: Path, ff_home: Path) -> dict[str, str]:
    home = tmp_root / "home"
    run_dir = tmp_root / "run"
    home.mkdir(mode=0o700, parents=True, exist_ok=True)
    run_dir.mkdir(mode=0o700, parents=True, exist_ok=True)

    env = {key: os.environ[key] for key in ("PATH", "LANG", "TZ") if key in os.environ}
    env["CFFIXED_USER_HOME"] = str(home)
    env["HOME"] = str(home)
    env["XDG_CONFIG_HOME"] = str(home / ".config")
    env["XDG_DATA_HOME"] = str(home / ".local" / "share")
    env["XDG_STATE_HOME"] = str(home / ".local" / "state")
    env["XDG_CACHE_HOME"] = str(home / ".cache")
    env["XDG_RUNTIME_DIR"] = str(run_dir)
    env["FATFISH_HOME"] = str(ff_home)
    env["ORT_DISABLE_TELEMETRY"] = "1"
    env["GIT_CONFIG_GLOBAL"] = "/dev/null"
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    env["NO_COLOR"] = "1"
    return env


def run_cli(
    bin_path: Path,
    ff_home: Path,
    args: list[str],
    env: dict[str, str],
    cwd: Path,
    stdin_text: str = "",
    timeout_s: float = 30.0,
) -> tuple[int, str, str, float]:
    cmd = [str(bin_path), "--home", str(ff_home), *args]
    t0 = time.perf_counter()
    proc = subprocess.run(
        cmd,
        input=stdin_text,
        capture_output=True,
        text=True,
        env=env,
        cwd=str(cwd),
        timeout=timeout_s,
    )
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    return proc.returncode, proc.stdout, proc.stderr, elapsed_ms


def run_in_pty(
    bin_path: Path,
    ff_home: Path,
    args: list[str],
    env: dict[str, str],
    cwd: Path,
    tty_input: str = "",
    timeout_s: float = 30.0,
) -> tuple[int, str]:
    """Run a TTY-gated fatfish command inside an isolated PTY (only against the temp journal)."""
    master_fd, slave_fd = pty.openpty()
    cmd = [str(bin_path), "--home", str(ff_home), *args]

    def preexec() -> None:
        os.setsid()
        try:
            import fcntl
            import termios

            fcntl.ioctl(slave_fd, termios.TIOCSCTTY, 0)
        except OSError:
            pass

    proc = subprocess.Popen(
        cmd,
        stdin=slave_fd,
        stdout=slave_fd,
        stderr=slave_fd,
        env=env,
        cwd=str(cwd),
        preexec_fn=preexec,
        close_fds=True,
    )
    os.close(slave_fd)

    if tty_input:
        os.write(master_fd, tty_input.encode("utf-8"))

    chunks: list[bytes] = []
    deadline = time.monotonic() + timeout_s
    try:
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                proc.kill()
                raise TimeoutError(f"PTY command timed out: {args}")
            ready, _, _ = select.select([master_fd], [], [], min(0.2, remaining))
            if ready:
                try:
                    data = os.read(master_fd, 4096)
                except OSError:
                    break
                if not data:
                    break
                chunks.append(data)
            elif proc.poll() is not None:
                # Drain any remaining bytes after exit.
                while True:
                    r2, _, _ = select.select([master_fd], [], [], 0.05)
                    if not r2:
                        break
                    try:
                        data = os.read(master_fd, 4096)
                    except OSError:
                        break
                    if not data:
                        break
                    chunks.append(data)
                break
        rc = proc.wait(timeout=5.0)
    finally:
        os.close(master_fd)
    return rc, b"".join(chunks).decode("utf-8", errors="replace")


def last_json_line(raw: str) -> dict[str, Any]:
    for line in reversed(raw.splitlines()):
        stripped = line.strip()
        if stripped.startswith("{") and stripped.endswith("}"):
            try:
                parsed = json.loads(stripped)
                if isinstance(parsed, dict):
                    return parsed
            except json.JSONDecodeError:
                continue
    raise RuntimeError(f"no JSON object found in output: {raw!r}")


def create_synthetic_git_repo(repo_dir: Path, env: dict[str, str]) -> None:
    repo_dir.mkdir(parents=True, exist_ok=True)
    git_env = dict(env)
    git_env["GIT_AUTHOR_NAME"] = "Synthetic Bench"
    git_env["GIT_AUTHOR_EMAIL"] = "bench@example.invalid"
    git_env["GIT_COMMITTER_NAME"] = "Synthetic Bench"
    git_env["GIT_COMMITTER_EMAIL"] = "bench@example.invalid"

    def git(*args: str) -> None:
        proc = subprocess.run(
            ["git", *args],
            cwd=str(repo_dir),
            env=git_env,
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(f"git {' '.join(args)} failed: {proc.stderr.strip()}")

    git("init", "-q", "-b", "payment-step")
    (repo_dir / "src").mkdir(parents=True, exist_ok=True)
    (repo_dir / "src" / "PaymentForm.tsx").write_text(
        "export function PaymentForm() { return 'card-first'; }\n", encoding="utf-8"
    )
    (repo_dir / "src" / "CvcHint.tsx").write_text(
        "export const cvcHint = '3 digits on back';\n", encoding="utf-8"
    )
    git("add", "src/PaymentForm.tsx", "src/CvcHint.tsx")
    git("commit", "-q", "-m", "chore: initial checkout payment form fixture")

    (repo_dir / "src" / "CvcHint.tsx").write_text(
        "export const cvcHint = '3 digits on back (secondary ink)';\n", encoding="utf-8"
    )
    git("add", "src/CvcHint.tsx")
    git("commit", "-q", "-m", "ui: raise CVC hint contrast below field")

    # Leave one deterministic modified file so `onboard start` exercises dirty_files reporting.
    (repo_dir / "src" / "PaymentForm.tsx").write_text(
        "export function PaymentForm() { return 'apple-pay-first'; }\n", encoding="utf-8"
    )


class McpClient:
    """Warm persistent stdio JSON-RPC 2.0 client for `fatfish mcp`."""

    def __init__(self, bin_path: Path, ff_home: Path, env: dict[str, str], cwd: Path) -> None:
        self.proc = subprocess.Popen(
            [str(bin_path), "--home", str(ff_home), "--wait", "0", "mcp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
            cwd=str(cwd),
            bufsize=1,
        )
        self.next_id = 1
        init_reply, _ = self.request(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "bench-onboard", "version": "1.0"},
            },
        )
        if "result" not in init_reply:
            raise RuntimeError(f"mcp initialize failed: {init_reply}")
        self.notify("notifications/initialized", {})

    def notify(self, method: str, params: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        msg = json.dumps({"jsonrpc": "2.0", "method": method, "params": params}, separators=(",", ":"))
        self.proc.stdin.write(msg + "\n")
        self.proc.stdin.flush()

    def request(self, method: str, params: dict[str, Any]) -> tuple[dict[str, Any], float]:
        assert self.proc.stdin is not None and self.proc.stdout is not None
        req_id = self.next_id
        self.next_id += 1
        msg = json.dumps(
            {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params},
            separators=(",", ":"),
        )
        t0 = time.perf_counter()
        self.proc.stdin.write(msg + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        if not line:
            stderr_tail = self.proc.stderr.read() if self.proc.stderr else ""
            raise RuntimeError(f"mcp closed unexpectedly on {method}: {stderr_tail}")
        reply = json.loads(line)
        if reply.get("id") != req_id:
            raise RuntimeError(f"mcp id mismatch: expected {req_id}, got {reply.get('id')}")
        return reply, elapsed_ms

    def call_tool(self, name: str, arguments: dict[str, Any]) -> tuple[str, float]:
        reply, elapsed_ms = self.request("tools/call", {"name": name, "arguments": arguments})
        if "error" in reply:
            raise RuntimeError(f"mcp tools/call {name} error: {reply['error']}")
        result = reply.get("result", {})
        if result.get("isError"):
            raise RuntimeError(f"mcp tools/call {name} returned isError: {result}")
        content = result.get("content", [])
        if any(item.get("type") == "image" for item in content):
            raise RuntimeError(f"{name} returned an image without an explicit request")
        text_parts = [item.get("text", "") for item in content if item.get("type") == "text"]
        return "\n".join(text_parts), elapsed_ms

    def rss_mb(self) -> float | None:
        if self.proc.poll() is not None:
            return None
        try:
            out = subprocess.check_output(
                ["ps", "-o", "rss=", "-p", str(self.proc.pid)],
                text=True,
                stderr=subprocess.DEVNULL,
            ).strip()
            return round2(int(out) / 1024.0) if out else None
        except (OSError, ValueError, subprocess.SubprocessError):
            return None

    def close(self) -> None:
        if self.proc.stdin:
            try:
                self.proc.stdin.close()
            except OSError:
                pass
        try:
            self.proc.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5.0)


def measure_context_case(text: str, budget: int, query: str, since: str | None) -> dict[str, Any]:
    raw_bytes = len(text.encode("utf-8"))
    cap_bytes = budget * 4
    lines = [line for line in text.splitlines() if line.strip()]
    bullets = [line for line in lines if line.startswith("- [")]
    return {
        "query": query,
        "since": since,
        "budget_tokens": budget,
        "budget_cap_bytes": cap_bytes,
        "output_bytes": raw_bytes,
        "approx_tokens": approx_tokens(raw_bytes),
        "utilization_pct": round2((raw_bytes / cap_bytes) * 100.0) if cap_bytes > 0 else 0.0,
        "within_budget": raw_bytes <= cap_bytes,
        "line_count": len(lines),
        "bullet_count": len(bullets),
        "onboard_brief_present": "[note onboard:bench-pay]" in text,
    }


def run_benchmark(args: argparse.Namespace) -> dict[str, Any]:
    repo_root = Path(args.repo_root).resolve()
    bin_path = Path(args.fatfish).resolve()
    if not bin_path.is_file() or not os.access(bin_path, os.X_OK):
        raise RuntimeError(f"fatfish binary is not executable: {bin_path}")

    golden_corpus = repo_root / "tests" / "fixtures" / "golden" / "corpus.jsonl"
    eval_corpus = repo_root / "tests" / "fixtures" / "search-eval" / "corpus.jsonl"
    fixture_png = repo_root / "tests" / "fixtures" / "journal" / "image-payload.png"
    for path in (golden_corpus, eval_corpus, fixture_png):
        if not path.is_file():
            raise RuntimeError(f"missing existing synthetic fixture: {path}")

    tmp_root = Path(tempfile.mkdtemp(prefix="fatfish-bench-onboard-", dir="/tmp")).resolve()
    os.chmod(tmp_root, 0o700)
    try:
        ff_home = tmp_root / "ff"
        env = build_isolated_env(tmp_root, ff_home)
        synth_repo = tmp_root / "synth-repo"
        create_synthetic_git_repo(synth_repo, env)

        # Binary version metadata
        ver_rc, ver_out, ver_err, _ = run_cli(bin_path, ff_home, ["--version"], env, tmp_root)
        if ver_rc != 0:
            raise RuntimeError(f"fatfish --version failed: {ver_err}")
        ver_raw = ver_out.strip()
        if ver_raw.startswith("{"):
            ver_obj = json.loads(ver_raw)
            sha = str(ver_obj.get("git_sha", ""))[:8]
            binary_version = f"fatfish {ver_obj.get('version', 'unknown')}" + (f" ({sha})" if sha else "")
        else:
            binary_version = ver_raw

        # 1. Initialize isolated temp journal and enable text feeders ONLY inside tmp_root/ff.
        seed_t0 = time.perf_counter()
        rc, _, err, _ = run_cli(bin_path, ff_home, ["init", "--json"], env, tmp_root)
        if rc != 0:
            raise RuntimeError(f"isolated init failed: {err}")

        for feeder in ("notes", "git", "shell", "transcripts", "codex", "cursor"):
            rc, _, err, _ = run_cli(bin_path, ff_home, ["source", "enable", feeder], env, tmp_root)
            if rc != 0:
                raise RuntimeError(f"isolated source enable {feeder} failed: {err}")

        # 2. Seed existing synthetic fixtures (golden + search-eval with historical captured timestamps stripped
        # so the fixture corpus stays valid inside retention regardless of current wall-clock date).
        golden_lines = [line for line in golden_corpus.read_text(encoding="utf-8").splitlines() if line.strip()]
        eval_lines: list[str] = []
        for raw_line in eval_corpus.read_text(encoding="utf-8").splitlines():
            if not raw_line.strip():
                continue
            item = json.loads(raw_line)
            item.pop("captured", None)
            eval_lines.append(json.dumps(item, separators=(",", ":")))

        combined_jsonl = "\n".join(golden_lines + eval_lines) + "\n"
        rc, out, err, _ = run_cli(bin_path, ff_home, ["ingest", "--json"], env, tmp_root, stdin_text=combined_jsonl)
        if rc != 0:
            raise RuntimeError(f"isolated fixture ingest failed (exit {rc}): {err}")
        ingested_ok = sum(1 for line in out.splitlines() if '"status":"ok"' in line)
        expected_items = len(golden_lines) + len(eval_lines)
        if ingested_ok != expected_items:
            raise RuntimeError(f"expected {expected_items} ingested fixture items, got {ingested_ok}")

        # 3. Record and commit one deterministic synthetic Task Brief v1 + keep one stopped draft for review timings.
        png_b64 = base64.b64encode(fixture_png.read_bytes()).decode("ascii")

        rc, pty_out = run_in_pty(
            bin_path,
            ff_home,
            ["session", "start", "--duration", "15m", "--allow-apps", "Design,Browser", "--json"],
            env,
            tmp_root,
        )
        if rc != 0:
            raise RuntimeError(f"isolated session start failed (exit {rc}): {pty_out}")

        def seed_walkthrough_draft(slug: str) -> tuple[str, str]:
            rc_s, out_s, err_s, _ = run_cli(
                bin_path,
                ff_home,
                ["onboard", "start", "--slug", slug, "--mode", "walkthrough", "--repo", str(synth_repo), "--json"],
                env,
                tmp_root,
            )
            if rc_s != 0:
                raise RuntimeError(f"onboard start {slug} failed: {err_s}")
            started = last_json_line(out_s)
            uuid = str(started["session_uuid"])
            app_link = str(started.get("app_link") or f"fatfish://onboard/{slug}/{uuid}")

            pipe_events = [
                {
                    "type": "frame",
                    "ts_ms": 1_000,
                    "trigger": "visual",
                    "app": "Design",
                    "window_title": "Checkout redesign — shipping step",
                    "png_b64": png_b64,
                    "ocr_text": "Shipping step\nContinue to payment",
                    "force_keep": True,
                },
                {
                    "type": "event",
                    "ts_ms": 1_600,
                    "kind": "click",
                    "app": "Design",
                    "x": 320,
                    "y": 344,
                },
                {
                    "type": "frame",
                    "ts_ms": 1_800,
                    "trigger": "click",
                    "app": "Design",
                    "window_title": "Checkout redesign — payment step",
                    "cursor_x": 320,
                    "cursor_y": 344,
                    "png_b64": png_b64,
                    "ocr_text": "Apple Pay\nPay by card\nCVC hint below field",
                    "force_keep": True,
                },
                {"type": "transcript_word", "start_ms": 1_900, "end_ms": 2_200, "word": "Apple", "confidence": 0.96},
                {"type": "transcript_word", "start_ms": 2_220, "end_ms": 2_500, "word": "Pay", "confidence": 0.96},
                {"type": "transcript_word", "start_ms": 2_520, "end_ms": 2_900, "word": "goes", "confidence": 0.95},
                {"type": "transcript_word", "start_ms": 2_920, "end_ms": 3_300, "word": "first", "confidence": 0.95},
                {"type": "stop", "ts_ms": 4_000},
            ]
            pipe_stdin = "\n".join(json.dumps(ev, separators=(",", ":")) for ev in pipe_events) + "\n"
            rc_r, _, err_r, _ = run_cli(
                bin_path,
                ff_home,
                ["onboard", "record", "--slug", slug, "--session-id", uuid, "--holdback-ms", "0", "--json"],
                env,
                tmp_root,
                stdin_text=pipe_stdin,
            )
            if rc_r != 0:
                raise RuntimeError(f"onboard record {slug} failed: {err_r}")
            return uuid, app_link

        # 3a. Committed synthetic Task Brief v1 (`onboard:bench-pay`).
        commit_uuid, saved_link = seed_walkthrough_draft("bench-pay")
        rc, _, err, _ = run_cli(
            bin_path,
            ff_home,
            ["onboard", "brief", "--slug", "bench-pay", "--session-id", commit_uuid, "--stdin", "--json"],
            env,
            tmp_root,
            stdin_text=SYNTHETIC_BRIEF_MD,
        )
        if rc != 0:
            raise RuntimeError(f"onboard brief failed: {err}")
        rc, fin_out, err, _ = run_cli(
            bin_path,
            ff_home,
            ["onboard", "finish", "--slug", "bench-pay", "--session-id", commit_uuid, "--json"],
            env,
            tmp_root,
        )
        if rc != 0:
            raise RuntimeError(f"onboard finish failed: {err}")
        fin = last_json_line(fin_out)
        brief_sha = str(fin["brief_sha256"])

        rc, conf_out = run_in_pty(
            bin_path,
            ff_home,
            [
                "onboard",
                "confirm",
                "--slug",
                "bench-pay",
                "--session-id",
                commit_uuid,
                "--expect-sha256",
                brief_sha,
                "--json",
            ],
            env,
            tmp_root,
            tty_input="yes\n",
        )
        if rc != 0:
            raise RuntimeError(f"onboard confirm failed (exit {rc}): {conf_out}")

        # 3b. Stopped-but-uncommitted draft (`review-bench`) for review budget & latency measurements.
        review_uuid, review_app_link = seed_walkthrough_draft("review-bench")
        rc, _, err, _ = run_cli(
            bin_path,
            ff_home,
            ["onboard", "stop", "--slug", "review-bench", "--session-id", review_uuid, "--json"],
            env,
            tmp_root,
        )
        if rc != 0:
            raise RuntimeError(f"onboard stop review-bench failed: {err}")

        # Stop temp bounded session immediately after synthetic seeding.
        rc, _, err, _ = run_cli(bin_path, ff_home, ["session", "stop", "--json"], env, tmp_root)
        if rc != 0:
            raise RuntimeError(f"session stop failed: {err}")

        seed_elapsed_ms = (time.perf_counter() - seed_t0) * 1000.0

        # 4. Measure cold CLI `onboard start` latency and initial guess payload budget.
        cli_samples = args.cli_samples
        onboard_start_ms: list[float] = []
        last_start_payload: dict[str, Any] = {}
        last_start_raw_bytes = 0
        onboard_root_dir = tmp_root / "fatfish-onboard"

        for idx in range(cli_samples + 1):
            slug = f"bench-start-{idx}"
            rc, out, err, ms = run_cli(
                bin_path,
                ff_home,
                ["onboard", "start", "--slug", slug, "--mode", "walkthrough", "--repo", str(synth_repo), "--json"],
                env,
                tmp_root,
            )
            if rc != 0:
                raise RuntimeError(f"onboard start sample {idx} failed: {err}")
            parsed = last_json_line(out)
            sess_uuid = str(parsed["session_uuid"])
            # Clean up this temporary draft directory inside tmp_root immediately.
            shutil.rmtree(onboard_root_dir / sess_uuid, ignore_errors=True)
            if idx > 0:
                onboard_start_ms.append(ms)
                last_start_payload = parsed
                last_start_raw_bytes = len(out.strip().encode("utf-8"))

        initial_guess = last_start_payload.get("initial_guess", {})
        initial_guess_bytes = len(json.dumps(initial_guess, separators=(",", ":")).encode("utf-8"))
        recent_ctx_lines = initial_guess.get("recent_context_2h", [])
        recent_ctx_text = "\n".join(recent_ctx_lines)
        recent_ctx_bytes = len(recent_ctx_text.encode("utf-8"))

        onboard_start_budget = {
            "full_response_bytes": last_start_raw_bytes,
            "full_response_approx_tokens": approx_tokens(last_start_raw_bytes),
            "initial_guess_json_bytes": initial_guess_bytes,
            "initial_guess_approx_tokens": approx_tokens(initial_guess_bytes),
            "recent_context_line_count": len(recent_ctx_lines),
            "recent_context_line_cap": 16,
            "recent_context_bytes": recent_ctx_bytes,
            "recent_context_approx_tokens": approx_tokens(recent_ctx_bytes),
            "dirty_files_count": len(initial_guess.get("dirty_files", [])),
            "recent_commits_count": len(initial_guess.get("recent_commits", [])),
        }

        # 5. Measure cold CLI `context`, `onboard review`, and `onboard show`.
        def bench_cli_cmd(cmd_args: list[str], verify_sub: str | None = None) -> tuple[dict[str, Any], str]:
            samples_ms: list[float] = []
            last_out = ""
            for idx in range(cli_samples + 1):
                rc_c, out_c, err_c, ms_c = run_cli(bin_path, ff_home, cmd_args, env, tmp_root)
                if rc_c != 0:
                    raise RuntimeError(f"CLI {cmd_args} failed (exit {rc_c}): {err_c}")
                if verify_sub and verify_sub not in out_c:
                    raise RuntimeError(f"CLI {cmd_args} missing expected marker {verify_sub!r}")
                if idx > 0:
                    samples_ms.append(ms_c)
                    last_out = out_c
            return summarize_ms(samples_ms), last_out

        cli_context_24h_stats, _ = bench_cli_cmd(["context", "--since", "24h", "--budget", "800", "--sanitize"])
        cli_context_anchor_stats, _ = bench_cli_cmd(
            ["context", "checkout.internal.test", "--budget", "800", "--sanitize"],
            verify_sub="[note onboard:bench-pay]",
        )
        cli_onboard_review_stats, review_cli_out = bench_cli_cmd(
            ["onboard", "review", review_app_link, "--json"],
            verify_sub='"status":"stopped"',
        )
        cli_resume_stats, resume_cli_out = bench_cli_cmd(
            ["onboard", "resume", saved_link, "--json"],
            verify_sub="Move Apple Pay",
        )
        cli_onboard_show_stats, show_cli_out = bench_cli_cmd(
            ["onboard", "show", "bench-pay", "--json"],
            verify_sub='"slug":"bench-pay"',
        )

        review_parsed = last_json_line(review_cli_out)
        review_cli_bytes = len(review_cli_out.strip().encode("utf-8"))
        show_cli_bytes = len(show_cli_out.strip().encode("utf-8"))

        # 6. Warm persistent MCP server (`fatfish mcp`) recall latency & initial context budgets.
        mcp = McpClient(bin_path, ff_home, env, tmp_root)
        try:
            # Measure context budgets across representative initial & recall calls.
            budget_cases: dict[str, dict[str, Any]] = {}
            for label, tool_args, query_label, since_label, budget_val in (
                ("initial_24h_budget_200", {"since": "24h", "budget": 200, "sanitize": True}, "", "24h", 200),
                ("initial_24h_budget_800", {"since": "24h", "budget": 800, "sanitize": True}, "", "24h", 800),
                ("initial_24h_budget_4000", {"since": "24h", "budget": 4000, "sanitize": True}, "", "24h", 4000),
                (
                    "query_oauth_budget_800",
                    {"query": "oauth token refresh", "budget": 800, "sanitize": True},
                    "oauth token refresh",
                    None,
                    800,
                ),
                (
                    "query_brief_terms_budget_800",
                    {"query": "Apple Pay card form", "budget": 800, "sanitize": True},
                    "Apple Pay card form",
                    None,
                    800,
                ),
                (
                    "query_brief_anchor_1hop_budget_800",
                    {"query": "checkout.internal.test", "budget": 800, "sanitize": True},
                    "checkout.internal.test",
                    None,
                    800,
                ),
            ):
                txt, _ = mcp.call_tool("recall_context", tool_args)
                budget_cases[label] = measure_context_case(txt, budget_val, query_label, since_label)

            if not budget_cases["query_brief_anchor_1hop_budget_800"]["onboard_brief_present"]:
                raise RuntimeError("1-hop anchor recall failed to surface [note onboard:bench-pay]")
            if not budget_cases["query_brief_terms_budget_800"]["onboard_brief_present"]:
                raise RuntimeError("direct brief term recall failed to surface [note onboard:bench-pay]")

            # Measure MCP `get_item` initial text-only review size.
            mcp_review_text, _ = mcp.call_tool("get_item", {"link": review_app_link})
            mcp_review_bytes = len(mcp_review_text.encode("utf-8"))
            resume_text, _ = mcp.call_tool("get_item", {"link": saved_link})
            resume_bytes = len(resume_text.encode("utf-8"))
            if resume_text.strip() != last_json_line(resume_cli_out)["context"].strip():
                raise RuntimeError("The saved link returned different text over CLI and MCP")
            if resume_bytes > 4_800:
                raise RuntimeError("Saved task exceeded the text-first handoff limit")

            # Warmup + timed samples for each MCP recall path.
            def bench_mcp(fn) -> dict[str, Any]:
                for _ in range(args.warmup):
                    fn(0)
                timings: list[float] = []
                for idx in range(args.samples):
                    _, ms = fn(idx)
                    timings.append(ms)
                return summarize_ms(timings)

            warm_recall_initial_24h = bench_mcp(
                lambda _: mcp.call_tool("recall_context", {"since": "24h", "budget": 800, "sanitize": True})
            )
            warm_recall_queries = bench_mcp(
                lambda i: mcp.call_tool(
                    "recall_context",
                    {"query": RECALL_QUERIES[i % len(RECALL_QUERIES)], "budget": 800, "sanitize": True},
                )
            )
            warm_recall_anchor_1hop = bench_mcp(
                lambda _: mcp.call_tool(
                    "recall_context",
                    {"query": "checkout.internal.test", "budget": 800, "sanitize": True},
                )
            )
            warm_search_memory = bench_mcp(
                lambda i: mcp.call_tool(
                    "search_memory",
                    {"query": RECALL_QUERIES[i % len(RECALL_QUERIES)], "limit": 10, "sanitize": True},
                )
            )
            warm_recent_moments = bench_mcp(
                lambda _: mcp.call_tool("recent_activity", {"moments": True, "limit": 15})
            )
            warm_get_item_review = bench_mcp(
                lambda _: mcp.call_tool("get_item", {"link": review_app_link})
            )
            warm_resume = bench_mcp(lambda _: mcp.call_tool("get_item", {"link": saved_link}))

            mcp_rss_mb = mcp.rss_mb()
        finally:
            mcp.close()

        # Verify zero inline base64 PNG payloads leaked into initial text-only review.
        has_inline_png = any(
            "iVBORw0KGgo" in text for text in (review_cli_out, mcp_review_text, resume_cli_out, resume_text)
        )
        if has_inline_png:
            raise RuntimeError("initial text-only onboard review unexpectedly contained inline PNG data")

        cli_start_stats = summarize_ms(onboard_start_ms)

        aspirational_targets = [
            {
                "metric": "saved_task_retrieval_p95",
                "target": "< 200 ms via CLI and MCP",
                "measured": f"{cli_resume_stats['p95_ms']:.2f} ms CLI, {warm_resume['p95_ms']:.2f} ms MCP",
                "status": "within_aspirational_target"
                if max(cli_resume_stats["p95_ms"], warm_resume["p95_ms"]) < 200
                else "above_aspirational_target",
                "aspirational": True,
                "gating": False,
            },
            {
                "metric": "warm_mcp_recall_context_queries_p95",
                "target": "< 25 ms (release build)",
                "measured": f"{warm_recall_queries['p95_ms']:.2f} ms ({args.build_profile})",
                "status": "within_aspirational_target"
                if warm_recall_queries["p95_ms"] < 25.0
                else "above_aspirational_target",
                "aspirational": True,
                "gating": False,
            },
            {
                "metric": "warm_mcp_search_memory_p95",
                "target": "< 20 ms (release build)",
                "measured": f"{warm_search_memory['p95_ms']:.2f} ms ({args.build_profile})",
                "status": "within_aspirational_target"
                if warm_search_memory["p95_ms"] < 20.0
                else "above_aspirational_target",
                "aspirational": True,
                "gating": False,
            },
            {
                "metric": "cli_onboard_start_p95",
                "target": "< 150 ms (release build)",
                "measured": f"{cli_start_stats['p95_ms']:.2f} ms ({args.build_profile})",
                "status": "within_aspirational_target"
                if cli_start_stats["p95_ms"] < 150.0
                else "above_aspirational_target",
                "aspirational": True,
                "gating": False,
            },
            {
                "metric": "initial_24h_budget_800_cap",
                "target": "<= 3200 bytes (~800 tokens)",
                "measured": f"{budget_cases['initial_24h_budget_800']['output_bytes']} B (~{budget_cases['initial_24h_budget_800']['approx_tokens']} tok)",
                "status": "within_aspirational_target"
                if budget_cases["initial_24h_budget_800"]["within_budget"]
                else "above_aspirational_target",
                "aspirational": True,
                "gating": False,
            },
            {
                "metric": "onboard_start_recent_context_lines",
                "target": "<= 16 lines",
                "measured": f"{onboard_start_budget['recent_context_line_count']} lines",
                "status": "within_aspirational_target"
                if onboard_start_budget["recent_context_line_count"] <= 16
                else "above_aspirational_target",
                "aspirational": True,
                "gating": False,
            },
        ]

        return {
            "schema": SCHEMA_VERSION,
            "engine": {
                "binary_path": str(bin_path),
                "binary_version": binary_version,
                "build_profile": args.build_profile,
                "retrieval_mode": "lexical_fts5_bm25_plus_onboard_rrf_prior_and_1hop_anchor",
                "mcp_warm_rss_mb": mcp_rss_mb,
            },
            "isolation": {
                "synthetic_fixtures_only": True,
                "isolated_home": True,
                "seed_elapsed_ms": round3(seed_elapsed_ms),
                "fixtures": {
                    "golden_corpus_items": len(golden_lines),
                    "search_eval_corpus_items": len(eval_lines),
                    "committed_synthetic_onboard_briefs": 1,
                    "stopped_synthetic_onboard_drafts": 1,
                    "total_seeded_observations": ingested_ok,
                },
            },
            "initial_context_budget": {
                "saved_task": {
                    "text_bytes": resume_bytes,
                    "approx_tokens": approx_tokens(resume_bytes),
                    "has_inline_png": has_inline_png,
                },
                "onboard_start": onboard_start_budget,
                "context_packing": budget_cases,
                "onboard_review_initial": {
                    "cli_review_json_bytes": review_cli_bytes,
                    "cli_review_approx_tokens": approx_tokens(review_cli_bytes),
                    "mcp_get_item_text_bytes": mcp_review_bytes,
                    "mcp_get_item_approx_tokens": approx_tokens(mcp_review_bytes),
                    "shown_steps": len(review_parsed.get("steps", [])),
                    "frame_refs_count": len(review_parsed.get("frame_refs", [])),
                    "has_inline_png": has_inline_png,
                },
                "onboard_show_text_only": {
                    "cli_show_json_bytes": show_cli_bytes,
                    "cli_show_approx_tokens": approx_tokens(show_cli_bytes),
                },
            },
            "warm_mcp_recall": {
                "warmup_iterations": args.warmup,
                "measured_samples": args.samples,
                "queries": RECALL_QUERIES,
                "recall_context_initial_24h": warm_recall_initial_24h,
                "recall_context_queries_budget800": warm_recall_queries,
                "recall_context_anchor_1hop": warm_recall_anchor_1hop,
                "search_memory": warm_search_memory,
                "recent_activity_moments": warm_recent_moments,
                "get_item_onboard_review": warm_get_item_review,
                "get_item_saved_task": warm_resume,
            },
            "cold_cli_latency": {
                "warmup_iterations": 1,
                "measured_samples": cli_samples,
                "onboard_start": cli_start_stats,
                "context_initial_24h_budget800": cli_context_24h_stats,
                "context_anchor_1hop_budget800": cli_context_anchor_stats,
                "onboard_review": cli_onboard_review_stats,
                "onboard_resume": cli_resume_stats,
                "onboard_show": cli_onboard_show_stats,
            },
            "aspirational_targets": aspirational_targets,
            "measured_scope": [
                "Real fatfish CLI and persistent `fatfish mcp` SQLCipher engine against an isolated 0700 temp journal",
                "Existing synthetic corpora (`tests/fixtures/golden/corpus.jsonl` + `tests/fixtures/search-eval/corpus.jsonl`) plus one committed synthetic Task Brief v1 and one stopped walkthrough draft using `tests/fixtures/journal/image-payload.png`",
                "Initial context budget of `onboard start` (`initial_guess` / `recent_context_2h`), `context` packing at budgets 200/800/4000, and text-first `onboard review` / MCP `get_item`",
                "Warm persistent `fatfish mcp` recall (`ReaderCache` hot) and cold subprocess CLI latency for `onboard start`, `context`, 1-hop anchor recall, `onboard review`, and `onboard show`",
            ],
            "not_covered": [
                "Optional hybrid semantic search (EmbeddingGemma 2 + ONNX Runtime; lexical FTS5/BM25 + RRF prior + 1-hop anchor only)",
                "Large-scale 20,000+ note journal recall latency (use `sh scripts/bench-search.sh` for 20k-note scale)",
                "Live Vision OCR, ScreenCaptureKit frame throughput, and on-device speech recognition",
                "Real user journal (~/.local/share/fatfish, ~/.config/fatfish), host git repos, and Keychain",
            ],
        }
    finally:
        shutil.rmtree(tmp_root, ignore_errors=True)


def format_stats(name: str, stats: dict[str, Any]) -> str:
    return (
        f"  {name:<34} : "
        f"p50={stats['p50_ms']:6.2f} ms  p95={stats['p95_ms']:6.2f} ms  "
        f"min={stats['min_ms']:6.2f} ms  max={stats['max_ms']:6.2f} ms  "
        f"mean={stats['mean_ms']:6.2f} ms  (n={stats['samples']})"
    )


def format_text(report: dict[str, Any]) -> str:
    eng = report["engine"]
    iso = report["isolation"]
    fix = iso["fixtures"]
    bud = report["initial_context_budget"]
    start_b = bud["onboard_start"]
    rev_b = bud["onboard_review_initial"]
    mcp = report["warm_mcp_recall"]
    cli = report["cold_cli_latency"]

    lines = [
        "== Fatfish Isolated Real-Engine /onboard Recall & Initial Context Budget ==",
        f"Binary: {eng['binary_version']} | profile={eng['build_profile']} | mode={eng['retrieval_mode']}",
        f"Corpus: golden={fix['golden_corpus_items']} + search-eval={fix['search_eval_corpus_items']} "
        f"(seeded={fix['total_seeded_observations']} in {iso['seed_elapsed_ms']:.1f} ms) + 1 committed brief + 1 stopped draft",
        f"Safety: synthetic_only={str(iso['synthetic_fixtures_only']).lower()} | isolated_home={str(iso['isolated_home']).lower()}"
        + (f" | warm_mcp_rss={eng['mcp_warm_rss_mb']:.2f} MiB" if eng["mcp_warm_rss_mb"] is not None else ""),
        "",
        "-- Initial Context Budget (measured bytes & ~tokens = ceil(bytes/4)) --",
        f"  onboard start full JSON            : {start_b['full_response_bytes']:5d} B (~{start_b['full_response_approx_tokens']} tok)",
        f"  onboard start initial_guess JSON   : {start_b['initial_guess_json_bytes']:5d} B (~{start_b['initial_guess_approx_tokens']} tok)",
        f"  onboard start recent_context_2h    : {start_b['recent_context_bytes']:5d} B (~{start_b['recent_context_approx_tokens']} tok, "
        f"{start_b['recent_context_line_count']}/{start_b['recent_context_line_cap']} lines)",
        f"  onboard review initial (CLI JSON)  : {rev_b['cli_review_json_bytes']:5d} B (~{rev_b['cli_review_approx_tokens']} tok, "
        f"steps={rev_b['shown_steps']}, frames={rev_b['frame_refs_count']}, inline_png={str(rev_b['has_inline_png']).lower()})",
        f"  onboard review initial (MCP text)  : {rev_b['mcp_get_item_text_bytes']:5d} B (~{rev_b['mcp_get_item_approx_tokens']} tok)",
    ]
    preferred_order = [
        "initial_24h_budget_200",
        "initial_24h_budget_800",
        "initial_24h_budget_4000",
        "query_oauth_budget_800",
        "query_brief_terms_budget_800",
        "query_brief_anchor_1hop_budget_800",
    ]
    ordered_labels = [k for k in preferred_order if k in bud["context_packing"]] + [
        k for k in bud["context_packing"] if k not in preferred_order
    ]
    for label in ordered_labels:
        case = bud["context_packing"][label]
        brief_tag = " brief=yes" if case["onboard_brief_present"] else ""
        cap_tag = "ok" if case["within_budget"] else "OVER"
        lines.append(
            f"  {label:<34} : {case['output_bytes']:5d}/{case['budget_cap_bytes']:5d} B "
            f"(~{case['approx_tokens']:4d}/{case['budget_tokens']:4d} tok, {case['utilization_pct']:5.1f}%, "
            f"bullets={case['bullet_count']:2d}, cap={cap_tag}{brief_tag})"
        )

    lines.extend(
        [
            "",
            f"-- Warm Persistent Engine Recall (`fatfish mcp`, warmup={mcp['warmup_iterations']}, samples={mcp['measured_samples']}) --",
            format_stats("mcp.recall_context (24h, b=800)", mcp["recall_context_initial_24h"]),
            format_stats("mcp.recall_context (5 queries)", mcp["recall_context_queries_budget800"]),
            format_stats("mcp.recall_context (1-hop anchor)", mcp["recall_context_anchor_1hop"]),
            format_stats("mcp.search_memory (5 queries)", mcp["search_memory"]),
            format_stats("mcp.recent_activity (moments)", mcp["recent_activity_moments"]),
            format_stats("mcp.get_item (onboard review)", mcp["get_item_onboard_review"]),
            format_stats("mcp.get_item (saved task)", mcp["get_item_saved_task"]),
            f"  Saved task text: {bud['saved_task']['text_bytes']} B (~{bud['saved_task']['approx_tokens']} tokens)",
            "",
            f"-- Cold Subprocess CLI Latency (spawn + SQLCipher open, warmup=1, samples={cli['measured_samples']}) --",
            format_stats("cli.onboard start", cli["onboard_start"]),
            format_stats("cli.context --since 24h", cli["context_initial_24h_budget800"]),
            format_stats("cli.context (1-hop anchor)", cli["context_anchor_1hop_budget800"]),
            format_stats("cli.onboard review", cli["onboard_review"]),
            format_stats("cli.onboard resume", cli["onboard_resume"]),
            format_stats("cli.onboard show", cli["onboard_show"]),
            "",
            "-- Aspirational Targets (informational only; never fail CI) --",
        ]
    )
    for target in report["aspirational_targets"]:
        lines.append(
            f"  {target['metric']:<38} measured={target['measured']:<26} target={target['target']:<26} [{target['status']}]"
        )
    lines.append("")
    lines.append("-- Not Covered by This Isolated Engine Benchmark --")
    for item in report["not_covered"]:
        lines.append(f"  - {item}")
    return "\n".join(lines)


def parse_args(argv: list[str]) -> argparse.Namespace:
    default_root = str(Path(__file__).resolve().parent.parent)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fatfish", required=True, help="Path to compiled fatfish binary")
    parser.add_argument("--repo-root", default=default_root, help="Path to fatfish repo root")
    parser.add_argument("--warmup", type=int, default=3, help="Warmup iterations for warm MCP recall")
    parser.add_argument("--samples", type=int, default=15, help="Measured samples for warm MCP recall")
    parser.add_argument("--cli-samples", type=int, default=5, help="Measured samples for cold CLI subprocesses")
    parser.add_argument("--build-profile", default="unknown", help="Binary build profile label (release/debug/custom)")
    parser.add_argument("--json-out", default="", help="Optional file path to write JSON report")
    parser.add_argument("--format", choices=("text", "json"), default="text", help="Stdout output format")
    args = parser.parse_args(argv)
    if not (0 <= args.warmup <= 50):
        parser.error("--warmup must be in 0..50")
    if not (1 <= args.samples <= 200):
        parser.error("--samples must be in 1..200")
    if not (1 <= args.cli_samples <= 50):
        parser.error("--cli-samples must be in 1..50")
    return args


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    try:
        report = run_benchmark(args)
    except Exception as exc:
        print(f"bench-onboard-engine: FAIL: {exc}", file=sys.stderr)
        return 1

    serialized = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(serialized, encoding="utf-8")

    if args.format == "json":
        sys.stdout.write(serialized)
    else:
        print(format_text(report))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
