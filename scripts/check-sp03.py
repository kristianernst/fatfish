"""Run the signed synthetic Keychain/journal lifecycle; requires an absent fixture key.

Usage: python3 -B scripts/check-sp03.py IDENTITY DIRECTORY
SQLCipher is linked into the probe (BRA-169), so probe verbs get "" in their
library slot; a non-empty path must be refused with exit 64 (BRA-170).
"""
import hashlib
import json
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

identity, directory_arg = sys.argv[1:]
root = Path(__file__).resolve().parent.parent
app = root / "target/native/FatFishProbe.app"
probe = app / "Contents/MacOS/FatFishProbe"
LINKED = ""  # library slot: empty selects the linked SQLCipher
REFUSED = 64  # exit for a non-empty library path
directory = Path(directory_arg).resolve()
new_directory = directory.with_name(directory.name + "-denied")
if directory.exists() or new_directory.exists():
    sys.exit("BLOCKED: both fixture directories must be new")
subprocess.run(["codesign", "--verify", "--strict", str(app)], check=True)


def run(case, executable, arguments, expected, field=None, value=None):
    result = subprocess.run([str(executable), *map(str, arguments)], capture_output=True, text=True)
    reports = [json.loads(line) for line in result.stdout.splitlines()]
    print(json.dumps({"case": case, "exit_code": result.returncode, "reports": reports}), flush=True)
    if result.returncode != expected or not reports:
        sys.exit("FAIL: " + case)
    if field is not None and reports[-1].get(field) != value:
        sys.exit("FAIL: " + case + " " + field)


def normal(case, arguments, expected=0, field=None, value=None):
    run(case, probe, arguments, expected, field, value)


def snapshot():
    return {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in directory.iterdir()}


normal("signed_cipher", ["sqlcipher-inspect", LINKED], field="storage_test_eligible", value=True)
normal("key_initially_absent", ["keychain-read"], 2, "os_status", -25300)
normal("absent_key_no_create", ["journal-create", LINKED, directory], 2, "disk_database_opened", False)
if directory.exists():
    sys.exit("FAIL: missing key created a directory")
normal("key_create", ["keychain-create"], field="os_status", value=0)
normal("key_read_policy", ["keychain-read"], field="stored_policy_valid", value=True)
normal("journal_create", ["journal-create", LINKED, directory], field="correct_key_reopen", value=True)
normal("fresh_process_reopen", ["journal-reopen", LINKED, directory], field="restart_mode", value=True)
normal("duplicate_key_no_replace", ["keychain-create"], 2, "os_status", -25299)
normal("reopen_after_duplicate_key", ["journal-reopen", LINKED, directory])
before = snapshot()
normal("duplicate_store_no_reset", ["journal-create", LINKED, directory], 2, "reason", "journal_directory_must_be_new")
# Formerly system_sqlite_inspection / system_sqlite_no_create: the path used to be
# loaded; now any library path must be refused, never silently ignored.
normal("library_path_refused_inspect", ["sqlcipher-inspect", "/usr/lib/libsqlite3.dylib"], REFUSED,
       "reason", "library_argument_unsupported")
normal("library_path_refused_create", ["journal-create", "/usr/lib/libsqlite3.dylib", new_directory], REFUSED,
       "reason", "library_argument_unsupported")
if new_directory.exists() or before != snapshot():
    sys.exit("FAIL: rejected create changed fixture files")

with tempfile.TemporaryDirectory(prefix="sp03-denied-", dir=root / "target/native") as temporary:
    denied = Path(temporary) / "Denied.app"
    shutil.copytree(app, denied)
    (denied / "Contents/embedded.provisionprofile").unlink()
    info_path = denied / "Contents/Info.plist"
    info = plistlib.loads(info_path.read_bytes())
    info["CFBundleIdentifier"] = "org.fatfish.m1.denied"
    info_path.write_bytes(plistlib.dumps(info))
    entitlements = Path(temporary) / "empty.plist"
    entitlements.write_bytes(plistlib.dumps({}))
    subprocess.run(["codesign", "--force", "--sign", identity, "--options", "runtime",
                    "--timestamp=none", "--entitlements", str(entitlements), str(denied)], check=True)
    subprocess.run(["codesign", "--verify", "--strict", str(denied)], check=True)
    denied_probe = denied / "Contents/MacOS/FatFishProbe"
    for command in ["keychain-create", "keychain-read", "keychain-delete-fixture"]:
        run("missing_entitlement_" + command, denied_probe, [command], 2,
            "signing_access_group_valid", False)
    run("denied_identity_no_create", denied_probe, ["journal-create", LINKED, new_directory], 2,
        "disk_database_opened", False)
    run("denied_identity_no_reopen", denied_probe, ["journal-reopen", LINKED, directory], 2,
        "disk_database_opened", False)
if new_directory.exists() or before != snapshot():
    sys.exit("FAIL: denied identity changed fixture files")
normal("owner_reopens_after_denied_identity", ["journal-reopen", LINKED, directory])
before = snapshot()
normal("delete_owned_fixture_key", ["keychain-delete-fixture"], field="os_status", value=0)
normal("deleted_key_absent", ["keychain-read"], 2, "os_status", -25300)
normal("lost_key_existing_store_no_reset", ["journal-reopen", LINKED, directory], 2, "disk_database_opened", False)
normal("lost_key_no_new_store", ["journal-create", LINKED, new_directory], 2, "disk_database_opened", False)
if new_directory.exists() or before != snapshot():
    sys.exit("FAIL: key loss changed fixture files")
shutil.rmtree(directory)
print(json.dumps({"status": "SIGNED_KEYCHAIN_JOURNAL_SMOKE_PASS", "fixture_key_removed": True,
                  "fixture_directory_removed": True, "capture_enabled": False,
                  "physical_lock": "NOT_RUN", "second_app_isolation": "NOT_RUN",
                  "profile_renewal": "NOT_RENEWED", "release_approved": False}))
