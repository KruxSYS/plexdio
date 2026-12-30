//! Playlists on this device ([`crate::local_playlists`]) in the app: showing them in the open
//! library, and creating and editing them. Nothing here talks to Plex or YouTube, so it all works
//! offline too.

use super::{plural_s, Dialog, PlexdioApp};
use crate::cache::offline::PinKind;
use crate::library_model::Id;
use crate::local_playlists::{is_local, Entry, Open, PlexRef, View};
use crate::logging::unix_now;
use crate::ui::views::common::Route;

impl PlexdioApp {
    /// Show the playlists on this device as the open library can: after it was loaded, when
    /// YouTube Music was turned on or off, and after every edit. YouTube songs are put in the
    /// catalog only while YouTube Music is on.
    pub(super) fn local_refresh(&mut self) {
        let youtube = self.ytm.enabled();
        let Some(lib) = self.library.as_mut() else { return };
        let open = Open {
            server: self.config.last_server_id.as_deref(),
            library: self.section.as_ref().and_then(|s| s.key.as_deref()),
            youtube,
        };
        if youtube {
            for s in self.local.playlists().iter().flat_map(|p| &p.entries).filter_map(|e| if let Entry::YouTube(s) = e { Some(s) } else { None }) {
                // A page seen since may know more about the song: keep that.
                if !lib.ext.tracks.contains_key(&crate::ytm::catalog::raw_id(&s.video_id)) {
                    lib.ext.add_song(s);
                }
            }
        }
        let mut views: Vec<View> = self.local.playlists().iter().map(|p| View::new(p, lib, open)).collect();
        views.sort_by_key(|v| v.playlist.title.to_ascii_lowercase());
        lib.local = views;
        self.library_ver += 1;
    }

    /// Say once, over the first library shown, that the playlist file could not be used.
    pub(super) fn local_report_problem(&mut self) {
        if std::mem::replace(&mut self.local_reported, true) {
            return;
        }
        if let Some(n) = self.local.notice() {
            let text = match &self.banner {
                Some((t, _)) => format!("{t}\n{n}"),
                None => n.to_string(),
            };
            self.banner = Some((text, true));
        }
    }

    /// A song as a local playlist keeps it. YouTube songs stay YouTube songs, also when the Plex
    /// library has them.
    fn local_entry(&self, id: Id) -> Option<Entry> {
        if crate::ytm::catalog::is_yt(id) {
            return self.yt_song(id).map(Entry::YouTube);
        }
        let t = self.library.as_ref()?.track(id)?;
        Some(Entry::Plex(PlexRef {
            server: self.config.last_server_id.clone()?,
            library: self.section.as_ref().and_then(|s| s.key.clone()).unwrap_or_default(),
            key: id,
            title: t.title.to_string(),
            artist: t.display_artist().to_string(),
            album: t.album.to_string(),
            duration_ms: t.duration_ms,
        }))
    }

    /// Show the result of an edit: the new state and `done`, or why it was not saved.
    fn local_edited(&mut self, pl: Id, r: Result<(), String>, done: Option<String>) -> bool {
        match r {
            Ok(()) => {
                self.local_refresh();
                if self.offline_dl.pinned((PinKind::Playlist, pl)) {
                    self.reconcile_downloads();
                }
                if let Some(d) = done {
                    self.banner = Some((d, false));
                }
                true
            }
            Err(e) => {
                self.banner = Some((e, true));
                false
            }
        }
    }

