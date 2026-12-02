#!/bin/sh
# Plexdio per-user install: no root needed, nothing outside your home folder.
#   ./install.sh              install (or update) into ~/.local
#   ./install.sh --uninstall  remove the program, menu entry, icon and autostart entry
# Settings, the library cache and your Plex sign-in stay in ~/.config/Plexdio and
# ~/.cache/Plexdio; delete those folders too to remove everything.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin_dir=${XDG_BIN_HOME:-$HOME/.local/bin}
data_dir=${XDG_DATA_HOME:-$HOME/.local/share}
config_dir=${XDG_CONFIG_HOME:-$HOME/.config}
app_file=$data_dir/applications/plexdio.desktop
icon_file=$data_dir/icons/hicolor/256x256/apps/plexdio.png

refresh() {
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data_dir/applications" 2>/dev/null || true
  command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$data_dir/icons/hicolor" 2>/dev/null || true
}

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$bin_dir/plexdio" "$app_file" "$icon_file" "$config_dir/autostart/plexdio.desktop"
  refresh
  echo "Plexdio removed. Your settings and cache are still in $config_dir/Plexdio and ${XDG_CACHE_HOME:-$HOME/.cache}/Plexdio."
  exit 0
fi

mkdir -p "$bin_dir" "$data_dir/applications" "$(dirname "$icon_file")"
install -m 0755 "$here/plexdio" "$bin_dir/plexdio"
install -m 0644 "$here/plexdio.png" "$icon_file"
# The menu entry points at the installed binary by its full path, so it works even when
# ~/.local/bin is not on PATH.
sed "s|^Exec=plexdio\$|Exec=$bin_dir/plexdio|" "$here/plexdio.desktop" > "$app_file"
chmod 0644 "$app_file"
refresh
echo "Plexdio installed: $bin_dir/plexdio (menu entry: Plexdio)."
case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) echo "Note: $bin_dir is not on your PATH; start Plexdio from the app menu or run $bin_dir/plexdio." ;;
esac
