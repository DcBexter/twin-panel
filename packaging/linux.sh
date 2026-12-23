#!/bin/sh
# Baut .deb und .tar.gz aus target/release/twin-panel und target/LIZENZEN.txt (tools/lizenzen.py).
# Aufruf: packaging/linux.sh 0.1.0
set -eu
version=${1:?Version fehlt}
cd "$(dirname "$0")/.."
bin=${BIN:-target/release/twin-panel}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"

install -Dm755 "$bin" "$root/usr/bin/twin-panel"
install -Dm644 packaging/icon.png "$root/usr/share/icons/hicolor/256x256/apps/twin-panel.png"
install -Dm644 packaging/twin-panel.desktop "$root/usr/share/applications/twin-panel.desktop"
install -Dm644 LICENSE "$root/usr/share/doc/twin-panel/copyright"
install -Dm644 target/LIZENZEN.txt "$root/usr/share/doc/twin-panel/LIZENZEN.txt"
mkdir -p dist
tar -C "$root/usr" --owner=0 --group=0 -czf "dist/Twin-Panel-Linux-x86_64.tar.gz" bin share

# Fenster- und Grafikbibliotheken lädt das Programm erst beim Start, ldd zeigt sie nicht.
mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: twin-panel
Version: $version
Architecture: amd64
Maintainer: DcBexter <2346602+DcBexter@users.noreply.github.com>
Section: utils
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= 2.39), libgcc-s1, libwayland-client0, libwayland-cursor0, libwayland-egl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libegl1, libvulkan1
Recommends: libarchive-tools, mesa-vulkan-drivers, xdg-utils, xdg-user-dirs, udisks2, libglib2.0-bin, gvfs, gvfs-backends, gvfs-fuse, libsecret-tools, pkexec, zenity, plocate
Description: Two-panel file manager
CONTROL
dpkg-deb --root-owner-group --build "$root" "dist/Twin-Panel-Linux-amd64.deb"
