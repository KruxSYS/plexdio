//! The YouTube Music tab, drawn with the same widgets as the Plex library: shelves of cards on
//! Home, a track table for songs and search results, card grids for albums, artists and
//! playlists. Albums, artists and playlists open in the ordinary detail pages (negative ids).
//!
//! The page data comes from the app ([`YtPages`]): this module only draws it and asks for
//! things through [`UiAction`]s.

use super::common::{
    card_grid, card_row, plural, track_list, track_table, CardItem, Route, TableOpts, UiAction,
    ViewCtx, YtTab,
};
use super::library::{hrow, tab_button};
use crate::library_model::{Id, LibraryModel};
use crate::ui::theme;
use crate::ytm::catalog::{Entry, PageView, LIKED};
use egui::RichText;
use std::collections::HashMap;

/// A YouTube page as the app has it.
#[derive(Debug, Clone)]
pub enum PageState {
    Loading,
    Ready(PageView),
    Failed(String),
}

/// Browse ids of the tab's pages.
pub const HOME: &str = "FEmusic_home";
pub const LIKED_SONGS: &str = "FEmusic_liked_videos";
pub const LIB_ALBUMS: &str = "FEmusic_liked_albums";
pub const LIB_ARTISTS: &str = "FEmusic_library_corpus_track_artists";
pub const LIB_PLAYLISTS: &str = "FEmusic_liked_playlists";

/// The page key of a tab.
pub fn tab_key(tab: YtTab) -> &'static str {
    match tab {
        YtTab::Home => HOME,
        YtTab::Songs => LIKED_SONGS,
        YtTab::Albums => LIB_ALBUMS,
        YtTab::Artists => LIB_ARTISTS,
        YtTab::Playlists => LIB_PLAYLISTS,
    }
}

/// The page key of a search.
pub fn search_key(query: &str) -> String {
    format!("search:{}", query.trim())
}

/// What the tab needs from the app for one frame.
pub struct YtPages<'a> {
    pub pages: &'a HashMap<String, PageState>,
    /// Signed in (or the sign-in is being checked): the library tabs can load.
    pub signed_in: bool,
    /// The search box text.
    pub search: &'a mut String,
    /// The search being shown (instead of the sub-tab), if any.
    pub query: Option<&'a str>,
}

