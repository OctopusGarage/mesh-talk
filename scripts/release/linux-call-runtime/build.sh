#!/usr/bin/env bash
# Run inside a disposable Noble amd64 build root with authenticated deb-src.
set -euo pipefail
[[ $(dpkg --print-architecture) == amd64 ]]
grep -qx 'VERSION_CODENAME=noble' /etc/os-release
recipe=$(dirname "$(realpath "$0")")
jobs=${JOBS:-3}
mkdir -p /build-src/gst-rtc
cd /build-src
apt-get build-dep -y webkit2gtk
apt-get install --no-install-recommends -y clang-18 lld-18 ninja-build curl meson python3-venv \
  flex bison libgstreamer-plugins-bad1.0-dev libnice-dev libsrtp2-dev libopus-dev \
  libvpx-dev libpulse-dev liborc-0.4-dev libssl-dev gstreamer1.0-nice gstreamer1.0-pipewire \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-gl
apt-get source --download-only webkit2gtk=2.52.6-0ubuntu0.24.04.2
echo '056d410816485cd285bb88922f44bb66c58215d4e7548637eb2d6f1a6fa6c44c  webkit2gtk_2.52.6-0ubuntu0.24.04.2.dsc' | sha256sum -c
dpkg-source -x webkit2gtk_2.52.6-0ubuntu0.24.04.2.dsc webkit2gtk-2.52.6
patch --batch --fuzz=0 -d webkit2gtk-2.52.6 -p1 < "$recipe/remote-offer-msid.patch"
patch --batch --fuzz=0 -d webkit2gtk-2.52.6 -p1 < "$recipe/portal-raw-video.patch"
cmake -S webkit2gtk-2.52.6 -B gtk-build -G Ninja -DPORT=GTK -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX=/opt/mesh-talk-webrtc-2.52.6 -DCMAKE_INSTALL_LIBDIR=lib \
  -DCMAKE_INSTALL_LIBEXECDIR=libexec -DCMAKE_C_COMPILER=clang-18 -DCMAKE_CXX_COMPILER=clang++-18 \
  -DCMAKE_C_FLAGS_RELEASE='-O1 -DNDEBUG -g0' -DCMAKE_CXX_FLAGS_RELEASE='-O1 -DNDEBUG -g0' \
  -DCMAKE_EXE_LINKER_FLAGS=-fuse-ld=lld -DCMAKE_SHARED_LINKER_FLAGS=-fuse-ld=lld \
  -DUSE_GTK4=OFF -DENABLE_BUBBLEWRAP_SANDBOX=ON -DENABLE_WEB_RTC=ON -DENABLE_MEDIA_STREAM=ON \
  -DUSE_GSTREAMER_WEBRTC=ON -DUSE_LIBRICE=OFF -DUSE_LIBBACKTRACE=OFF -DENABLE_MINIBROWSER=OFF \
  -DENABLE_DOCUMENTATION=OFF -DENABLE_INTROSPECTION=OFF -DENABLE_API_TESTS=OFF -DENABLE_WEBDRIVER=OFF
cmake --build gtk-build --parallel "$jobs"
cmake --install gtk-build --strip
cd /build-src/gst-rtc
python3 -m venv meson-tools
echo 'meson==1.7.2 --hash=sha256:82c6818dc81743c96de3a458f06175776ebfde4081195ea31ea6971838f25e38' > meson-requirements.txt
meson-tools/bin/pip install --only-binary=:all: --require-hashes -r meson-requirements.txt
prefix=/opt/mesh-gst-1.26.11
export PATH="$PWD/meson-tools/bin:$prefix/bin:$PATH" PKG_CONFIG_PATH="$prefix/lib/pkgconfig" LD_LIBRARY_PATH="$prefix/lib"
while read -r digest archive; do
  module=${archive%-1.26.11.tar.xz}
  curl --fail --location --retry 3 "https://gstreamer.freedesktop.org/src/$module/$archive" -o "$archive"
  echo "$digest  $archive" | sha256sum -c
  tar xf "$archive"
  (
    cd "${archive%.tar.xz}"
    if [[ $module == gstreamer ]]; then patch --batch --fuzz=0 -p1 < "$recipe/private-registry.patch"; fi
    flags=(-Dtests=disabled -Dexamples=disabled -Ddoc=disabled)
    case "$module" in
      gstreamer) flags+=(-Dintrospection=disabled -Dcheck=enabled -Dgst_debug=true) ;;
      gst-plugins-base) flags+=(-Dintrospection=disabled) ;;
      gst-plugins-bad) flags+=(-Dauto_features=disabled -Dwebrtc=enabled -Ddtls=enabled -Dsctp=enabled -Dsrtp=enabled -Dvideoparsers=enabled) ;;
    esac
    meson setup output --prefix="$prefix" --libdir=lib --buildtype=release --wrap-mode=nofallback "${flags[@]}"
    ninja -C output -j "$jobs"
    meson install -C output --no-rebuild --strip
  )
done <<'SUMS'
2e0bd192d0438ea606a6f76a95c8e16542167656ffec2c2bc3aaf6ee0837fbf6 gstreamer-1.26.11.tar.xz
fc50f885d41f5d0407ce0876ec7235d9e7b82d48db2f4bc72c5f244a4ac79263 gst-plugins-base-1.26.11.tar.xz
001deb0876d5d743cd3448abf74a27adec3fd850012fcb1b00994861bd6c1145 gst-plugins-good-1.26.11.tar.xz
110fb82795f0e569b1e27b12ab9699d35c7762e1ff4db95335d6ac8d1442af3d gst-plugins-bad-1.26.11.tar.xz
SUMS
