"""Select the probe's private application identifier from an Apple profile."""
import datetime
import fnmatch
import hashlib
import plistlib
import sys
from pathlib import Path

profile_path, identity, info_path, output_path = sys.argv[1:]
profile = plistlib.loads(Path(profile_path).read_bytes())
info = plistlib.loads(Path(info_path).read_bytes())
entitlements = profile["Entitlements"]
prefix = profile["ApplicationIdentifierPrefix"][0]
identifier = prefix + "." + info["CFBundleIdentifier"]
team = entitlements["com.apple.developer.team-identifier"]
certificates = {hashlib.sha1(cert).hexdigest().upper() for cert in profile["DeveloperCertificates"]}
if not (
    identity.upper() in certificates
    and "OSX" in profile["Platform"]
    and profile["ExpirationDate"] > datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
    and team in profile["TeamIdentifier"]
    and fnmatch.fnmatchcase(identifier, entitlements["com.apple.application-identifier"])
):
    sys.exit("BLOCKED: profile does not authorize this certificate, bundle, platform or date")

# An app's application identifier is its private default Keychain access group.
# No sharing group, debugger access or library-validation exception is requested.
Path(output_path).write_bytes(plistlib.dumps({
    "com.apple.application-identifier": identifier,
    "com.apple.developer.team-identifier": team,
}))
print("Profile permits application identifier: " + identifier)
