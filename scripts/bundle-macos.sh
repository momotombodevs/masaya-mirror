#!/bin/sh
# Builds target/bundle/Masaya.app: the masaya-nsh binary, Info.plist, the icon made from
# build/icon.png, scrcpy-server, LICENSE and THIRD-PARTY-NOTICES.md. Signs it with the hardened
# runtime and build/Masaya.entitlements, with a Developer ID identity or ad hoc without one.
#
#   scripts/bundle-macos.sh [--release | --debug] [--no-build] [--sign "Developer ID Application: …"] [--notarize] [--dmg]
#
#   --release    the default: cargo's release profile.
#   --debug      the debug profile, for a quicker local build.
#   --no-build   uses the binary and the jar already there (CI builds before the secrets load).
#   --sign ID    signs with this identity (from `security find-identity -v -p codesigning`). With
#                APPLE_TEAM_ID set, the signature's team must be that one.
#   --dmg        also makes target/bundle/Masaya-<version>-arm64.dmg: the app and a link to
#                /Applications, signed with ID when given.
#   --notarize   needs --sign. Notarizes and staples the app, and the DMG with --dmg, and checks
#                that Gatekeeper accepts them. Credentials: NOTARY_PROFILE (a `xcrun notarytool
#                store-credentials` profile, in NOTARY_KEYCHAIN if not the default keychain), or
#                APPLE_ID, APPLE_TEAM_ID and APPLE_APP_PASSWORD (an app-specific password).
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-${ROOT}/target}"
BUNDLE_DIR="${TARGET_DIR}/bundle"
APP="${BUNDLE_DIR}/Masaya.app"
ENTITLEMENTS="${ROOT}/build/Masaya.entitlements"

usage() {
  sed -n '2,/^set -eu$/s/^# \{0,1\}//p' "$0" >&2
  exit "${1:-2}"
}

fail() {
  echo "bundle-macos: $*" >&2
  exit 1
}

profile=release
identity=""
notarize=false
dmg=false
build=true
while [ "$#" -gt 0 ]; do
  case "$1" in
    --release) profile=release ;;
    --debug) profile=debug ;;
    --no-build) build=false ;;
    --sign)
      [ "$#" -ge 2 ] && [ -n "$2" ] || usage
      identity="$2"
      shift
      ;;
    --notarize) notarize=true ;;
    --dmg) dmg=true ;;
    -h | --help) usage 0 ;;
    *) usage ;;
  esac
  shift
done

[ "$(uname -s)" = Darwin ] || fail "Masaya.app is built on macOS."
if [ "$notarize" = true ]; then
  [ -n "$identity" ] || fail "--notarize needs --sign: Apple does not notarize ad-hoc signatures."
  if [ -z "${NOTARY_PROFILE:-}" ]; then
    [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_PASSWORD:-}" ] ||
      fail "--notarize needs NOTARY_PROFILE, or APPLE_ID, APPLE_TEAM_ID and APPLE_APP_PASSWORD."
  fi
fi

version="$(sh "${ROOT}/scripts/workspace-version.sh" "${ROOT}/Cargo.toml")"
[ -n "$version" ] || fail "could not read [workspace.package] version from Cargo.toml."
# CFBundleShortVersionString and CFBundleVersion take only numbers and dots: 0.5.0-beta.1 → 0.5.0.
bundle_version="${version%%-*}"
copyright="$(sed -n 's/^Copyright (c) //p' "${ROOT}/LICENSE" | head -n 1)"
[ -n "$copyright" ] || fail "could not read the copyright line from LICENSE."

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [ "$build" = true ]; then
  sh "${ROOT}/scripts/setup-scrcpy.sh"
  if [ "$profile" = release ]; then
    cargo build --release --locked -p masaya-nsh --manifest-path "${ROOT}/Cargo.toml"
  else
    cargo build --locked -p masaya-nsh --manifest-path "${ROOT}/Cargo.toml"
  fi
fi
[ -x "${TARGET_DIR}/${profile}/masaya-nsh" ] || fail "no ${TARGET_DIR}/${profile}/masaya-nsh: build it first."
[ -f "${ROOT}/resources/scrcpy-server/scrcpy-server.jar" ] || fail "no scrcpy-server.jar: run scripts/setup-scrcpy.sh."

echo "Bundling ${APP} (${version}, ${profile})..."
rm -rf "$APP"
mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources/scrcpy-server" "${APP}/Contents/Resources/es.lproj"
cp "${TARGET_DIR}/${profile}/masaya-nsh" "${APP}/Contents/MacOS/masaya-nsh"
cp "${ROOT}/resources/scrcpy-server/scrcpy-server.jar" "${APP}/Contents/Resources/scrcpy-server/"
cp "${ROOT}/LICENSE" "${ROOT}/THIRD-PARTY-NOTICES.md" "${APP}/Contents/Resources/"

