//! YouTube Music songs in Plex playlists (see [`crate::ytm::overlay`]): adding them (matched to
//! a Plex track when that is certain, otherwise kept in the local overlay), removing and moving
//! them on the playlist page, and "New playlist" from YouTube songs.

use super::PlexdioApp;
use crate::library_model::{Id, Playlist};
use crate::ytm::catalog::is_yt;
use crate::ytm::overlay::{self, Entry, Overlay, Row};
use crate::ytm::{Link, Song};

impl PlexdioApp {
    fn overlay_server(&self) -> Option<String> {
        self.config.last_server_id.clone()
    }

    /// The overlay file, read on first use.
    fn overlay_mut(&mut self) -> &mut Overlay {
        self.overlay
            .get_or_insert_with(|| Overlay::load(&overlay::default_path()))
    }

    /// The YouTube entries of a Plex playlist (none while YouTube Music is off: they stay in
    /// the file, hidden).
    pub fn overlay_entries(&self, pl: Id) -> Vec<Entry> {
        match (&self.overlay, self.overlay_server()) {
            (Some(o), Some(server)) if self.ytm.enabled() && !is_yt(pl) && !crate::local_playlists::is_local(pl) => {
                o.entries(&server, pl).to_vec()
            }
            _ => Vec::new(),
        }
    }

    /// Put the overlay's songs in the catalog so their rows can be shown and played.
    pub(super) fn overlay_ingest(&mut self) {
        if !self.ytm.enabled() || self.library.is_none() {
            return;
        }
        let Some(server) = self.overlay_server() else {
            return;
        };
        let songs: Vec<Song> = self
            .overlay_mut()
            .songs(&server)
            .into_iter()
            .cloned()
            .collect();
        if let Some(lib) = self.library.as_mut() {
            for s in &songs {
                lib.ext.add_song(s);
            }
        }
    }

    fn overlay_set(&mut self, pl: Id, entries: Vec<Entry>) {
        let Some(server) = self.overlay_server() else {
            return;
        };
        let o = self.overlay_mut();
        o.set(&server, pl, entries);
        if let Err(e) = o.save() {
            log::warn!("cannot save the playlist overlay: {e}");
            self.banner = Some((
                format!("Could not save the YouTube songs of this playlist: {e}"),
                true,
            ));
        }
    }

    /// A YouTube track as a playlist on this device keeps it (enough to show and play it later).
    pub(super) fn yt_song(&self, id: Id) -> Option<Song> {
        let lib = self.library.as_ref()?;
        let t = lib.track(id)?;
        let video_id = crate::ytm::catalog::video_id(t)?.to_string();
        let link = |name: &str, id: Id| Link {
            name: name.to_string(),
            id: lib.ext.yt_id(id).map(str::to_string),
        };
        Some(Song {
            video_id,
            title: t.title.to_string(),
            artists: vec![link(&t.artist, t.artist_id)],
            album: (!t.album.is_empty()).then(|| link(&t.album, t.album_id)),
            duration_ms: t.duration_ms,
            thumb: t.thumb.as_deref().map(str::to_string),
        })
    }

    /// Split songs for a Plex playlist: Plex tracks (YouTube songs with a sure Plex match become
    /// that track) and the YouTube songs that stay YouTube.
    pub(super) fn split_for_playlist(&self, ids: &[Id]) -> (Vec<Id>, Vec<Song>) {
        let mut plex = Vec::new();
        let mut yt = Vec::new();
        let Some(lib) = self.library.as_ref() else {
            return (plex, yt);
        };
        for &id in ids {
            if !is_yt(id) {
                plex.push(id);
                continue;
            }
            let Some(t) = lib.track(id) else { continue };
            match crate::ytm::matcher::find(lib, &t.title, &t.artist, t.duration_ms) {
                Some(m) => {
                    log::info!("“{}” matched a Plex track", t.title);
                    plex.push(m);
                }
                None => yt.extend(self.yt_song(id)),
            }
        }
        (plex, yt)
    }

    /// YouTube songs already in a playlist's overlay.
    pub(super) fn overlay_dupes(&self, pl: Id, songs: &[Song]) -> usize {
        let have = self.overlay_entries(pl);
        songs
            .iter()
            .filter(|s| have.iter().any(|e| e.song.video_id == s.video_id))
            .count()
    }

    /// Append YouTube songs to a Plex playlist's overlay (after its last Plex entry).
    pub(super) fn overlay_add(&mut self, p: &Playlist, songs: Vec<Song>) {
        if songs.is_empty() {
            return;
        }
        let after = overlay::anchors_at_end(&p.item_ids_padded());
        let mut entries = self.overlay_entries(p.id);
        for s in songs {
            entries.push(Entry {
                song: s,
                after: after.clone(),
            });
        }
        self.overlay_set(p.id, entries);
        self.overlay_ingest();
    }

    /// The page's rows of a Plex playlist (Plex entries and overlay entries, merged).
    pub(super) fn playlist_page_rows(&self, p: &Playlist) -> (Vec<Row>, Vec<Entry>) {
        let entries = self.overlay_entries(p.id);
        let rows = match self.library.as_ref() {
            Some(lib) => overlay::visible(lib, p, &entries),
            None => Vec::new(),
        };
        (rows, entries)
    }

    /// Remove overlay entries by index. Returns how many went.
    pub(super) fn overlay_remove(&mut self, pl: Id, idx: &[usize]) -> usize {
        let entries = self.overlay_entries(pl);
        let keep: Vec<Entry> = entries
            .iter()
            .enumerate()
            .filter(|(j, _)| !idx.contains(j))
            .map(|(_, e)| e.clone())
            .collect();
        let n = entries.len() - keep.len();
        if n > 0 {
            self.overlay_set(pl, keep);
        }
        n
    }

    /// After the page was reordered: store every overlay entry where the new order shows it.
    pub(super) fn overlay_reanchor(
        &mut self,
        pl: Id,
        order: &[Row],
        item_ids: &[Option<i64>],
        entries: &[Entry],
    ) {
        if entries.is_empty() {
            return;
        }
        let again = overlay::reanchor(order, item_ids, entries);
        self.overlay_set(pl, again);
    }

    /// Per Plex playlist, the YouTube songs (count, duration) its overlay shows.
    pub fn overlay_totals(&self) -> std::collections::HashMap<Id, (u32, u64)> {
        let mut out = std::collections::HashMap::new();
        let Some(lib) = self.library.as_ref() else {
            return out;
        };
        for p in &lib.playlists {
            let entries = self.overlay_entries(p.id);
            let shown: Vec<_> = entries
                .iter()
                .filter_map(|e| lib.track(overlay::track_id(e)))
                .collect();
            if !shown.is_empty() {
                out.insert(
                    p.id,
                    (
                        shown.len() as u32,
                        shown.iter().map(|t| t.duration_ms as u64).sum(),
                    ),
                );
            }
        }
        out
    }

    /// A playlist was created with YouTube songs waiting for it.
    pub(super) fn overlay_created(&mut self, pl: Id) {
        let Some(songs) = self.pending_overlay.take() else {
            return;
        };
        let Some(p) = self.library.as_ref().and_then(|l| l.playlist(pl)).cloned() else {
            // Not in the local copy yet: keep them in the file at the end of the playlist.
            let entries = songs
                .into_iter()
                .map(|song| Entry {
                    song,
                    after: Vec::new(),
                })
                .collect();
            self.overlay_set(pl, entries);
            return;
        };
        self.overlay_add(&p, songs);
    }
}