pub fn youtube_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, tab: YtTab, p: YtPages) {
    let touch = ctx.is_touch();
    hrow(ui, |ui| {
        if !touch {
            ui.heading("YouTube Music");
            ui.add_space(16.0);
        }
        for (t, label) in [
            (YtTab::Home, "Home"),
            (YtTab::Songs, "Songs"),
            (YtTab::Albums, "Albums"),
            (YtTab::Artists, "Artists"),
            (YtTab::Playlists, "Playlists"),
        ] {
            // A tab click also leaves a search.
            if tab_button(
                ui,
                if p.query.is_some() { None } else { Some(tab) },
                Some(t),
                label,
            ) && (t != tab || p.query.is_some())
            {
                ctx.actions.push(UiAction::YtSearch(String::new()));
                ctx.actions.push(UiAction::Navigate(Route::YouTube(t)));
            }
        }
    });
    ui.add_space(6.0);
    hrow(ui, |ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(p.search)
                .min_size(egui::vec2(0.0, crate::ui::layout::target(ui, 0.0)))
                .hint_text("Search YouTube Music")
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(280.0)
                .margin(egui::Margin::symmetric(10, 6)),
        );
        if resp.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && !p.search.trim().is_empty()
        {
            ctx.actions
                .push(UiAction::YtSearch(p.search.trim().to_string()));
        }
        if p.query.is_some()
            && crate::ui::icons::button(ui, crate::ui::icons::Icon::Close, 18.0, false)
                .on_hover_text("Clear the search")
                .clicked()
        {
            ctx.actions.push(UiAction::YtSearch(String::new()));
        }
    });
    ui.add_space(8.0);

    if let Some(q) = p.query {
        let key = search_key(q);
        if let Some(view) = ready(ui, ctx, p.pages, &key) {
            ui.label(RichText::new(format!("Results for “{q}”")).color(theme::TEXT_DIM));
            ui.add_space(4.0);
            shelves(ui, ctx, &search_groups(view), "ytm-search", true);
        }
        return;
    }
    let lib = ctx.lib;
    if tab != YtTab::Home && !p.signed_in {
        sign_in_prompt(ui, ctx, tab);
        return;
    }
    let key = tab_key(tab);
    let Some(view) = ready(ui, ctx, p.pages, key) else {
        return;
    };
    match tab {
        YtTab::Home => shelves(ui, ctx, view, "ytm-home", false),
        YtTab::Songs => {
            // All liked songs, including the pages fetched after the first.
            let ids: Vec<Id> = lib
                .playlist(crate::ytm::catalog::raw_id(LIKED))
                .map(|pl| pl.items.clone())
                .unwrap_or_else(|| view.songs());
            ui.label(
                RichText::new(plural(ids.len(), "liked song", "liked songs"))
                    .small()
                    .color(theme::TEXT_DIM),
            );
            if ids.is_empty() {
                ui.label(
                    RichText::new("Songs you like on YouTube Music show up here.")
                        .color(theme::TEXT_DIM),
                );
                return;
            }
            track_table(
                ui,
                ctx,
                &ids,
                TableOpts {
                    album: true,
                    artist: true,
                    track_numbers: false,
                    art: true,
                    playlist: None,
                },
                "ytm-songs",
            );
        }
        YtTab::Albums | YtTab::Artists | YtTab::Playlists => {
            let entries: Vec<Entry> = view
                .sections
                .iter()
                .flat_map(|s| s.entries.iter().copied())
                .filter(|e| {
                    matches!(
                        (tab, e),
                        (YtTab::Albums, Entry::Album(_))
                            | (YtTab::Artists, Entry::Artist(_))
                            | (YtTab::Playlists, Entry::Playlist(_))
                    )
                })
                .collect();
            let noun = match tab {
                YtTab::Albums => ("album", "albums"),
                YtTab::Artists => ("artist", "artists"),
                _ => ("playlist", "playlists"),
            };
            ui.label(
                RichText::new(plural(entries.len(), noun.0, noun.1))
                    .small()
                    .color(theme::TEXT_DIM),
            );
            let cards: Vec<Card> = entries.iter().filter_map(|e| Card::of(lib, *e)).collect();
            let mut open = None;
            card_grid(
                ui,
                ctx.art,
                cards.len(),
                tab == YtTab::Artists,
                &format!("ytm-grid-{tab:?}"),
                |i| cards[i].item(),
                |i, r| {
                    if r.clicked() {
                        open = Some(cards[i].entry);
                    }
                },
            );
            if let Some(e) = open {
                open_entry(ctx, e, &[]);
            }
        }
    }
}

/// The page when it is ready; otherwise draws its loading or error state.
fn ready<'v>(
    ui: &mut egui::Ui,
    ctx: &mut ViewCtx,
    pages: &'v HashMap<String, PageState>,
    key: &str,
) -> Option<&'v PageView> {
    match pages.get(key) {
        Some(PageState::Ready(v)) => Some(v),
        Some(PageState::Failed(e)) => {
            failed(ui, ctx, key, e);
            None
        }
        _ => {
            loading(ui);
            None
        }
    }
}

pub fn loading(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        theme::spinner(ui, 16.0);
        ui.label(RichText::new("Loading from YouTube Music…").color(theme::TEXT_DIM));
    });
}

pub fn failed(ui: &mut egui::Ui, ctx: &mut ViewCtx, key: &str, error: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("Couldn't load this from YouTube Music: {error}"))
                .color(theme::ERROR),
        );
        if theme::link(ui, "Try again").clicked() {
            ctx.actions.push(UiAction::YtRetry(key.to_string()));
        }
    });
}

fn sign_in_prompt(ui: &mut egui::Ui, ctx: &mut ViewCtx, tab: YtTab) {
    let what = match tab {
        YtTab::Songs => "your liked songs",
        YtTab::Albums => "the albums in your library",
        YtTab::Artists => "the artists in your library",
        _ => "your playlists",
    };
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new("Sign in to YouTube Music")
                .size(18.0)
                .strong(),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "Sign in to see {what}. Home and search work without an account."
            ))
            .color(theme::TEXT_DIM),
        );
        ui.add_space(10.0);
        if theme::primary_button(ui, "Sign in").clicked() {
            ctx.actions.push(UiAction::YtSignIn);
        }
    });
}

