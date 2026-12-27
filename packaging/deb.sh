#!/bin/bash
# Gera dist/enxame_<versão>_<arquitetura>.deb
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
root=$(mktemp -d); trap 'rm -rf "$root"' EXIT
target=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
install -Dm755 "$target/release/enxame" "$root/usr/bin/enxame"
install -Dm644 packaging/enxame.desktop "$root/usr/share/applications/enxame.desktop"
install -Dm644 packaging/enxame.svg "$root/usr/share/icons/hicolor/scalable/apps/enxame.svg"
mkdir -p "$root/usr/share/doc/enxame" "$root/DEBIAN" "$root/debian"
{
  printf 'Upstream-Name: Enxame\nSource: https://github.com/RenanMev/enxame\n\n'
  cat LICENSE
  printf '\nLicenças das fontes incluídas\n\n'
  cat assets/fonts/LICENSE-*.txt
} > "$root/usr/share/doc/enxame/copyright"
chmod 755 "$root"
printf 'Source: enxame\n\nPackage: enxame\nArchitecture: any\n' > "$root/debian/control"
libs=$(cd "$root" && dpkg-shlibdeps -O usr/bin/enxame | sed 's/^shlibs:Depends=//')
rm -r "$root/debian"
cat > "$root/DEBIAN/control" <<C
Package: enxame
Version: $version
Architecture: $arch
Maintainer: Renan mev <125215421+RenanMev@users.noreply.github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libs, git, libvulkan1, mesa-vulkan-drivers | vulkan-icd
Section: devel
Priority: optional
Description: Agentes de código em paralelo, cada um numa cópia própria do projeto
 Abre Claude Code, Codex, Cursor, Kiro e outros agentes em terminais reais,
 usando o login que você já tem em cada um.
C
mkdir -p dist
dpkg-deb --root-owner-group --build "$root" "dist/enxame_${version}_${arch}.deb"