    /// Create a playlist on this device holding `ids`, in that order. `note` is added to the
    /// message (a YouTube playlist that could not be loaded to its end).
    pub fn create_local_playlist(&mut self, title: String, ids: &[Id], open: bool, note: Option<String>) -> Option<Id> {
        let entries: Vec<Entry> = ids.iter().filter_map(|id| self.local_entry(*id)).collect();
        let n = entries.len();
        let done = if n == 0 { format!("Created “{title}” on this device.") } else { format!("Created “{title}” on this device with {}.", plural_s(n, "song", "songs")) };
        match self.local.create(&title, entries, unix_now()) {
            Ok(id) => {
                self.local_edited(id, Ok(()), None);
                self.banner = Some(with_note(done, note));
                if open {
                    self.navigate(Route::Playlist(id));
                }
                Some(id)
            }
            Err(e) => {
                self.banner = Some((e, true));
                None
            }
        }
    }

    /// Append songs. `skip_dupes`: `None` asks when some are already in the playlist.
    pub(super) fn local_add(&mut self, pl: Id, ids: Vec<Id>, skip_dupes: Option<bool>, note: Option<String>) {
        let mut entries: Vec<Entry> = ids.iter().filter_map(|id| self.local_entry(*id)).collect();
        let Some(p) = self.local.get(pl) else { return };
        let dupes = p.dupes(&entries);
        if dupes > 0 && skip_dupes.is_none() {
            self.dialog = Some(Dialog::Duplicates { playlist: pl, ids, dupes, note });
            return;
        }
        if skip_dupes == Some(true) {
            entries.retain(|e| !p.contains(e));
        }
        let title = p.title.clone();
        let n = entries.len();
        let r = self.local.append(pl, entries, unix_now());
        if self.local_edited(pl, r, None) {
            self.banner = Some(with_note(format!("Added {} to “{title}”.", plural_s(n, "song", "songs")), note));
        }
    }

    /// Remove playlist page table rows.
    pub(super) fn local_remove(&mut self, pl: Id, rows: &[usize]) {
        let Some(view) = self.library.as_ref().and_then(|l| l.local_view(pl)) else { return };
        let mut at: Vec<usize> = rows.iter().filter_map(|r| view.rows.get(*r).copied()).collect();
        at.sort_unstable();
        at.dedup();
        if at.is_empty() {
            return;
        }
        let r = self.local.remove(pl, &at, unix_now());
        self.local_edited(pl, r, Some(format!("Removed {} from the playlist.", plural_s(at.len(), "song", "songs"))));
    }

    /// Move the song at table row `from` to table row `to`; hidden songs keep their place.
    pub(super) fn local_move(&mut self, pl: Id, from: usize, to: usize) {
        let Some(rows) = self.library.as_ref().and_then(|l| l.local_view(pl)).map(|v| v.rows.clone()) else { return };
        let r = self.local.move_row(pl, &rows, from, to, unix_now());
        self.local_edited(pl, r, None);
    }

    pub(super) fn local_rename(&mut self, pl: Id, title: &str) {
        let r = self.local.rename(pl, title, unix_now());
        self.local_edited(pl, r, None);
    }

    pub(super) fn local_delete(&mut self, pl: Id) {
        let Some(title) = self.local.get(pl).map(|p| p.title.clone()) else { return };
        let r = self.local.delete(pl);
        if self.local_edited(pl, r, Some(format!("Deleted “{title}” from this device."))) {
            self.leave_playlist(pl);
            let pin = (PinKind::Playlist, pl);
            if self.offline_dl.pinned(pin) {
                self.set_offline(&[pin], false);
            }
        }
    }

    /// Are there downloads whose playlist can't be read right now (also when its file was set aside
    /// as damaged)? Then nothing may be deleted as "no longer wanted".
    pub(super) fn local_pins_unsure(&self) -> bool {
        let unread = self.local.notice().is_some() || self.library.as_ref().is_none_or(|l| l.is_empty());
        unread && self.offline_dl.pins.iter().any(|(_, id)| is_local(*id))
    }
}

/// A finished edit's banner; with a note about missing songs it stands out like an error.
pub(super) fn with_note(done: String, note: Option<String>) -> (String, bool) {
    match note {
        Some(n) => (format!("{done} {n}"), true),
        None => (done, false),
    }
}