/// A card for an entry, with its own strings.
struct Card {
    entry: Entry,
    thumb: Option<String>,
    title: String,
    subtitle: String,
}

impl Card {
    fn of(lib: &LibraryModel, e: Entry) -> Option<Card> {
        let (thumb, title, subtitle) = match e {
            Entry::Song(id) => {
                let t = lib.track(id)?;
                (
                    t.thumb.as_deref().map(str::to_string),
                    t.title.to_string(),
                    t.artist.to_string(),
                )
            }
            Entry::Album(id) => {
                let a = lib.album(id)?;
                let sub = match (a.artist.is_empty(), a.year) {
                    (false, y) if y > 0 => format!("{} · {y}", a.artist),
                    (false, _) => a.artist.to_string(),
                    (true, y) if y > 0 => format!("Album · {y}"),
                    _ => "Album".into(),
                };
                (
                    a.thumb.as_deref().map(str::to_string),
                    a.title.to_string(),
                    sub,
                )
            }
            Entry::Artist(id) => {
                let a = lib.artist(id)?;
                (
                    a.thumb.as_deref().map(str::to_string),
                    a.title.to_string(),
                    "Artist".into(),
                )
            }
            Entry::Playlist(id) => {
                let p = lib.playlist(id)?;
                let sub = if p.leaf_count > 0 {
                    plural(p.leaf_count as usize, "song", "songs")
                } else {
                    "Playlist".into()
                };
                (
                    p.composite.as_deref().map(str::to_string),
                    p.title.to_string(),
                    sub,
                )
            }
        };
        Some(Card {
            entry: e,
            thumb,
            title,
            subtitle,
        })
    }

    fn item(&self) -> CardItem<'_> {
        CardItem {
            badge: None,
            thumb: self.thumb.as_deref(),
            title: &self.title,
            subtitle: &self.subtitle,
            seed: &self.title,
        }
    }
}

/// Open an album/artist/playlist, or play a song card (from `songs`, the shelf's songs).
fn open_entry(ctx: &mut ViewCtx, e: Entry, songs: &[Id]) {
    match e {
        Entry::Song(id) => {
            let start = songs.iter().position(|s| *s == id).unwrap_or(0);
            let ids = if songs.is_empty() {
                vec![id]
            } else {
                songs.to_vec()
            };
            ctx.actions.push(UiAction::Play(ids, start));
        }
        Entry::Album(id) => ctx.actions.push(UiAction::Navigate(Route::Album(id))),
        Entry::Artist(id) => ctx.actions.push(UiAction::Navigate(Route::Artist(id))),
        Entry::Playlist(id) => ctx.actions.push(UiAction::Navigate(Route::Playlist(id))),
    }
}

/// The YouTube Music section of the Plex Home page: the first cards of YouTube Music's Home
/// (quick picks and the shelves after it). Nothing while it loads; one quiet line if it failed.
/// A click does what it does in the YouTube Music tab.
pub fn home_section(ui: &mut egui::Ui, ctx: &mut ViewCtx, state: Option<&PageState>) {
    const MAX: usize = 12;
    let view = match state {
        Some(PageState::Ready(v)) => v,
        Some(PageState::Failed(_)) => {
            super::common::section(ui, "YouTube Music");
            ui.label(RichText::new("YouTube Music couldn't load right now.").size(12.0).color(theme::TEXT_DIM));
            return;
        }
        _ => return,
    };
    let lib = ctx.lib;
    // Each card with the songs of its shelf, so a song card plays on through its shelf.
    let mut cards: Vec<(Card, usize)> = Vec::new();
    let shelf_songs: Vec<Vec<Id>> = view.sections.iter().map(|s| s.songs()).collect();
    'outer: for (si, s) in view.sections.iter().enumerate() {
        for e in &s.entries {
            if cards.len() >= MAX {
                break 'outer;
            }
            if let Some(c) = Card::of(lib, *e) {
                cards.push((c, si));
            }
        }
    }
    if cards.is_empty() {
        return;
    }
    super::common::section(ui, "YouTube Music");
    let mut open = None;
    card_row(
        ui,
        ctx.art,
        cards.len(),
        false,
        "home-ytm",
        |i| cards[i].0.item(),
        |i, r| {
            if r.clicked() {
                open = Some(i);
            }
        },
    );
    if let Some(i) = open {
        let (c, si) = &cards[i];
        open_entry(ctx, c.entry, &shelf_songs[*si]);
    }
}

