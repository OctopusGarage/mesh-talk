#!/usr/bin/env bash
# Own manual installer collection, checksum roles and signed application ZIPs.
set -euo pipefail

verify_macos_app() {
  local app="${1:?missing macOS application}" config identifier
  config="$(dirname "${BASH_SOURCE[0]}")/../../src-tauri/tauri.conf.json"
  identifier=$(node -p 'require(require("node:path").resolve(process.argv[1])).identifier' "$config")
  [[ "$identifier" =~ ^[A-Za-z0-9.-]+$ ]] || return 1
  /usr/bin/codesign --verify --deep --strict --all-architectures \
    -R "=identifier \"$identifier\" and info[CFBundleIdentifier] = \"$identifier\"" "$app"
  python3 -B "$(dirname "$config")/macos/default-icons/package.py" verify "$app" "$identifier"
}

verify_macos_updater() (
  local staging
  staging=$(mktemp -d)
  trap 'rm -rf -- "$staging"' EXIT
  /usr/bin/tar -xzf "${1:?missing updater payload}" -C "$staging"
  verify_macos_app "$staging/mesh-talk.app"
)

create_dmg() (
  local bundle="target/${TARGET:?missing target}/release/bundle" arch staging
  case "$TARGET" in
    aarch64-apple-darwin) arch=aarch64 ;;
    x86_64-apple-darwin) arch=x64 ;;
    *) echo "Expected a macOS target" >&2; return 1 ;;
  esac
  verify_macos_app "$bundle/macos/mesh-talk.app"
  mkdir -p "$bundle/dmg"
  staging=$(mktemp -d)
  trap 'rm -rf -- "$staging"' EXIT
  local assets
  assets=$(dirname "${BASH_SOURCE[0]}")
  python3 -m pip install --disable-pip-version-check --no-deps --only-binary=:all: \
    --require-hashes --target "$staging/tools" -r "$assets/dmg-requirements.txt"
  mkdir "$staging/root" "$staging/mount"
  ditto "$bundle/macos/mesh-talk.app" "$staging/root/mesh-talk.app"
  ln -s /Applications "$staging/root/Applications"
  rsvg-convert -o "$staging/bg.png" "$assets/dmg-background.svg"
  rsvg-convert -z 2 -o "$staging/bg@2x.png" "$assets/dmg-background.svg"
  tiffutil -cathidpicheck "$staging/bg.png" "$staging/bg@2x.png" -out "$staging/root/.background.tiff"

  # Finder aliases need the final volume and file IDs, not those of the staging directory.
  hdiutil create -format UDRW -fs HFS+ -volname "Mesh Talk" -srcfolder "$staging/root" "$staging/layout.dmg"
  hdiutil attach "$staging/layout.dmg" -nobrowse -noautoopen -mountpoint "$staging/mount"
  trap 'hdiutil detach "$staging/mount" && rm -rf -- "$staging"' EXIT
  PYTHONPATH="$staging/tools" python3 -B "$assets/dmg-layout.py" "$staging/mount"
  hdiutil detach "$staging/mount"
  trap 'rm -rf -- "$staging"' EXIT
  hdiutil convert "$staging/layout.dmg" -format UDRO -o "$bundle/dmg/mesh-talk_${VERSION:?missing version}_$arch.dmg" -ov
)

