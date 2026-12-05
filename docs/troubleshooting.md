# Troubleshooting playback

## "Cannot play …: unsupported or corrupt audio … no suitable format reader found"

### What happened

A user got this error for one song ("Deep Inside"). After that, no song played until a
restart, and sometimes not even after one. The message comes from the decoder's probe
(Symphonia 0.5). The probe sniffs the first bytes for a known format, and it gives this
exact message in four different cases:

- the server sent nothing (an empty response);
- the server sent something that is not audio (an HTML or XML error page, a JSON error);
- the download failed part-way (the probe treats a read error as the end of the data);
- the file is in a format this build cannot read. Only MP3, FLAC, AAC/M4A, ALAC, Ogg
  Vorbis and WAV are built in; AIFF, WMA, APE, WavPack, DSD, Matroska and Opus are not.

The file-type hint (`.flac`, `.m4a`, ...) plays no part: Symphonia 0.5 ignores it and reads
the content.

Several bugs in Plexdio turned one bad song into "nothing plays any more". They were
reproduced against `mockplex`; the repro tests are in `crates/plexdio/src/audio/engine.rs`,
`tests::recovery`.

1. **One transcode session for everything.** Every transcoded stream (Opus songs, and every
   song when a bitrate cap is set) used the same Plex transcode session, and nothing ever
   stopped it. Starting a transcode on a session replaces whatever runs on it. So the
   prefetch of the next song could cut off the playing one, and a session left stuck by
   one failed transcode made every later song fail with this same message.
2. **Error pages were cached as songs.** A download that ended with a success status was
   marked complete whatever it contained. An empty or HTML response became that song's
   "audio" in the cache, failed on every play, and survived restarts.
3. **One failure stopped playback for good.** The engine stopped instead of skipping, and
   pressing Play retried the same broken song. A restored session reloaded it at the next
   start. The UI also polled the engine only once after a play request, so an error or a
   skip could stay invisible until the mouse moved.
4. **Undecodable formats were streamed as-is.** Only Opus went through the server's
   transcoder, so an AIFF/WMA/APE/... file failed with this message.
5. **Slow failures.** Downloads retried every error, including a 400 from the transcoder,
   up to six times. Meanwhile the player thread waited, so clicks seemed to do nothing.

### What was fixed

- **Unplayable songs are skipped.** The banner names the skipped song
  ("Skipped “Deep Inside”: …"). Playback stops only after five failures in a row, or once
  every song in a shorter queue has failed. Play, Next, Prev or a new playlist always work
  afterwards.
- **One transcode session per song** (`plexdio-<client>-<track>`, downloads
  `plexdio-dl-<client>-<track>`). The id stays the same for the same song, because Plex
  answers 400 to a new session for the song it is transcoding. A failed or abandoned
  transcode is stopped (`/video/:/transcode/universal/stop?session=…`), and never while
  another stream still uses that session.
- **Bad bytes are never cached.** An empty or text response is not marked complete, and a
  cached file that fails to decode is deleted and downloaded again. Songs downloaded for
  offline play are never deleted automatically.
- **Formats outside the list above are transcoded to MP3** for streaming and for offline
  downloads. If an original file still will not open, it is retried once through the
  transcoder before being skipped.
- A 4xx answer fails at once. A server that sends no byte at all gives up after two
  reconnects.
- Long error messages wrap inside the window, so they can be read and closed.

### Reading the log

The log is `logs/plexdio.log`, next to the `audio` folder listed below (for example
`%LOCALAPPDATA%\Plexdio\logs\plexdio.log`). It now has one line per probe failure:

```
WARN probe failed for “Deep Inside” (transcode, hint mp3): 119 bytes, head [3c 21 44 4f 43 54 59 50 45 20 68 74 6d 6c 3e 3c]: unsupported or corrupt audio: …
```

- The part in brackets after the title says where the bytes came from: `direct` (the
  original file), `transcode`, `local file` (an offline download), or `…, cache hit`.
- `head` is the first 16 bytes:
  - `3c …` (`<`) is a web page or XML error;
  - `7b …` (`{`) is JSON;
  - `0 bytes` is an empty response;
  - audio starts with e.g. `49 44 33` (`ID3`), `ff fb` (MP3), `66 4c 61 43` (`fLaC`),
    `4f 67 67 53` (`OggS`), `52 49 46 46` (`RIFF`), or `… 66 74 79 70` (`ftyp`, MP4).

  Anything else is probably a format this build cannot read.
- A failed download is added as `(read error: …)`.

The log never contains the Plex token.

### Clearing the audio cache by hand

Normally there is no need: broken entries are now removed by themselves. To start over
anyway, use **Settings → Audio cache → Clear**, or quit Plexdio and delete the `audio`
folder:

| Install | Audio cache folder |
| --- | --- |
| Windows (installed or bare exe) | `%LOCALAPPDATA%\Plexdio\audio` |
| Windows portable zip | `Data\cache\audio` next to `plexdio.exe` |
| Linux | `~/.cache/Plexdio/audio` (`$XDG_CACHE_HOME/Plexdio/audio`) |
| Android | Clear the app's storage, or use the Settings button |
| `PLEXDIO_HOME` set | `$PLEXDIO_HOME/cache/audio` |

Songs downloaded for offline play are kept elsewhere and are not affected.

### Reproducing with mockplex

```sh
cargo run -p mockplex -- --port 32500 --bad-part 10001:html --bad-transcode 10001:empty
cargo run -p mockplex -- --port 32500 --bad-transcode 10003 --sticky-transcode-sessions --strict-sessions
```

- `--bad-part ID[:html|empty|garbage]` and `--bad-transcode ID[:…]` answer 200 with a body
  that is not audio for one track's original file or its transcode.
- `--sticky-transcode-sessions` keeps a session broken after one failed transcode, until it
  is stopped.
- `--strict-sessions` answers 400 when the track transcoded last is started on a new session
  id, as Plex does.
