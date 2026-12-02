Plexdio @VERSION@ for Linux (x86_64)
====================================

A small, native music player for Plex, by KruxSYS.
Website: https://plexdio.kruxsys.com

Requirements: an x86_64 Linux desktop with glibc @GLIBC@ or newer (Ubuntu 20.04, Debian 11,
Fedora 32 and later), X11 or Wayland, and ALSA (libasound.so.2; PipeWire and PulseAudio
systems reach their sound server through the ALSA plugin they install by default).

Run it from this folder:      ./plexdio
Install it for your user:     ./install.sh            (~/.local/bin, app menu entry, icon)
Remove it again:              ./install.sh --uninstall

Where things are kept:
  ~/.config/Plexdio   settings and your Plex sign-in token (a file only you can read, mode 0600)
  ~/.cache/Plexdio    library cache, artwork, streamed audio, downloads and logs
"Start with system" in Settings writes ~/.config/autostart/plexdio.desktop.

Plexdio on Linux has no tray icon: closing the window quits. It does not update itself;
get new versions from https://plexdio.kruxsys.com/download (Settings > About links there).

Licence: MIT, see LICENSE.txt. (c) 2026 KruxSYS.