collect_dmg() (
  local source="$1" output="$2" format staging original_size compressed_size
  case "$TARGET" in
    aarch64-apple-darwin) format=ULMO ;;
    # ULMO cannot be opened by the oldest supported Intel systems.
    # UDBZ preserves that compatibility within the manual download budget.
    x86_64-apple-darwin) format=UDBZ ;;
    *) echo "Expected a macOS target" >&2; return 1 ;;
  esac
  staging=$(mktemp -d release/.dmg.XXXXXX)
  trap 'rm -rf -- "$staging"' EXIT
  hdiutil convert "$source" -format "$format" -o "$staging/installer.dmg"
  hdiutil verify "$staging/installer.dmg"
  original_size=$(wc -c < "$source")
  compressed_size=$(wc -c < "$staging/installer.dmg")
  local selected="$source"
  if (( compressed_size < original_size )); then selected="$staging/installer.dmg"; fi
  mkdir "$staging/mount"
  hdiutil attach "$selected" -readonly -nobrowse -mountpoint "$staging/mount"
  trap 'hdiutil detach "$staging/mount" && rm -rf -- "$staging"' EXIT
  if [[ ! -s "$staging/mount/.DS_Store" || ! -s "$staging/mount/.background.tiff" ||
        "$(readlink "$staging/mount/Applications")" != /Applications ]]; then
    echo "Incomplete Finder installer layout" >&2
    return 1
  fi
  verify_macos_app "$staging/mount/mesh-talk.app"
  hdiutil detach "$staging/mount"
  trap 'rm -rf -- "$staging"' EXIT
  if (( compressed_size < original_size )); then
    mv "$staging/installer.dmg" "$output"
    echo "$format DMG compressed from $original_size to $compressed_size bytes."
  else
    cp "$source" "$output"
  fi
)

