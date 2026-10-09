"""Kristian-facing SP-03 lifecycle driver. Never invents physical PASS."""
from __future__ import annotations

import datetime
import hashlib
import json
import plistlib
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = ROOT / "target/native/FatFishProbe.app"
PROBE = APP / "Contents/MacOS/FatFishProbe"
ISOLATION_APP = ROOT / "target/native/FatFishIsolation.app"
ISOLATION = ISOLATION_APP / "Contents/MacOS/FatFishProbe"
# SQLCipher is linked into the probe (BRA-169). Probe verbs keep a library slot
# that must be empty; a non-empty path is refused with exit 64 (BRA-170).
LINKED = ""


def usage():
    sys.exit(
        "Usage:\n"
        "  python3 -B scripts/check-sp03-lifecycle.py validate\n"
        "  python3 -B scripts/check-sp03-lifecycle.py record-profile PROFILE\n"
        "  python3 -B scripts/check-sp03-lifecycle.py snapshot DIRECTORY\n"
        "  python3 -B scripts/check-sp03-lifecycle.py isolation IDENTITY DIRECTORY\n"
        "  python3 -B scripts/check-sp03-lifecycle.py after DIRECTORY\n"
        "  python3 -B scripts/check-sp03-lifecycle.py resign DIRECTORY\n"
        "  python3 -B scripts/check-sp03-lifecycle.py hold DIRECTORY SECONDS\n"
        "Physical PASS is operator-only. See docs/test-plans/sp03-physical-lifecycle.md"
    )


def reports_from(result):
    reports = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
    return result.returncode, reports


def run_probe(executable, arguments):
    result = subprocess.run([str(executable), *map(str, arguments)], capture_output=True, text=True)
    code, reports = reports_from(result)
    print(json.dumps({"executable": str(executable), "args": arguments, "exit_code": code,
                      "reports": reports}), flush=True)
    return code, reports


def snapshot(directory):
    path = Path(directory)
    hashes = {entry.name: hashlib.sha256(entry.read_bytes()).hexdigest()
              for entry in sorted(path.iterdir()) if entry.is_file()}
    print(json.dumps({"kind": "journal_snapshot", "files": hashes, "physical_lock": "NOT_RUN"}))
    return hashes