/// A page of shelves. Home shows every shelf as a row of cards; search shows songs as a track
/// list and the rest as card rows.
/// Search results in Plexdio's order. YouTube returns one ranked, untitled list mixing songs,
/// videos, albums, artists and playlists; here they are the top result, then all songs as one
/// list, then albums, artists and playlists, each in YouTube's order.
pub fn search_groups(view: &PageView) -> PageView {
    use crate::ytm::catalog::SectionView;
    let (mut top, mut songs, mut albums, mut artists, mut playlists) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for s in &view.sections {
        let is_top = s.title == "Top result";
        for e in &s.entries {
            let list = match e {
                Entry::Song(_) => &mut songs,
                _ if is_top => &mut top,
                Entry::Album(_) => &mut albums,
                Entry::Artist(_) => &mut artists,
                Entry::Playlist(_) => &mut playlists,
            };
            if !list.contains(e) {
                list.push(*e);
            }
        }
    }
    let sections = [
        ("Top result", top),
        ("Songs", songs),
        ("Albums", albums),
        ("Artists", artists),
        ("Playlists", playlists),
    ]
    .into_iter()
    .filter(|(_, e)| !e.is_empty())
    .map(|(t, entries)| SectionView {
        title: t.to_string(),
        entries,
    })
    .collect();
    PageView {
        sections,
        continuation: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_results_are_grouped_by_kind() {
        let path = format!(
            "{}/tests/fixtures/ytm/search_bones.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let page = crate::ytm::parse::page(&v);
        let mut cat = crate::ytm::catalog::ExtCatalog::default();
        let grouped = search_groups(&cat.ingest("search:bones", &page));
        let titles: Vec<&str> = grouped.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles.first(), Some(&"Top result"));
        assert!(
            titles.contains(&"Songs") && titles.contains(&"Playlists"),
            "{titles:?}"
        );
        for s in &grouped.sections {
            match s.title.as_str() {
                "Songs" => assert!(
                    s.entries.len() >= 10 && s.entries.iter().all(|e| matches!(e, Entry::Song(_)))
                ),
                "Playlists" => assert!(s.entries.iter().all(|e| matches!(e, Entry::Playlist(_)))),
                "Albums" => assert!(s.entries.iter().all(|e| matches!(e, Entry::Album(_)))),
                "Artists" => assert!(s.entries.iter().all(|e| matches!(e, Entry::Artist(_)))),
                _ => {}
            }
        }
    }
}

fn shelves(ui: &mut egui::Ui, ctx: &mut ViewCtx, view: &PageView, salt: &str, songs_as_list: bool) {
    let lib = ctx.lib;
    if view.sections.iter().all(|s| s.entries.is_empty()) {
        ui.label(RichText::new("Nothing found.").color(theme::TEXT_DIM));
        return;
    }
    let mut open: Option<(Entry, Vec<Id>)> = None;
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (si, s) in view.sections.iter().enumerate() {
                if s.entries.is_empty() {
                    continue;
                }
                let songs = s.songs();
                ui.add_space(6.0);
                if !s.title.is_empty() {
                    ui.label(RichText::new(&s.title).size(18.0).strong());
                    ui.add_space(6.0);
                }
                if songs_as_list && songs.len() == s.entries.len() {
                    let rows = songs.len().min(20);
                    track_list(
                        ui,
                        ctx,
                        &songs,
                        TableOpts {
                            album: true,
                            artist: true,
                            track_numbers: false,
                            art: true,
                            playlist: None,
                        },
                        rows,
                        &format!("{salt}-songs-{si}"),
                    );
                    continue;
                }
                let cards: Vec<Card> = s.entries.iter().filter_map(|e| Card::of(lib, *e)).collect();
                let round =
                    !cards.is_empty() && cards.iter().all(|c| matches!(c.entry, Entry::Artist(_)));
                card_row(
                    ui,
                    ctx.art,
                    cards.len(),
                    round,
                    &format!("{salt}-row-{si}"),
                    |i| cards[i].item(),
                    |i, r| {
                        if r.clicked() {
                            open = Some((cards[i].entry, songs.clone()));
                        }
                    },
                );
            }
            ui.add_space(12.0);
        });
    if let Some((e, songs)) = open {
        open_entry(ctx, e, &songs);
    }
}