collect() {
  : "${ARTIFACT_TAG:?release tag required}"
  : "${TARGET:?Rust target required}"
  local bundle="target/$TARGET/release/bundle"
  local -a installers=()
  shopt -s nullglob
  select_installer() {
    local format="$1"
    shift
    if (( $# != 1 )) || [[ ! -f "$1" || ! -s "$1" || -L "$1" ]]; then
      echo "Expected one nonempty regular $format installer under $bundle" >&2
      return 1
    fi
    installers+=("$1")
  }
  case "$TARGET" in
    x86_64-apple-darwin | aarch64-apple-darwin)
      select_installer DMG "$bundle"/dmg/*.dmg ;;
    x86_64-pc-windows-msvc | aarch64-pc-windows-msvc)
      select_installer NSIS "$bundle"/nsis/*.exe
      select_installer MSI "$bundle"/msi/*.msi ;;
    *-linux-gnu | *-linux-musl)
      select_installer AppImage "$bundle"/appimage/*.AppImage
      select_installer DEB "$bundle"/deb/*.deb
      select_installer RPM "$bundle"/rpm/*.rpm ;;
    *) echo "Unsupported target: $TARGET" >&2; return 1 ;;
  esac
  mkdir -p release
  TAG="$ARTIFACT_TAG"

  for file in "${installers[@]}"; do
    BASENAME=$(basename "$file")
    NEWNAME=$(echo "$BASENAME" | sed -E "s/_[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.-]+)?/_${TAG}/")
    case "$TARGET" in
      aarch64-apple-darwin | x86_64-apple-darwin)
        collect_dmg "$file" "release/$NEWNAME"
        ;;
      *) cp "$file" "release/$NEWNAME" ;;
    esac
  done

  ls -lh release || true
}

checksums() {
  cd release
  shopt -s nullglob dotglob
  files=()
  updater_files=()
  for file in ./*; do
    if [[ -f "$file" && ! -L "$file" && "$file" != './SHA256SUMS' && "$file" != './UPDATER_SHA256SUMS' ]]; then
      case "$file" in
        ./mesh-talk-update_* | ./mesh-talk-update-raw_* | ./mesh-talk-patch_*) updater_files+=("$file") ;;
        *) files+=("$file") ;;
      esac
    fi
  done
  test "${#files[@]}" -gt 0

  write_checksums() {
    local manifest_name="$1"
    shift
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$@" > "$manifest_name"
      test -s "$manifest_name"
      sha256sum -c "$manifest_name"
    else
      shasum -a 256 "$@" > "$manifest_name"
      test -s "$manifest_name"
      shasum -a 256 -c "$manifest_name"
    fi
  }
  write_checksums SHA256SUMS "${files[@]}"
  if [[ "${#updater_files[@]}" -gt 0 ]]; then
    write_checksums UPDATER_SHA256SUMS "${updater_files[@]}"
  else
    rm -f UPDATER_SHA256SUMS
  fi

  echo "SHA256SUMS created:"
  cat SHA256SUMS

}

package() {
  : "${TARGET:?Rust target required}"
  : "${ARTIFACT_TAG:?release tag required}"
  TAG="$ARTIFACT_TAG"
  mkdir -p release_zips

  OS_NAME=""
  ARCH=""

  case "$TARGET" in
    x86_64-apple-darwin)
      OS_NAME="macos"
      ARCH="x86_64"
      ;;
    aarch64-apple-darwin)
      OS_NAME="macos"
      ARCH="arm64"
      ;;
    x86_64-pc-windows-msvc)
      OS_NAME="windows"
      ARCH="x86_64"
      ;;
    aarch64-pc-windows-msvc)
      OS_NAME="windows"
      ARCH="arm64"
      ;;
    *-linux-gnu | *-linux-musl)
      OS_NAME="linux"
      ARCH="${TARGET%%-*}"
      ;;
    *)
      echo "Unsupported target: $TARGET"
      exit 1
      ;;
  esac

  ZIP_NAME="release_zips/mesh-talk_${TAG}_${OS_NAME}_${ARCH}.zip"

  # Updaters share .exe/.AppImage suffixes with native installers.
  # Select by role before format so those bytes cannot enter the ZIP.
  installer_files=()
  for file in release/*; do
    [[ -f "$file" && ! -L "$file" ]] || continue
    case "$file" in
      release/mesh-talk-update_* | release/mesh-talk-update-raw_* | release/mesh-talk-patch_*) continue ;;
    esac
    case "$OS_NAME:$file" in
      macos:*.dmg | windows:*.exe | windows:*.msi | linux:*.AppImage | linux:*.deb | linux:*.rpm)
        installer_files+=("$file") ;;
    esac
  done
  test "${#installer_files[@]}" -gt 0
  # zip updates existing archives; start fresh to remove obsolete roles.
  rm -f "$ZIP_NAME"
  zip "$ZIP_NAME" "${installer_files[@]}" release/SHA256SUMS

  # UPDATER_SHA256SUMS inside the signed ZIP binds standalone updater roles.
  # Keep their payloads out of the manual installer download.
  shopt -s nullglob
  updater_files=(release/mesh-talk-update_* release/mesh-talk-update-raw_* release/mesh-talk-patch_*)
  if [[ "${#updater_files[@]}" -gt 0 ]]; then
    zip "$ZIP_NAME" release/UPDATER_SHA256SUMS
    cp "${updater_files[@]}" release_zips/
  fi

  BUNDLE_FILE="${ZIP_NAME}.bundle"
  node scripts/release/sign-blob.mjs "$ZIP_NAME" "$BUNDLE_FILE"

  # The signed ZIP's SHA256SUMS binds the same installer bytes. Publish
  # individually so Linux users need only download their chosen format.
  if [[ "$OS_NAME" == linux ]]; then
    for file in "${installer_files[@]}"; do
      if [[ "$file" == *.AppImage && -f "release/mesh-talk-update_${TAG}_${OS_NAME}_${ARCH}.AppImage" ]]; then
        rm -f "release_zips/mesh-talk-installer_${TAG}_${OS_NAME}_${ARCH}.AppImage"
        continue
      fi
      cp "$file" "release_zips/mesh-talk-installer_${TAG}_${OS_NAME}_${ARCH}.${file##*.}"
    done
  fi

  echo "✅ Bundle signature generated: $BUNDLE_FILE"
  ls -lh release_zips
}

report_sizes() {
  shopt -s nullglob
  local file bytes
  local archives=(release_zips/*.zip)
  test "${#archives[@]}" -gt 0
  printf '### Release download sizes\n\n| Artifact | Bytes |\n| --- | ---: |\n'
  for file in "${archives[@]}" release_zips/mesh-talk-installer_* release_zips/mesh-talk-update_*; do
    case "$file" in *.sig|*.json) continue ;; esac
    [[ -f "$file" && ! -L "$file" ]] || continue
    bytes=$(wc -c < "$file")
    printf '| %s | %d |\n' "${file##*/}" "$bytes"
  done
}

case "${1:-}" in
  create-dmg) create_dmg ;;
  verify-macos-app) verify_macos_app "${2:-}" ;;
  verify-macos-updater) verify_macos_updater "${2:-}" ;;
  collect|checksums|package|report_sizes) "$1" ;;
  *) echo "Usage: package-app.sh create-dmg|collect|checksums|package|report_sizes" >&2; exit 1 ;;
esac
