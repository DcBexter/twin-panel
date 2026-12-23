#!/bin/sh
# Baut .deb, .rpm und .tar.gz aus target/release/twin-panel und target/LIZENZEN.txt (tools/lizenzen.py).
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
install -Dm644 packaging/icon.svg "$root/usr/share/icons/hicolor/scalable/apps/twin-panel.svg"
install -Dm644 packaging/twin-panel.desktop "$root/usr/share/applications/twin-panel.desktop"
install -Dm644 LICENSE "$root/usr/share/doc/twin-panel/copyright"
install -Dm644 target/LIZENZEN.txt "$root/usr/share/doc/twin-panel/LIZENZEN.txt"
mkdir -p dist
# die jüngste Fassung der C-Bibliothek, die das Programm verlangt
glibc=$(objdump -T "$bin" | sed -n 's/.*GLIBC_\([0-9.]*\)).*/\1/p' | sort -Vu | tail -1)
echo "glibc $glibc"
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
Depends: libc6 (>= $glibc), libgcc-s1, libwayland-client0, libwayland-cursor0, libwayland-egl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libegl1, libvulkan1
Recommends: libarchive-tools, mesa-vulkan-drivers, xdg-utils, xdg-user-dirs, udisks2, libglib2.0-bin, gvfs, gvfs-backends, gvfs-fuse, libsecret-tools, pkexec | policykit-1, zenity, plocate
Description: Two-panel file manager
CONTROL
dpkg-deb --root-owner-group --build "$root" "dist/Twin-Panel-Linux-amd64.deb"

# Fedora, openSUSE und Verwandte. Namen von Bibliotheken statt Paketen: die heißen überall gleich.
rm -r "$root/DEBIAN"
spec=$(mktemp)
cat > "$spec" <<SPEC
Name: twin-panel
Version: $version
Release: 1
Summary: Two-panel file manager
License: MIT
URL: https://github.com/DcBexter/twin-panel
Requires: libwayland-client.so.0()(64bit), libwayland-cursor.so.0()(64bit), libwayland-egl.so.1()(64bit)
Requires: libxkbcommon.so.0()(64bit), libxkbcommon-x11.so.0()(64bit), libX11.so.6()(64bit), libX11-xcb.so.1()(64bit)
Requires: libXcursor.so.1()(64bit), libXi.so.6()(64bit), libEGL.so.1()(64bit), libvulkan.so.1()(64bit)
Recommends: bsdtar, xdg-utils, xdg-user-dirs, udisks2, gvfs, gvfs-smb, gvfs-fuse, libsecret, polkit, zenity, plocate
%description
Two-panel file manager
%install
cp -a $root/usr %{buildroot}/
%files
/usr/bin/twin-panel
/usr/share/applications/twin-panel.desktop
/usr/share/icons/hicolor/256x256/apps/twin-panel.png
/usr/share/icons/hicolor/scalable/apps/twin-panel.svg
%dir /usr/share/doc/twin-panel
%license /usr/share/doc/twin-panel/copyright
%doc /usr/share/doc/twin-panel/LIZENZEN.txt
SPEC
rpmbuild -bb --quiet --target x86_64 --define "_topdir $root/top" \
  --define "_rpmdir $root/out" --define "_rpmfilename Twin-Panel-Linux-x86_64.rpm" \
  --define "__os_install_post %{nil}" --define "_build_id_links none" "$spec"
rm "$spec"
cp "$root/out/Twin-Panel-Linux-x86_64.rpm" dist/
