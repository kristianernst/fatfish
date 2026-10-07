#!/bin/sh
# Separate, non-release SQLCipher build for encrypted Rust tests and sqlite_dbpage.
set -eu
cd "$(dirname "$0")/.."

out=$(pwd)/target/sqlcipher-test
manifest=$out/manifest.json
mkdir -p "$out"

if python3 - "$manifest" <<'PY'
import hashlib, json, os, pathlib, platform, subprocess, sys
try:
    manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
    pin = json.loads(pathlib.Path('native/sqlcipher-build.json').read_text())
    recipe = hashlib.sha256(pathlib.Path('scripts/build-sqlcipher-test.sh').read_bytes()).hexdigest()
    artifact = pathlib.Path(manifest['artifact']['path'])
    host = {'Darwin': 'macos', 'Linux': 'linux'}[platform.system()] + '/' + {'arm64': 'aarch64'}.get(platform.machine(), platform.machine())
    valid = (manifest['kind'] == 'sqlcipher_test_fixture' and manifest['release_approved'] is False
             and manifest['platform'] == host and manifest['recipe_sha256'] == recipe
             and (platform.system() != 'Darwin' or manifest.get('os_build') == subprocess.check_output(['sw_vers', '-buildVersion'], text=True).strip())
             and manifest['source'] == {key: pin[key] for key in ('candidate_version', 'commit', 'tarball_sha256', 'sqlite_source_id')}
             and manifest['artifact']['sha256'] == hashlib.sha256(artifact.read_bytes()).hexdigest()
             and os.access(artifact.with_name('sqlite3'), os.X_OK))  # shell used by journal_contract
    sys.exit(0 if valid else 1)
except (OSError, ValueError, KeyError):
    sys.exit(1)
PY
then
  printf '%s\n' "Verified cached SQLCipher test artifact: $manifest"
  exit 0
fi

pin() {
  python3 -c 'import json,sys; print(json.load(open("native/sqlcipher-build.json"))[sys.argv[1]])' "$1"
}
version=$(pin candidate_version)
url=$(pin tarball_url)
expected=$(pin tarball_sha256)
case "$(uname -s)" in
  Darwin)
    crypto=-DSQLCIPHER_CRYPTO_CC
    ldflags="-framework Security -framework CoreFoundation"
    library=libsqlite3.dylib
    ;;
  Linux)
    crypto=-DSQLCIPHER_CRYPTO_OPENSSL
    ldflags=-l:libcrypto.a
    # A static libcrypto.a can need its own deps (e.g. -lz -lzstd); without pkg-config, keep the flags above.
    for flag in $(pkg-config --static --libs-only-l libcrypto 2>/dev/null); do
      [ "$flag" = -lcrypto ] || ldflags="$ldflags $flag"
    done
    library=libsqlite3.so
    ;;
  *) echo "BLOCKED: unsupported SQLCipher test host" >&2; exit 2 ;;
esac
tarball=$out/sqlcipher-$version.tar.gz
source=$out/sqlcipher-$version
[ -f "$tarball" ] || curl -fsSL --retry 3 -o "$tarball" "$url"
actual=$(shasum -a 256 "$tarball" | cut -d ' ' -f 1)
[ "$actual" = "$expected" ] || {
  echo "BLOCKED: SQLCipher test source checksum mismatch" >&2
  exit 2
}
rm -rf "$source"
tar xzf "$tarball" -C "$out"
(
  cd "$source"
  ./configure --with-tempstore=always --fts5 --disable-load-extension \
    --disable-static --disable-tcl \
    CFLAGS="-O2 $crypto -DSQLITE_ENABLE_DBPAGE_VTAB -DSQLITE_HAS_CODEC -DSQLITE_EXTRA_INIT=sqlcipher_extra_init -DSQLITE_EXTRA_SHUTDOWN=sqlcipher_extra_shutdown" \
    LDFLAGS="$ldflags" > configure.log
  make -j"$(getconf _NPROCESSORS_ONLN)" > build.log
)

# Inspection opens memory only and remains ineligible under the production pin.
status=0
cargo run --quiet --locked -- sqlcipher-inspect "$source/$library" > "$out/inspection.json" || status=$?
[ "$status" = 0 ] || [ "$status" = 2 ] || exit "$status"
python3 - "$out" "$source/$library" <<'PY'
import hashlib, json, pathlib, platform, subprocess, sys
out, artifact = map(pathlib.Path, sys.argv[1:])
pin = json.loads(pathlib.Path('native/sqlcipher-build.json').read_text())
reports = [json.loads(line) for line in (out / 'inspection.json').read_text().splitlines()]
report = next((item for item in reports if item.get('kind') == 'runtime_manifest'), None)
if report is None:
    sys.exit('BLOCKED: SQLCipher test inspection did not return a manifest')
required = pin['required_compile_options'] + ['ENABLE_DBPAGE_VTAB']
provider = {'Darwin': 'commoncrypto', 'Linux': 'openssl'}[platform.system()]
valid = (report['encryption_present'] and report['disk_database_opened'] is False
         and report['sqlite_source_id'] == pin['sqlite_source_id']
         and report['cipher_version'].split()[0] == pin['candidate_version']
         and report['crypto_provider'] == provider and report['crypto_provider_version']
         and set(required) <= set(report['compile_options']))
if not valid:
    sys.exit('BLOCKED: SQLCipher test build identity mismatch')
digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
if digest != report['artifact_sha256']:
    sys.exit('BLOCKED: SQLCipher test artifact changed during inspection')
manifest = {
    'kind': 'sqlcipher_test_fixture', 'release_approved': False,
    'source': {key: pin[key] for key in ('candidate_version', 'commit', 'tarball_sha256', 'sqlite_source_id')},
    'platform': report['platform'], 'required_compile_options': required,
    'recipe_sha256': hashlib.sha256(pathlib.Path('scripts/build-sqlcipher-test.sh').read_bytes()).hexdigest(),
    'artifact': {'path': str(artifact), 'sha256': digest, 'crypto_provider': provider,
                 'crypto_provider_version': report['crypto_provider_version']},
    'compiler': subprocess.check_output(['cc', '--version'], text=True).splitlines()[0],
    'os_release': platform.release(),
    'os_build': subprocess.check_output(['sw_vers', '-buildVersion'], text=True).strip() if platform.system() == 'Darwin' else platform.version(),
}
(out / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
print('Verified SQLCipher test artifact SHA-256: ' + digest)
print('Test-only manifest: ' + str(out / 'manifest.json'))
PY
