//! Find the Plex track that *is* a YouTube song, so adding it to a Plex playlist adds the real
//! track. Conservative on purpose: the same artist, the same title once decorations like
//! "(Remastered)" or "(feat. X)" are dropped, a duration within ±3 s, and exactly one such track.
//! Anything less certain is "no match" (the song then goes into the playlist's local overlay).

use crate::library_model::{fold, Id, LibraryModel, Track};

/// Allowed duration difference.
pub const TOLERANCE_MS: u32 = 3_000;

/// Words that mark a bracketed or dashed part of a title as decoration, not a different recording.
/// "Live", "Acoustic", "Remix", "Demo" and the like are deliberately absent: those are different tracks.
const DECORATION: &[&str] = &[
    "remaster",
    "feat",
    "ft.",
    "featuring",
    "official",
    "audio",
    "explicit",
    "clean",
    "lyric",
    "bonus track",
    "single version",
    "album version",
    "deluxe",
];

fn decoration(part: &str) -> bool {
    let p = part.to_lowercase();
    DECORATION.iter().any(|d| p.contains(d))
        || (p.trim().len() == 4 && p.trim().parse::<u32>().is_ok())
}

/// Title folded for comparison: accents and case folded, decorative brackets and
/// " - Remastered 2011" style suffixes dropped, punctuation removed.
pub fn norm_title(title: &str) -> String {
    let mut s = String::with_capacity(title.len());
    let mut depth = 0usize;
    let mut group = String::new();
    for c in title.chars() {
        match c {
            '(' | '[' => {
                depth += 1;
                if depth == 1 {
                    group.clear();
                    continue;
                }
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    if !decoration(&group) {
                        s.push(' ');
                        s.push_str(&group);
                    }
                    continue;
                }
            }
            _ => {}
        }
        if depth > 0 {
            group.push(c);
        } else {
            s.push(c);
        }
    }
    // "Song - Remastered 2011", "Song - feat. X"
    if let Some((head, tail)) = s.rsplit_once(" - ") {
        if decoration(tail) {
            s = head.to_string();
        }
    }
    // A trailing "feat. X" outside brackets.
    let lower = s.to_lowercase();
    for marker in [" feat. ", " feat ", " ft. ", " featuring "] {
        if let Some(i) = lower.find(marker) {
            s.truncate(i);
            break;
        }
    }
    squash(&s)
}

