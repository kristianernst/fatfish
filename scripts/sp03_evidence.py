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
HOLD_PHYSICAL = {
    "lock_unlock",
    "sleep_wake",
    "fast_user_switching",
    "open_handle_then_reopen",
}
PROCESS_ENDS = {"logout_login", "reboot"}
OPERATOR = PHYSICAL | {"second_app_isolation", "resign_preexisting_key_and_journal"}
ALLOWED = {"NOT_RUN", "BLOCKED", "FAIL", "PASS"}
ERR_SEC_ITEM_NOT_FOUND = -25300
ERR_SEC_MISSING_ENTITLEMENT = -34018
ISOLATION_DENIALS = {
    "cross_read_default_group_os_status": ERR_SEC_ITEM_NOT_FOUND,
    "cross_read_named_group_os_status": ERR_SEC_MISSING_ENTITLEMENT,
    "cross_update_os_status": ERR_SEC_MISSING_ENTITLEMENT,
    "cross_delete_os_status": ERR_SEC_MISSING_ENTITLEMENT,
}
CLEAR_FIELDS = (
    "operator",
    "operator_utc",
    "already_open_handle",
    "keychain_os_status_during",
    "reopen_after",
    "journal_unchanged",
    "resume_paused",
    "independently_signed",
    "own_item_os_status",
    "cross_read_named_group_os_status",
    "cross_read_default_group_os_status",
    "cross_update_os_status",
    "cross_delete_os_status",
    "fatfish_item_retained",
    "duplicate_create_os_status",
    "key_read_os_status",
    "expires_utc_after_renewal",
)


def load_matrix(path=MATRIX):
    data = json.loads(path.read_text())
    if data.get("kind") != "sp03_physical_matrix":
        raise SystemExit("FAIL: expected sp03_physical_matrix")
    return data


def row(data, row_id):
    return next(item for item in data["rows"] if item["id"] == row_id)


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
    for field, expected in ISOLATION_DENIALS.items():
        if row.get(field) != expected:
            return False
    return row.get("fatfish_item_retained") is True and row.get("journal_unchanged") is True


def resign_pass_allowed(row, renewal):
    expiry = renewal.get("expires_utc_after_renewal")
    return (
        renewal.get("status") == "RENEWED"
        and isinstance(expiry, str)
        and RFC3339.match(expiry)
        and row.get("expires_utc_after_renewal") == expiry
        and row.get("duplicate_create_os_status") == -25299
        and row.get("key_read_os_status") == 0
        and row.get("reopen_after") == "SYNTHETIC_KEYED_JOURNAL_PASS"
        and row.get("journal_unchanged") is True
        and row.get("silent_replace") is False
    )


def physical_pass_allowed(row):
    if not (
        isinstance(row.get("operator_utc"), str)
        and RFC3339.match(row["operator_utc"])
        and row.get("operator")
        and row.get("reopen_after") == "SYNTHETIC_KEYED_JOURNAL_PASS"
        and row.get("journal_unchanged") is True
        and row.get("resume_paused") is True
    ):
        return False
    row_id = row.get("id")
    if row_id in HOLD_PHYSICAL:
        return (
            row.get("already_open_handle") is True
            and isinstance(row.get("keychain_os_status_during"), int)
        )
    if row_id in PROCESS_ENDS:
        return row.get("already_open_handle") == "n/a_process_does_not_survive"
    return False


