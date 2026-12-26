#!/usr/bin/env bash
# Repackage a stock Noble amd64 candidate using the matching prepared sysroot.
set -euo pipefail
if [[ $# != 3 ]]; then echo "usage: $0 STOCK.deb SYSROOT OUTPUT.deb" >&2; exit 2; fi
base=$(realpath "$1")
sysroot=$(realpath "$2")
output=$(realpath -m "$3")
[[ $(dpkg-deb -f "$base" Package) == mesh-talk &&
   $(dpkg-deb -f "$base" Architecture) == amd64 &&
   $(dpkg --print-architecture) == amd64 && ! -e "$output" ]]
grep -qx 'VERSION_CODENAME=noble' "$sysroot/etc/os-release"
prefix=/opt/mesh-talk-webrtc-2.52.6
src="$sysroot$prefix"
root=$(mktemp -d)
artifact=$(mktemp --tmpdir="$(dirname "$output")" .mesh-talk-XXXXXX)
trap 'rm -rf -- "$root"; rm -f -- "$artifact"' EXIT
dpkg-deb --raw-extract "$base" "$root"
dest="$root$prefix"
mkdir -p "$dest/lib" "$dest/libexec"
for family in libwebkit2gtk-4.1 libjavascriptcoregtk-4.1; do
  test -L "$src/lib/$family.so.0"
  cp -a "$src/lib/$family.so.0"* "$dest/lib/"
done
test -x "$src/libexec/webkit2gtk-4.1/WebKitWebProcess"
cp -a "$src/libexec/webkit2gtk-4.1" "$dest/libexec/"
if test -d "$src/lib/webkit2gtk-4.1"; then cp -a "$src/lib/webkit2gtk-4.1" "$dest/lib/"; fi
if test -d "$src/share"; then
  mkdir -p "$dest/share"
  for dir in locale webkitgtk-4.1 webkit2gtk-4.1 glib-2.0; do
    if test -d "$src/share/$dir"; then cp -a "$src/share/$dir" "$dest/share/"; fi
  done
fi
install -Dm644 "$sysroot/build-src/webkit2gtk-2.52.6/debian/copyright" "$root/usr/share/doc/mesh-talk/webkit-copyright"
gst=/opt/mesh-gst-1.26.11
gstsrc="$sysroot$gst"
install -d "$root$gst/lib/gstreamer-1.0" "$root$gst/libexec/gstreamer-1.0"
cp -a "$gstsrc"/lib/*.so.0* "$root$gst/lib/"
cp -a "$gstsrc"/lib/gstreamer-1.0/*.so "$root$gst/lib/gstreamer-1.0/"
install -m755 "$gstsrc/libexec/gstreamer-1.0/gst-plugin-scanner" "$root$gst/libexec/gstreamer-1.0/"
triplet=$(dpkg-architecture -qDEB_HOST_MULTIARCH)
for package in gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-gl gstreamer1.0-nice gstreamer1.0-pipewire; do
  paths=$(dpkg-query --admindir="$sysroot/var/lib/dpkg" -L "$package")
  while IFS= read -r plugin; do
    if [[ "$plugin" == /usr/lib/"$triplet"/gstreamer-1.0/*.so && ! -e "$root$gst/lib/gstreamer-1.0/${plugin##*/}" ]]; then
      ln -s "$plugin" "$root$gst/lib/gstreamer-1.0/${plugin##*/}"
    fi
  done <<< "$paths"
done
test -L "$root$gst/lib/gstreamer-1.0/libgstpipewire.so"
for project in gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad; do
  install -Dm644 "$sysroot/build-src/gst-rtc/$project-1.26.11/COPYING" "$root/usr/share/doc/mesh-talk/$project-COPYING"
done
python3 - "$root" "$prefix" <<'PY'
from pathlib import Path
import hashlib
import subprocess
import sys

root = Path(sys.argv[1])
prefix = sys.argv[2]
dest = root / prefix.lstrip("/")
app = root / "usr/bin/mesh-talk"
gst = "/opt/mesh-gst-1.26.11"
plugin_hosts = {"gst-plugin-scanner", "WebKitWebProcess", "WebKitGPUProcess"}
for f in [app, *dest.rglob("*"), *(root / gst.lstrip("/")).rglob("*")]:
    if not f.is_file() or f.is_symlink():
        continue
    with f.open("rb") as stream:
        if stream.read(4) != b"\x7fELF":
            continue
    rpath = subprocess.check_output(
        ["patchelf", "--print-rpath", str(f)], text=True
    ).strip()
    search = [
        prefix + "/lib",
        gst + "/lib",
        *(p for p in rpath.split(":") if p and p.startswith("$ORIGIN")),
    ]
    # Distribution plugins load transitive GStreamer dependencies during both
    # discovery and playback. Keep the private ABI first in each plugin host.
    flags = ["--force-rpath"] if f.name in plugin_hosts else []
    subprocess.run(
        ["patchelf", *flags, "--set-rpath", ":".join(dict.fromkeys(search)), str(f)],
        check=True,
    )
control = root / "DEBIAN/control"
size = sum(
    (f.lstat().st_size + 1023) // 1024
    for f in root.rglob("*")
    if root / "DEBIAN" not in f.parents
)
lines = control.read_text().splitlines()
assert sum(x.startswith("Depends:") for x in lines) == 1
lines = [x + ", libjxl0.7, libavif16, gstreamer1.0-pipewire" if x.startswith("Depends:") else x for x in lines]
control.write_text(
    "\n".join(
        [x for x in lines if not x.startswith("Installed-Size:")]
        + [f"Installed-Size: {size}"]
    )
    + "\n"
)
md5 = root / "DEBIAN/md5sums"
if md5.exists():
    with md5.open("w") as out:
        for f in sorted(root.rglob("*")):
            if f.is_symlink() or not f.is_file() or root / "DEBIAN" in f.parents:
                continue
            with f.open("rb") as stream:
                out.write(
                    hashlib.file_digest(stream, "md5").hexdigest()
                    + "  "
                    + str(f.relative_to(root))
                    + "\n"
                )
PY
dpkg-deb -Zxz -z6 --threads-max=2 --root-owner-group --build "$root" "$artifact"
chmod 644 "$artifact"
ln -- "$artifact" "$output"
sha256sum "$output"
