#!/usr/bin/env python3
"""Read Report JSON from cargo/libtest logs, including same-line prefixes."""
from __future__ import annotations

import json
import sys
from pathlib import Path

REQUIRED = {
    "OWNER_CONTROLS_PASS",
    "ENROLLED_APP_E2E_PASS",
    "SYNTHETIC_JOURNAL_PASS",
}
BANNED_CLASS = {"live_ax", "physical", "personal_authz", "signed_fixture"}
PASS = (
    "linux_fake_lane: PASS run_class=fake_acquisition "
    "acquisition_type=fake content_type=synthetic "
    "live_ax=false live_screencapture=false capture_enabled=false "
    "release_approved=false explicit_skips=live_ax,signed_fixture,physical,personal_authz"
)
_DECODER = json.JSONDecoder()


def iter_objects(text):
    for raw in text.splitlines():
        line = raw.strip()
        i = 0
        while True:
            start = line.find("{", i)
            if start < 0:
                break
            try:
                obj, end = _DECODER.raw_decode(line, start)
            except json.JSONDecodeError:
                i = start + 1
                continue
            if isinstance(obj, dict):
                yield obj
            i = end


def scan(text):
    seen = set()
    for obj in iter_objects(text):
        run_class = obj.get("run_class")
        if run_class in BANNED_CLASS:
            raise SystemExit(f"BLOCKED: linux fake lane saw run_class={run_class}")
        if obj.get("live_ax") is True:
            raise SystemExit("BLOCKED: linux fake lane saw live_ax=true")
        if obj.get("live_screencapture") is True:
            raise SystemExit("BLOCKED: linux fake lane saw live_screencapture=true")
        if obj.get("content_type") == "personal":
            raise SystemExit("BLOCKED: linux fake lane saw content_type=personal")
        status = obj.get("status")
        if status not in REQUIRED:
            continue
        if obj.get("live_ax") is not False:
            raise SystemExit(f"BLOCKED: {status} missing live_ax=false")
        if obj.get("live_screencapture") is not False:
            raise SystemExit(f"BLOCKED: {status} missing live_screencapture=false")
        if obj.get("capture_enabled") is not False:
            raise SystemExit(f"BLOCKED: {status} missing capture_enabled=false")
        if run_class != "fake_acquisition":
            raise SystemExit(
                f"BLOCKED: {status} run_class={run_class!r} (need fake_acquisition)"
            )
        if obj.get("acquisition_type") != "fake":
            raise SystemExit(f"BLOCKED: {status} acquisition_type is not fake")
        if obj.get("content_type") != "synthetic":
            raise SystemExit(f"BLOCKED: {status} content_type is not synthetic")
        if obj.get("release_approved") is not False:
            raise SystemExit(f"BLOCKED: {status} missing release_approved=false")
        seen.add(status)
    missing = REQUIRED - seen
    if missing:
        raise SystemExit(
            "BLOCKED: linux fake lane missing PASS reports: "
            + ", ".join(sorted(missing))
        )
    return PASS


def _pass_obj(status):
    return {
        "status": status,
        "run_class": "fake_acquisition",
        "acquisition_type": "fake",
        "content_type": "synthetic",
        "live_ax": False,
        "live_screencapture": False,
        "capture_enabled": False,
        "release_approved": False,
    }


def _lines(prefix="", suffix="", extra=None):
    rows = [f"{prefix}{json.dumps(_pass_obj(s))}{suffix}" for s in sorted(REQUIRED)]
    if extra is not None:
        rows.append(f"{prefix}{json.dumps(extra)}{suffix}")
    return "\n".join(rows)


def _blocked(text, needle):
    try:
        scan(text)
    except SystemExit as exc:
        if needle not in str(exc):
            raise AssertionError(f"expected {needle!r} in {exc}") from exc
        return
    raise AssertionError(f"expected BLOCKED containing {needle!r}")


def self_test():
    assert scan(_lines()) == PASS
    assert scan(_lines(prefix="test owner::foo ... ")) == PASS
    assert scan(_lines(suffix="ok")) == PASS
    prefix = "test owner::foo ... "
    _blocked(_lines(prefix=prefix, extra={"live_ax": True}), "live_ax=true")
    _blocked(_lines(prefix=prefix, extra={"live_screencapture": True}), "live_screencapture=true")
    _blocked(_lines(prefix=prefix, extra={"content_type": "personal"}), "content_type=personal")
    for banned in sorted(BANNED_CLASS):
        _blocked(_lines(prefix=prefix, extra={"run_class": banned}), f"run_class={banned}")
    two = "\n".join(
        f"{prefix}{json.dumps(_pass_obj(s))}"
        for s in sorted(REQUIRED)
        if s != "OWNER_CONTROLS_PASS"
    )
    _blocked(two, "missing PASS reports")
    missing_flag = _pass_obj("OWNER_CONTROLS_PASS")
    del missing_flag["live_ax"]
    _blocked(_lines(prefix=prefix, extra=missing_flag), "missing live_ax=false")


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
        print("linux_fake_lane_reports: self-test PASS")
        return
    if len(argv) != 2:
        raise SystemExit("usage: linux_fake_lane_reports.py LOG | --self-test")
    print(scan(Path(argv[1]).read_text(encoding="utf-8", errors="replace")))


if __name__ == "__main__":
    main(sys.argv)
