//! YouTube Music, opt-in (Settings → YouTube Music, off by default).
//!
//! A small native InnerTube client: no web view, no JavaScript engine, no new dependencies.
//! - [`client`]: the JSON API calls (`browse`, `search`, `player`, `account_menu`) with the signed-in
//!   cookie and its `SAPISIDHASH`;
//! - [`auth`]: turning what the user pastes from their browser into a cookie, and the hash;
//! - [`parse`]: tolerant walkers that turn InnerTube pages into [`Page`]s (shelves of songs and
//!   cards), robust to YouTube moving renderers around;
//! - [`stream`]: resolving a song to a plain AAC (itag 140) URL through a table of clients that need
//!   neither a JS challenge solver nor a PO token, with `yt-dlp` as a desktop fallback;
//! - [`catalog`]: YouTube ids mapped into the app's negative id space so YouTube songs sit in the
//!   same queue, track tables and playlists as Plex ones;
//! - [`service`]: the background worker the UI talks to.
//!
//! Nothing here runs, and no request is made, unless the user turned the feature on.

pub mod auth;
pub mod catalog;
pub mod client;
pub mod matcher;
pub mod overlay;
pub mod parse;
pub mod service;
pub mod stream;
pub mod ytdlp_install;

use serde::{Deserialize, Serialize};

/// What a card links to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum Kind {
    Album,
    Artist,
    Playlist,
}

/// A link to an artist or album, as a song row shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Link {
    pub name: String,
    /// `UC…` (artist) or `MPREb_…` (album) browse id, when the row links it.
    pub id: Option<String>,
}

/// A playable song (or music video).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Song {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
    /// 0 when the row does not say.
    pub duration_ms: u32,
    pub thumb: Option<String>,
}

impl Song {
    /// "A, B & C" (or empty).
    pub fn artist_line(&self) -> String {
        join_names(self.artists.iter().map(|a| a.name.as_str()))
    }
}

/// An album, artist or playlist tile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub kind: Kind,
    /// `MPREb_…`, `UC…` or `VL…`.
    pub browse_id: String,
    pub title: String,
    /// The line under the title ("Album • Artist • 2024").
    pub subtitle: String,
    /// Album and playlist cards: the artist or owner, when linked.
    pub artist: Option<Link>,
    pub year: Option<i32>,
    pub thumb: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Song(Song),
    Card(Card),
}

/// One shelf of a page ("Quick picks", "Albums", an album's track list…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Section {
    pub title: String,
    pub items: Vec<Item>,
}

/// The header of an album, artist or playlist page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Header {
    pub title: String,
    pub subtitle: String,
    /// Album artist or playlist owner.
    pub artist: Option<Link>,
    pub year: Option<i32>,
    pub description: Option<String>,
    pub thumb: Option<String>,
}

/// A parsed InnerTube page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Page {
    pub header: Option<Header>,
    pub sections: Vec<Section>,
    /// Token for the next page of a long list (liked songs).
    pub continuation: Option<String>,
}

impl Page {
    pub fn songs(&self) -> impl Iterator<Item = &Song> {
        self.sections
            .iter()
            .flat_map(|s| s.items.iter())
            .filter_map(|i| match i {
                Item::Song(s) => Some(s),
                Item::Card(_) => None,
            })
    }

    pub fn cards(&self) -> impl Iterator<Item = &Card> {
        self.sections
            .iter()
            .flat_map(|s| s.items.iter())
            .filter_map(|i| match i {
                Item::Card(c) => Some(c),
                Item::Song(_) => None,
            })
    }
}

/// Why a YouTube Music call failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum YtError {
    /// A signed-in call came back signed out: the cookie expired or was revoked.
    #[error("YouTube sign-in expired")]
    SignedOut,
    /// The call needs a signed-in account and there is none.
    #[error("sign in to YouTube Music first")]
    NeedsSignIn,
    #[error("can't reach YouTube: {0}")]
    Network(String),
    #[error("YouTube answered HTTP {0}")]
    Http(u16),
    #[error("unexpected answer from YouTube: {0}")]
    Parse(String),
    /// The song can't be streamed (unavailable, region locked, no AAC stream…).
    #[error("{0}")]
    Unplayable(String),
}

pub type Result<T> = std::result::Result<T, YtError>;

/// "A, B & C".
pub fn join_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.filter(|n| !n.is_empty()).collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].to_string(),
        n => format!("{} & {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

/// `"3:47"` / `"1:02:03"` → milliseconds.
pub fn parse_duration(s: &str) -> Option<u32> {
    let s = s.trim();
    if s.is_empty() || !s.contains(':') {
        return None;
    }
    let mut total: u32 = 0;
    for part in s.split(':') {
        if part.is_empty() || part.len() > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(part.parse().ok()?)?;
    }
    total.checked_mul(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_names() {
        assert_eq!(parse_duration("3:47"), Some(227_000));
        assert_eq!(parse_duration("1:02:03"), Some(3_723_000));
        assert_eq!(parse_duration("403M plays"), None);
        assert_eq!(parse_duration("2024"), None);
        assert_eq!(join_names(["A", "B", "C"].into_iter()), "A, B & C");
        assert_eq!(join_names(["A"].into_iter()), "A");
    }
}
