"""Honesty checks for SP-03 physical/isolation/renewal evidence. Inventing PASS fails."""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MATRIX = ROOT / "acceptance/sp03-physical-matrix.json"
SIGNED_EVIDENCE = ROOT / "acceptance/sp03-macos-evidence.jsonl"
TESTS = ROOT / "src/journal/tests.rs"
RFC3339 = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z$")
PHYSICAL = {
    "lock_unlock",
    "sleep_wake",
    "logout_login",
    "reboot",
    "fast_user_switching",
    "open_handle_then_reopen",
}
OPERATOR = PHYSICAL | {"second_app_isolation", "resign_preexisting_key_and_journal"}
ALLOWED = {"NOT_RUN", "BLOCKED", "FAIL", "PASS"}


def load_matrix(path=MATRIX):
    data = json.loads(path.read_text())
    if data.get("kind") != "sp03_physical_matrix":
        raise SystemExit("FAIL: expected sp03_physical_matrix")
    return data


def require_not_claim(data):
    if data.get("capture_enabled") or data.get("release_approved"):
        raise SystemExit("FAIL: matrix must not claim capture or release")
    if data.get("harness_keychain", {}).get("file_based_login_keychain"):
        raise SystemExit("FAIL: harness is Data Protection Keychain, not file-based")
    if not data.get("harness_keychain", {}).get("use_data_protection_keychain"):
        raise SystemExit("FAIL: harness must document kSecUseDataProtectionKeychain")
    renewal = data.get("profile_renewal") or {}
    if renewal.get("apple_portal_steps_in_repo"):
        raise SystemExit("FAIL: repo must not claim Apple portal automation")
    if renewal.get("status") not in {"NOT_RENEWED", "RENEWED"}:
        raise SystemExit("FAIL: profile_renewal.status")
    expiry = renewal.get("expires_utc_after_renewal")
    if renewal.get("status") == "RENEWED":
        if not (isinstance(expiry, str) and RFC3339.match(expiry)):
            raise SystemExit("FAIL: renewal requires expires_utc_after_renewal RFC3339")
    elif expiry is not None:
        raise SystemExit("FAIL: expires_utc_after_renewal only after RENEWED")


def isolation_pass_allowed(row):
    if row.get("missing_entitlement_only") is not False:
        return False
    if row.get("independently_signed") is not True:
        return False
    if row.get("own_item_os_status") != 0:
        return False
    for field in (
        "cross_read_named_group_os_status",
        "cross_read_default_group_os_status",
        "cross_update_os_status",
        "cross_delete_os_status",
    ):
        status = row.get(field)
        if not isinstance(status, int) or status == 0:
            return False
    return row.get("fatfish_item_retained") is True and row.get("journal_unchanged") is True


def resign_pass_allowed(row, renewal):
    return (
        row.get("duplicate_create_os_status") == -25299
        and row.get("key_read_os_status") == 0
        and row.get("reopen_after") == "SYNTHETIC_KEYED_JOURNAL_PASS"
        and row.get("journal_unchanged") is True
        and row.get("silent_replace") is False
        and isinstance(renewal.get("expires_utc_after_renewal") or row.get("expires_utc_after_renewal"), str)
        and RFC3339.match(renewal.get("expires_utc_after_renewal") or row.get("expires_utc_after_renewal"))
    )


def physical_pass_allowed(row):
    return (
        isinstance(row.get("operator_utc"), str)
        and RFC3339.match(row["operator_utc"])
        and row.get("operator")
        and row.get("reopen_after") == "SYNTHETIC_KEYED_JOURNAL_PASS"
        and row.get("journal_unchanged") is True
        and row.get("resume_paused") is True
    )