/// Folded, alphanumerics only, single spaces.
pub fn squash(s: &str) -> String {
    let folded: String = s
        .chars()
        .map(fold)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Artist names of a credit, split on the usual separators.
fn artist_names(credit: &str) -> Vec<String> {
    let mut s = credit.to_string();
    for sep in [
        " feat. ",
        " ft. ",
        " featuring ",
        " & ",
        " x ",
        " and ",
        ", ",
        " / ",
        "; ",
    ] {
        s = s.replace(sep, "\u{1}");
    }
    s.split('\u{1}')
        .map(squash)
        .filter(|a| !a.is_empty())
        .collect()
}

fn same_artist(yt: &[String], t: &Track) -> bool {
    let plex: Vec<String> = artist_names(t.display_artist())
        .into_iter()
        .chain(artist_names(&t.artist))
        .collect();
    // The first credited artist on both sides has to agree.
    let first_yt = yt.first();
    first_yt.is_some_and(|a| plex.contains(a))
        || plex
            .first()
            .is_some_and(|p| yt.contains(p) && yt.first() == Some(p))
}

/// The one Plex track matching a YouTube song, if there is exactly one.
pub fn find(lib: &LibraryModel, title: &str, artist_credit: &str, duration_ms: u32) -> Option<Id> {
    if duration_ms == 0 {
        return None;
    }
    let want = norm_title(title);
    if want.is_empty() {
        return None;
    }
    let artists = artist_names(artist_credit);
    if artists.is_empty() {
        return None;
    }
    let mut found: Option<Id> = None;
    for t in &lib.tracks {
        if t.duration_ms == 0 || t.duration_ms.abs_diff(duration_ms) > TOLERANCE_MS {
            continue;
        }
        if norm_title(&t.title) != want || !same_artist(&artists, t) {
            continue;
        }
        match found {
            None => found = Some(t.id),
            Some(id) if id == t.id => {}
            // Two candidates: not sure which, so none.
            Some(_) => return None,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn track(id: Id, title: &str, artist: &str, secs: u32) -> Track {
        Track {
            id,
            album_id: 1,
            artist_id: 1,
            title: Arc::from(title),
            album: Arc::from("Album"),
            artist: Arc::from(artist),
            track_artist: None,
            index: 1,
            disc: 1,
            year: 2020,
            duration_ms: secs * 1000,
            part_key: None,
            codec: None,
            container: None,
            thumb: None,
            genre: None,
            view_count: 0,
            last_viewed_at: 0,
            user_rating: 0.0,
            gain: None,
            album_gain: None,
            added_at: 0,
            bitrate_kbps: 0,
        }
    }

    fn lib(tracks: Vec<Track>) -> LibraryModel {
        LibraryModel {
            tracks,
            ..Default::default()
        }
    }

    #[test]
    fn titles_lose_decorations_but_not_versions() {
        assert_eq!(norm_title("Neon Rain (Remastered)"), "neon rain");
        assert_eq!(norm_title("Neon Rain - Remastered 2011"), "neon rain");
        assert_eq!(
            norm_title("Get Lucky (feat. Pharrell Williams)"),
            "get lucky"
        );
        assert_eq!(norm_title("Get Lucky feat. Pharrell"), "get lucky");
        assert_eq!(norm_title("Ça Va [2019]"), "ca va");
        assert_eq!(norm_title("Iron Gate (Live)"), "iron gate live");
        assert_ne!(norm_title("Iron Gate (Live)"), norm_title("Iron Gate"));
        assert_ne!(norm_title("Song (Remix)"), norm_title("Song"));
    }

    #[test]
    fn matches_one_track_within_three_seconds() {
        let l = lib(vec![
            track(1, "Neon Rain", "Aurora Lines", 200),
            track(2, "Low Orbit", "Aurora Lines", 180),
        ]);
        assert_eq!(
            find(&l, "Neon Rain (Remastered)", "Aurora Lines", 202_500),
            Some(1)
        );
        assert_eq!(find(&l, "Déjà vu", "Aurora Lines", 200_000), None);
        // 3.5 s off: no.
        assert_eq!(find(&l, "Neon Rain", "Aurora Lines", 203_500), None);
        // Wrong artist: no.
        assert_eq!(find(&l, "Neon Rain", "Someone Else", 200_000), None);
        // Unknown duration: no.
        assert_eq!(find(&l, "Neon Rain", "Aurora Lines", 0), None);
    }

    #[test]
    fn featured_artists_and_accents_still_match() {
        let l = lib(vec![track(7, "Déjà Vu", "Déjà Vu Collective", 240)]);
        assert_eq!(
            find(
                &l,
                "Deja Vu (feat. Someone)",
                "Deja Vu Collective & Someone",
                241_000
            ),
            Some(7)
        );
    }

    #[test]
    fn three_seconds_is_the_limit() {
        let l = lib(vec![track(1, "Edge", "Band", 100)]);
        assert_eq!(
            find(&l, "Edge", "Band", 103_000),
            Some(1),
            "exactly 3 s off matches"
        );
        assert_eq!(find(&l, "Edge", "Band", 97_000), Some(1));
        assert_eq!(
            find(&l, "Edge", "Band", 103_001),
            None,
            "a millisecond more does not"
        );
    }

    #[test]
    fn two_candidates_mean_no_match() {
        let l = lib(vec![
            track(1, "Intro", "Band", 60),
            track(2, "Intro", "Band", 61),
        ]);
        assert_eq!(find(&l, "Intro", "Band", 60_000), None);
    }
}