iconset="${work}/Masaya.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "${ROOT}/build/icon.png" --out "${iconset}/icon_${size}x${size}.png" > /dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "${ROOT}/build/icon.png" --out "${iconset}/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil --convert icns --output "${APP}/Contents/Resources/Masaya.icns" "$iconset"

# adb, which Masaya starts, finds and connects to phones on the Wi-Fi network: macOS asks the
# user before allowing that, with this text.
LOCAL_NETWORK_EN="Masaya finds and connects to your Android phones on this network to mirror them over Wi-Fi."
LOCAL_NETWORK_ES="Masaya busca y se conecta a tus teléfonos Android en esta red para verlos por Wi-Fi."

cat > "${APP}/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleLocalizations</key>
  <array>
    <string>en</string>
    <string>es</string>
  </array>
  <key>CFBundleDisplayName</key>
  <string>Masaya</string>
  <key>CFBundleExecutable</key>
  <string>masaya-nsh</string>
  <key>CFBundleIconFile</key>
  <string>Masaya</string>
  <key>CFBundleIdentifier</key>
  <string>dev.momotombo.app.masayamirror</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Masaya</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${bundle_version}</string>
  <key>CFBundleVersion</key>
  <string>${bundle_version}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key>
  <string>14.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSHumanReadableCopyright</key>
  <string>Copyright © ${copyright}. MIT License.</string>
  <key>NSLocalNetworkUsageDescription</key>
  <string>${LOCAL_NETWORK_EN}</string>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
EOF
plutil -lint "${APP}/Contents/Info.plist"
printf '"NSLocalNetworkUsageDescription" = "%s";\n' "$LOCAL_NETWORK_ES" > "${APP}/Contents/Resources/es.lproj/InfoPlist.strings"
plutil -lint "${APP}/Contents/Resources/es.lproj/InfoPlist.strings"

if [ -n "$identity" ]; then
  codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" --sign "$identity" "$APP"
else
  echo "No --sign identity: signing ad hoc. Gatekeeper will block this app on other Macs."
  codesign --force --options runtime --entitlements "$ENTITLEMENTS" --sign - "$APP"
fi
codesign --verify --deep --strict --verbose=2 "$APP"

# A keychain can hold more than one Developer ID: the signature must be the expected team's.
check_team() {
  [ -n "$identity" ] && [ -n "${APPLE_TEAM_ID:-}" ] || return 0
  team="$(codesign --display --verbose=2 "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
  [ "$team" = "$APPLE_TEAM_ID" ] || fail "$1 is signed by team '${team}', not APPLE_TEAM_ID '${APPLE_TEAM_ID}'."
}
check_team "$APP"

notarytool() {
  if [ -n "${NOTARY_PROFILE:-}" ] && [ -n "${NOTARY_KEYCHAIN:-}" ]; then
    xcrun notarytool "$@" --keychain-profile "$NOTARY_PROFILE" --keychain "$NOTARY_KEYCHAIN"
  elif [ -n "${NOTARY_PROFILE:-}" ]; then
    xcrun notarytool "$@" --keychain-profile "$NOTARY_PROFILE"
  else
    xcrun notarytool "$@" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD"
  fi
}

# Submits $1 and waits; fails with Apple's log unless the result is Accepted.
notarize() {
  result="${work}/notary.json"
  notarytool submit "$1" --wait --output-format json > "$result"
  status="$(plutil -extract status raw -o - "$result")"
  id="$(plutil -extract id raw -o - "$result")"
  echo "Notarization of $(basename "$1"): ${status} (${id})"
  if [ "$status" != Accepted ]; then
    notarytool log "$id" >&2 || true
    fail "notarization of $1 was ${status}."
  fi
}

if [ "$notarize" = true ]; then
  ditto -c -k --keepParent "$APP" "${work}/Masaya.zip"
  notarize "${work}/Masaya.zip"
  xcrun stapler staple "$APP"
  xcrun stapler validate "$APP"
  spctl --assess --type execute --verbose=2 "$APP"
fi

if [ "$dmg" = true ]; then
  DMG="${BUNDLE_DIR}/Masaya-${version}-arm64.dmg"
  staging="${work}/dmg"
  mkdir "$staging"
  ditto "$APP" "${staging}/Masaya.app"
  ln -s /Applications "${staging}/Applications"
  rm -f "$DMG"
  hdiutil create -volname Masaya -srcfolder "$staging" -fs HFS+ -format UDZO -ov "$DMG"
  if [ -n "$identity" ]; then
    codesign --force --timestamp --sign "$identity" "$DMG"
    check_team "$DMG"
  fi
  hdiutil verify "$DMG"
  if [ "$notarize" = true ]; then
    notarize "$DMG"
    xcrun stapler staple "$DMG"
    xcrun stapler validate "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
  fi
  echo "DMG ready at ${DMG}"
fi

echo "App ready at ${APP}"
