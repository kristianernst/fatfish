#!/bin/sh
# Request a development profile through the existing Xcode account, without keys.
set -eu
cd "$(dirname "$0")/.."
test "$#" -ge 1 -a "$#" -le 2 || { echo "Usage: sh scripts/provision-probe.sh TEAM_ID [BUNDLE_ID]" >&2; exit 2; }
bundle=${2:-org.fatfish.m1.probe}
case "$bundle" in
  org.fatfish.m1.probe) root=target/sp03-provisioning ;;
  org.fatfish.m1.isolation) root=target/sp03-provisioning-isolation ;;
  *) echo "BLOCKED: bundle must be org.fatfish.m1.probe or org.fatfish.m1.isolation" >&2; exit 2 ;;
esac
python3 - "$1" "$bundle" "$root" <<'PY'
import plistlib, re, sys
from pathlib import Path

team, bundle, root_name = sys.argv[1:]
if not re.fullmatch(r'[A-Z0-9]{10}', team):
    sys.exit('BLOCKED: expected the certificate TeamIdentifier')
root = Path(root_name)
project = root / 'Probe.xcodeproj'
project.mkdir(parents=True, exist_ok=True)
objects = {}
def add(number, kind, **fields):
    identifier = f'{number:024X}'
    objects[identifier] = {'isa': kind, **fields}
    return identifier

source = add(1, 'PBXFileReference', lastKnownFileType='sourcecode.swift', path='main.swift', sourceTree='<group>')
product = add(2, 'PBXFileReference', explicitFileType='wrapper.application', path='Probe.app', sourceTree='BUILT_PRODUCTS_DIR')
products = add(3, 'PBXGroup', name='Products', children=[product], sourceTree='<group>')
group = add(4, 'PBXGroup', children=[source, products], sourceTree='<group>')
build_file = add(5, 'PBXBuildFile', fileRef=source)
sources = add(6, 'PBXSourcesBuildPhase', buildActionMask='2147483647', files=[build_file], runOnlyForDeploymentPostprocessing='0')
settings = dict(SDKROOT='macosx', MACOSX_DEPLOYMENT_TARGET='14.0', SWIFT_VERSION='5.0',
    PRODUCT_NAME='Probe', PRODUCT_BUNDLE_IDENTIFIER=bundle, GENERATE_INFOPLIST_FILE='YES',
    CODE_SIGN_STYLE='Automatic', CODE_SIGN_IDENTITY='Apple Development', DEVELOPMENT_TEAM=team,
    CODE_SIGN_ENTITLEMENTS='Probe.entitlements', ENABLE_HARDENED_RUNTIME='YES', ALWAYS_SEARCH_USER_PATHS='NO')
config = add(7, 'XCBuildConfiguration', name='Debug', buildSettings=settings)
configs = add(8, 'XCConfigurationList', buildConfigurations=[config], defaultConfigurationName='Debug')
target = add(9, 'PBXNativeTarget', name='Probe', productName='Probe', productReference=product,
    productType='com.apple.product-type.application', buildConfigurationList=configs, buildPhases=[sources], buildRules=[], dependencies=[])
root_id = add(10, 'PBXProject', buildConfigurationList=configs, compatibilityVersion='Xcode 14.0',
    mainGroup=group, productRefGroup=products, projectDirPath='', targets=[target],
    attributes={'TargetAttributes': {target: {'DevelopmentTeam': team, 'ProvisioningStyle': 'Automatic',
        'SystemCapabilities': {'com.apple.Keychain': {'enabled': '1'}}}}})
(project / 'project.pbxproj').write_bytes(plistlib.dumps(dict(archiveVersion='1', objectVersion='56', classes={}, objects=objects, rootObject=root_id)))
(root / 'main.swift').write_text('print("fatfish provisioning fixture")\n')
(root / 'Probe.entitlements').write_bytes(plistlib.dumps({'keychain-access-groups': ['$(AppIdentifierPrefix)' + bundle]}))
PY
xcodebuild -project "$root/Probe.xcodeproj" -scheme Probe \
  -configuration Debug -destination "platform=macOS,arch=$(uname -m)" \
  -allowProvisioningUpdates -derivedDataPath "$root/build" build
printf '%s\n' "Profile: $root/build/Build/Products/Debug/Probe.app/Contents/embedded.provisionprofile"