def validate_rows(data):
    rows = {item["id"]: item for item in data.get("rows") or []}
    missing = OPERATOR - rows.keys()
    if missing:
        raise SystemExit("FAIL: missing rows " + ",".join(sorted(missing)))
    for row_id, item in rows.items():
        status = item.get("status")
        if status not in ALLOWED:
            raise SystemExit("FAIL: " + row_id + " status")
        if status == "NOT_RUN":
            if item.get("operator_utc"):
                raise SystemExit("FAIL: " + row_id + " NOT_RUN has operator_utc")
            continue
        if status != "PASS":
            continue
        if not item.get("operator_utc") or not RFC3339.match(str(item["operator_utc"])):
            raise SystemExit("FAIL: " + row_id + " PASS needs operator_utc")
        if row_id == "second_app_isolation":
            if not isolation_pass_allowed(item):
                raise SystemExit("FAIL: isolation PASS needs independently signed denials")
        elif row_id == "resign_preexisting_key_and_journal":
            if not resign_pass_allowed(item, data.get("profile_renewal") or {}):
                raise SystemExit("FAIL: resign PASS needs RENEWED profile and pre-existing key")
        elif row_id in PHYSICAL:
            if not physical_pass_allowed(item):
                raise SystemExit("FAIL: " + row_id + " PASS needs operator reopen evidence")
        else:
            raise SystemExit("FAIL: unknown PASS row " + row_id)
    if data.get("status") == "PASS":
        if any(rows[row_id].get("status") != "PASS" for row_id in OPERATOR):
            raise SystemExit("FAIL: matrix PASS requires every operator row PASS")


def validate(data):
    require_not_claim(data)
    validate_rows(data)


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


def is_untouched_template(data):
    if data.get("status") != "NOT_RUN":
        return False
    if (data.get("profile_renewal") or {}).get("status") != "NOT_RENEWED":
        return False
    return all(item.get("status") == "NOT_RUN" for item in data.get("rows") or [])


def template_self_test(data):
    if not is_untouched_template(data):
        raise SystemExit("FAIL: template self-test requires untouched NOT_RUN matrix")
    if data["rows"][6]["id"] != "second_app_isolation":
        raise SystemExit("FAIL: isolation row order")


def fixture_base():
    data = json.loads(MATRIX.read_text())
    data["status"] = "NOT_RUN"
    data["profile_renewal"]["status"] = "NOT_RENEWED"
    data["profile_renewal"]["expires_utc_after_renewal"] = None
    for item in data["rows"]:
        item["status"] = "NOT_RUN"
        for key in CLEAR_FIELDS:
            if key in item:
                item[key] = None
        if item["id"] in PROCESS_ENDS:
            item["already_open_handle"] = "n/a_process_does_not_survive"
        if item["id"] == "second_app_isolation":
            item["missing_entitlement_only"] = True
        if item["id"] == "resign_preexisting_key_and_journal":
            item["silent_replace"] = False
    return data


def expect_fail(data, label):
    try:
        validate(data)
    except SystemExit:
        return
    raise SystemExit("FAIL: " + label)


def mark_operator(item, stamp="2026-09-17T12:00:00Z"):
    item["status"] = "PASS"
    item["operator"] = "Kristian"
    item["operator_utc"] = stamp


def fill_physical(item, hold):
    mark_operator(item)
    item["reopen_after"] = "SYNTHETIC_KEYED_JOURNAL_PASS"
    item["journal_unchanged"] = True
    item["resume_paused"] = True
    if hold:
        item["already_open_handle"] = True
        item["keychain_os_status_during"] = 0
    else:
        item["already_open_handle"] = "n/a_process_does_not_survive"


def fill_isolation(item):
    mark_operator(item)
    item.update({
        "independently_signed": True,
        "missing_entitlement_only": False,
        "own_item_os_status": 0,
        "cross_read_default_group_os_status": ERR_SEC_ITEM_NOT_FOUND,
        "cross_read_named_group_os_status": ERR_SEC_MISSING_ENTITLEMENT,
        "cross_update_os_status": ERR_SEC_MISSING_ENTITLEMENT,
        "cross_delete_os_status": ERR_SEC_MISSING_ENTITLEMENT,
        "fatfish_item_retained": True,
        "journal_unchanged": True,
    })


def fill_resign(item, renewal, expiry="2026-12-22T21:08:47Z"):
    renewal["status"] = "RENEWED"
    renewal["expires_utc_after_renewal"] = expiry
    mark_operator(item)
    item.update({
        "duplicate_create_os_status": -25299,
        "key_read_os_status": 0,
        "reopen_after": "SYNTHETIC_KEYED_JOURNAL_PASS",
        "journal_unchanged": True,
        "silent_replace": False,
        "expires_utc_after_renewal": expiry,
    })


