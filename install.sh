#!/bin/sh
# OVPN Tray'i derler ve yalnızca bu kullanıcı için kurar. Root gerekmez.
#   ./install.sh               kur ya da güncelle
#   ./install.sh --autostart   kur ve oturum açılınca tepside başlat
#   ./install.sh --uninstall   kaldır (profillere dokunmaz)
set -eu
cd "$(dirname "$0")"

data="${XDG_DATA_HOME:-$HOME/.local/share}"
bin="$HOME/.local/bin/ovpn-tray"
desktop="$data/applications/ovpn-tray.desktop"
icon="$data/icons/hicolor/scalable/apps/ovpn-tray.svg"
autostart="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/ovpn-tray.desktop"

case "${1:-}" in
    "" | --autostart) ;;
    --uninstall)
        rm -f "$bin" "$desktop" "$icon" "$autostart"
        echo "Kaldırıldı. Profillerin duruyor: $data/openvpn-tray/profiles"
        exit 0
        ;;
    *)
        echo "Bilinmeyen seçenek: $1" >&2
        exit 2
        ;;
esac

command -v cargo >/dev/null || { echo "Önce Rust kurulmalı: sudo pacman -S rust" >&2; exit 1; }
command -v openvpn >/dev/null || echo "Uyarı: openvpn kurulu değil. Kurmak için: sudo pacman -S openvpn" >&2

cargo build --release --locked
target="${CARGO_TARGET_DIR:-target}"

install -Dm755 "$target/release/ovpn-tray" "$bin"
install -Dm644 assets/ovpn-tray.svg "$icon"
# Açık Plasma oturumu eski simgeyi önbellekte tutmasın
dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
mkdir -p "$(dirname "$desktop")"
sed "s|@BIN@|$bin|" assets/ovpn-tray.desktop > "$desktop"
if [ "${1:-}" = --autostart ]; then
    mkdir -p "$(dirname "$autostart")"
    sed "s|^Exec=.*|Exec=\"$bin\" --hidden|" assets/ovpn-tray.desktop > "$autostart"
fi
echo "Kuruldu. Uygulama menüsünden “OVPN Tray” ile açabilirsin."