def validate_rows(data):
    rows = {row["id"]: row for row in data.get("rows") or []}
    missing = OPERATOR - rows.keys()
    if missing:
        raise SystemExit("FAIL: missing rows " + ",".join(sorted(missing)))
    for row_id, row in rows.items():
        status = row.get("status")
        if status not in ALLOWED:
            raise SystemExit("FAIL: " + row_id + " status")
        if status == "NOT_RUN":
            if row.get("operator_utc"):
                raise SystemExit("FAIL: " + row_id + " NOT_RUN has operator_utc")
            continue
        if status != "PASS":
            continue
        if not row.get("operator_utc") or not RFC3339.match(str(row["operator_utc"])):
            raise SystemExit("FAIL: " + row_id + " PASS needs operator_utc")
        if row_id == "second_app_isolation":
            if not isolation_pass_allowed(row):
                raise SystemExit("FAIL: isolation PASS needs independently signed denials")
        elif row_id == "resign_preexisting_key_and_journal":
            if not resign_pass_allowed(row, data.get("profile_renewal") or {}):
                raise SystemExit("FAIL: resign PASS needs pre-existing key, no replace")
        elif row_id in PHYSICAL:
            if not physical_pass_allowed(row):
                raise SystemExit("FAIL: " + row_id + " PASS needs operator reopen evidence")
        else:
            raise SystemExit("FAIL: unknown PASS row " + row_id)
    if data.get("status") == "PASS":
        if any(rows[row_id].get("status") != "PASS" for row_id in OPERATOR):
            raise SystemExit("FAIL: matrix PASS requires every operator row PASS")


def software_anchors_present():
    text = TESTS.read_text()
    for name in (
        "wrong_missing_key_and_second_writer_never_reset_the_store",
        "keyed_native_fixture_creates_reopens_and_preserves_existing_store",
        "keyed_hold_samples_open_handle_and_releases_for_reopen",
    ):
        if name not in text:
            raise SystemExit("FAIL: missing fail-closed test " + name)


def signed_evidence_does_not_claim_physical():
    for line in SIGNED_EVIDENCE.read_text().splitlines():
        report = json.loads(line)
        if report.get("physical_lock") not in (None, "NOT_RUN"):
            raise SystemExit("FAIL: signed evidence invented a physical pass")
        if report.get("release_approved"):
            raise SystemExit("FAIL: signed evidence claimed release")


def self_test():
    data = load_matrix()
    require_not_claim(data)
    validate_rows(data)
    if data["status"] != "NOT_RUN":
        raise SystemExit("FAIL: committed template must stay NOT_RUN until Kristian runs it")
    if data["profile_renewal"]["status"] != "NOT_RENEWED":
        raise SystemExit("FAIL: committed template is not renewed")
    if data["rows"][6]["id"] != "second_app_isolation":
        raise SystemExit("FAIL: isolation row order")
    fake = json.loads(json.dumps(data))
    fake["rows"][6]["status"] = "PASS"
    fake["rows"][6]["operator_utc"] = "2026-09-17T00:00:00Z"
    fake["rows"][6]["missing_entitlement_only"] = True
    try:
        validate_rows(fake)
    except SystemExit:
        pass
    else:
        raise SystemExit("FAIL: missing-entitlement isolation must not PASS")
    fake["rows"][0]["status"] = "PASS"
    fake["rows"][0]["operator_utc"] = "2026-09-17T00:00:00Z"
    try:
        validate_rows(fake)
    except SystemExit:
        pass
    else:
        raise SystemExit("FAIL: physical PASS without reopen evidence")
    isolation_ok = json.loads(json.dumps(data))
    isolation_ok["rows"][6].update({
        "status": "PASS", "operator": "Kristian", "operator_utc": "2026-09-17T12:00:00Z",
        "independently_signed": True, "missing_entitlement_only": False,
        "own_item_os_status": 0, "cross_read_named_group_os_status": -25300,
        "cross_read_default_group_os_status": -25300, "cross_update_os_status": -34018,
        "cross_delete_os_status": -34018, "fatfish_item_retained": True,
        "journal_unchanged": True,
    })
    validate_rows(isolation_ok)
    software_anchors_present()
    signed_evidence_does_not_claim_physical()


if __name__ == "__main__":
    self_test()
    print(json.dumps({"status": "SP03_EVIDENCE_TEMPLATE_HONEST", "physical_matrix": "NOT_RUN",
                      "profile_renewal": "NOT_RENEWED", "release_approved": False}))
    sys.exit(0)