def fixture_self_test():
    fake = fixture_base()
    mark_operator(row(fake, "second_app_isolation"))
    row(fake, "second_app_isolation")["missing_entitlement_only"] = True
    expect_fail(fake, "missing-entitlement isolation must not PASS")

    fake = fixture_base()
    mark_operator(row(fake, "lock_unlock"))
    expect_fail(fake, "physical PASS without reopen evidence")

    fake = fixture_base()
    fill_physical(row(fake, "lock_unlock"), hold=False)
    expect_fail(fake, "lock PASS without held-handle evidence")

    fake = fixture_base()
    fill_physical(row(fake, "lock_unlock"), hold=True)
    row(fake, "lock_unlock")["already_open_handle"] = None
    expect_fail(fake, "lock PASS without already_open_handle")

    fake = fixture_base()
    fill_isolation(row(fake, "second_app_isolation"))
    row(fake, "second_app_isolation")["cross_read_named_group_os_status"] = -50
    expect_fail(fake, "isolation PASS with unrelated OSStatus")

    fake = fixture_base()
    fill_isolation(row(fake, "second_app_isolation"))
    row(fake, "second_app_isolation")["cross_read_named_group_os_status"] = ERR_SEC_ITEM_NOT_FOUND
    expect_fail(fake, "isolation PASS with item-not-found on named group")

    fake = fixture_base()
    fill_resign(row(fake, "resign_preexisting_key_and_journal"), fake["profile_renewal"])
    fake["profile_renewal"]["status"] = "NOT_RENEWED"
    fake["profile_renewal"]["expires_utc_after_renewal"] = None
    expect_fail(fake, "resign PASS without RENEWED profile")

    fake = fixture_base()
    fill_resign(row(fake, "resign_preexisting_key_and_journal"), fake["profile_renewal"])
    row(fake, "resign_preexisting_key_and_journal")["expires_utc_after_renewal"] = "2026-11-01T00:00:00Z"
    expect_fail(fake, "resign PASS with row-only expiry")

    isolation_ok = fixture_base()
    fill_isolation(row(isolation_ok, "second_app_isolation"))
    validate(isolation_ok)

    hold_ok = fixture_base()
    fill_physical(row(hold_ok, "lock_unlock"), hold=True)
    validate(hold_ok)

    logout_ok = fixture_base()
    fill_physical(row(logout_ok, "logout_login"), hold=False)
    validate(logout_ok)

    resign_ok = fixture_base()
    fill_resign(row(resign_ok, "resign_preexisting_key_and_journal"), resign_ok["profile_renewal"])
    validate(resign_ok)

    completed = fixture_base()
    for item in completed["rows"]:
        if item["id"] in HOLD_PHYSICAL:
            fill_physical(item, hold=True)
        elif item["id"] in PROCESS_ENDS:
            fill_physical(item, hold=False)
        elif item["id"] == "second_app_isolation":
            fill_isolation(item)
        elif item["id"] == "resign_preexisting_key_and_journal":
            fill_resign(item, completed["profile_renewal"])
    completed["status"] = "PASS"
    validate(completed)


def report(data, template):
    if template:
        payload = {
            "status": "SP03_EVIDENCE_TEMPLATE_HONEST",
            "physical_matrix": "NOT_RUN",
            "profile_renewal": "NOT_RENEWED",
            "release_approved": False,
        }
    else:
        payload = {
            "status": "SP03_EVIDENCE_VALID",
            "physical_matrix": data["status"],
            "profile_renewal": data["profile_renewal"]["status"],
            "release_approved": False,
        }
    print(json.dumps(payload))


def main(argv):
    path = Path(argv[0]) if argv else MATRIX
    data = load_matrix(path)
    validate(data)
    software_anchors_present()
    signed_evidence_does_not_claim_physical()
    fixture_self_test()
    template = path.resolve() == MATRIX.resolve() and is_untouched_template(data)
    if template:
        template_self_test(data)
    report(data, template)
    sys.exit(0)


if __name__ == "__main__":
    main(sys.argv[1:])