def profile_expiry(profile):
    decoded = subprocess.run(["security", "cms", "-D", "-i", profile], capture_output=True, check=True)
    data = plistlib.loads(decoded.stdout)
    expiry = data["ExpirationDate"]
    if expiry.tzinfo is None:
        expiry = expiry.replace(tzinfo=datetime.timezone.utc)
    stamp = expiry.astimezone(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    print(json.dumps({
        "kind": "profile_expiry",
        "status": "RECORDED_TIMESTAMP_ONLY",
        "expires_utc_after_renewal": stamp,
        "profile_uuid": data.get("UUID"),
        "owner_action": "Kristian via Al; matrix status NOT_RENEWED",
        "apple_portal_steps_in_repo": False,
        "release_approved": False,
    }, default=str))
    return stamp


def isolation(identity, directory):
    if not ISOLATION.exists():
        print(json.dumps({"status": "NOT_RUN", "reason": "isolation_app_not_provisioned",
                          "identity": identity, "missing_entitlement_only": True,
                          "release_approved": False}))
        sys.exit(2)
    before = snapshot(directory)
    for command in (["codesign", "--verify", "--strict", str(APP)],
                    ["codesign", "--verify", "--strict", str(ISOLATION_APP)]):
        subprocess.run(command, check=True)
    created = run_probe(ISOLATION, ["keychain-create"])
    created_status = created[1][-1].get("os_status") if created[1] else None
    if created[0] != 0 and created_status != -25299:
        print(json.dumps({"status": "NOT_RUN", "reason": "isolation_own_item_unavailable",
                          "identity": identity, "release_approved": False}))
        sys.exit(2)
    own = run_probe(ISOLATION, ["keychain-read"])
    if own[0] != 0:
        print(json.dumps({"status": "NOT_RUN", "reason": "isolation_own_item_unreadable",
                          "identity": identity, "release_approved": False}))
        sys.exit(2)
    code, reports = run_probe(ISOLATION, ["keychain-cross"])
    fatfish = run_probe(PROBE, ["keychain-read"])
    reopen = run_probe(PROBE, ["journal-reopen", LINKED, directory])
    after_hashes = snapshot(directory)
    summary = next((item for item in reports if item.get("kind") == "keychain_cross_summary"),
                   reports[-1] if reports else {})
    row = {
        "id": "second_app_isolation",
        "status": "NOT_RUN",
        "identity": identity,
        "independently_signed": True,
        "missing_entitlement_only": False,
        "own_item_os_status": 0,
        "cross_exit_code": code,
        "cross_read_default_group_os_status": summary.get("cross_read_default_group_os_status"),
        "cross_read_named_group_os_status": summary.get("cross_read_named_group_os_status"),
        "cross_update_os_status": summary.get("cross_update_os_status"),
        "cross_delete_os_status": summary.get("cross_delete_os_status"),
        "cross": summary,
        "fatfish_item_retained": fatfish[0] == 0,
        "reopen_after": (reopen[1][-1].get("status") if reopen[1] else None),
        "journal_unchanged": before == after_hashes,
        "physical_lock": "NOT_RUN",
        "release_approved": False,
        "note": "software observation; row stays NOT_RUN until Kristian records operator_utc",
    }
    if not (code == 0 and fatfish[0] == 0 and reopen[0] == 0 and before == after_hashes):
        row["status"] = "FAIL"
    print(json.dumps(row))
    run_probe(ISOLATION, ["keychain-delete-fixture"])
    sys.exit(0 if row["status"] != "FAIL" else 2)


def after(directory, try_duplicate=False):
    before = snapshot(directory)
    read = run_probe(PROBE, ["keychain-read"])
    duplicate = None
    if try_duplicate:
        if read[0] != 0:
            after_hashes = snapshot(directory)
            print(json.dumps({
                "kind": "lifecycle_resign",
                "status": "FAIL",
                "reason": "preexisting_key_unreadable_no_replace",
                "key_read_os_status": read[1][-1].get("os_status") if read[1] else None,
                "journal_unchanged": before == after_hashes,
                "silent_replace": False,
                "physical_lock": "NOT_RUN",
                "release_approved": False,
            }))
            sys.exit(2)
        duplicate = run_probe(PROBE, ["keychain-create"])
    code, reports = run_probe(PROBE, ["journal-reopen", LINKED, directory])
    after_hashes = snapshot(directory)
    print(json.dumps({
        "kind": "lifecycle_resign" if try_duplicate else "lifecycle_after",
        "status": "NOT_RUN",
        "reopen_exit": code,
        "reopen_after": reports[-1].get("status") if reports else None,
        "resume_paused": reports[-1].get("restart_paused") if reports else None,
        "key_read_os_status": read[1][-1].get("os_status") if read[1] else None,
        "duplicate_create_os_status": duplicate[1][-1].get("os_status") if duplicate and duplicate[1] else None,
        "journal_unchanged": before == after_hashes,
        "silent_replace": False,
        "physical_lock": "NOT_RUN",
        "release_approved": False,
        "note": "fill operator_utc in acceptance/sp03-physical-matrix.json; do not claim PASS here",
    }))
    ok = code == 0 and before == after_hashes and (not try_duplicate or (duplicate and duplicate[1]
          and duplicate[1][-1].get("os_status") == -25299))
    sys.exit(0 if ok else 2)


def hold(directory, seconds):
    code, reports = run_probe(PROBE, ["journal-hold", LINKED, directory, seconds])
    keychain = next((item.get("os_status") for item in reversed(reports)
                     if item.get("kind") == "keychain_read"), None)
    handle = next((item.get("open_handle") for item in reversed(reports)
                   if item.get("kind") == "keyed_journal_hold"), None)
    print(json.dumps({"kind": "journal_hold", "exit_code": code, "physical_lock": "NOT_RUN",
                      "release_approved": False, "already_open_handle": handle,
                      "keychain_os_status_during": keychain, "reports_tail": reports[-3:]}))
    sys.exit(code)


def main(argv):
    if not argv:
        usage()
    command = argv[0]
    if command == "validate":
        raise SystemExit(subprocess.call([sys.executable, "-B", str(ROOT / "scripts/sp03_evidence.py")]))
    if command == "record-profile" and len(argv) == 2:
        profile_expiry(argv[1])
        return
    if command == "snapshot" and len(argv) == 2:
        snapshot(argv[1])
        return
    if command == "isolation" and len(argv) == 3:
        isolation(*argv[1:])
        return
    if command == "after" and len(argv) == 2:
        after(*argv[1:])
        return
    if command == "resign" and len(argv) == 2:
        after(*argv[1:], try_duplicate=True)
        return
    if command == "hold" and len(argv) == 3:
        hold(*argv[1:])
        return
    usage()


if __name__ == "__main__":
    main(sys.argv[1:])
