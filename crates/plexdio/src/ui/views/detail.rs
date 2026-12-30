//! Artist, album, playlist and genre pages, plus Home.

use super::common::*;
use crate::library_model::Id;
use crate::ui::art::Shape;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use egui::RichText;
use std::sync::Arc;

/// Contents of a detail page's header.
struct Hero<'a> {
    thumb: Option<&'a str>,
    seed: &'a str,
    round: bool,
    kind: &'a str,
    title: &'a str,
    sub: &'a str,
}

/// Big header: art on the left, kind/title/subtitle on the right.
fn hero(ui: &mut egui::Ui, ctx: &mut ViewCtx, h: Hero) {
    if ctx.is_touch() && ui.available_width() < 600.0 {
        // Touch on a phone in portrait: stacked and centred: art, then kind, title and subtitle.
        ui.vertical_centered(|ui| {
            let side = (ui.available_width() - 64.0).clamp(120.0, 240.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
            ctx.art.paint(ui, rect, h.thumb, h.seed, if h.round { Shape::Circle } else { Shape::Rounded(theme::RADIUS_U8) });
            ui.add_space(12.0);
            ui.label(RichText::new(h.kind).small().strong().color(theme::TEXT_DIM));
            ui.add(egui::Label::new(RichText::new(h.title).size(26.0).strong()).wrap());
            ui.add(egui::Label::new(RichText::new(h.sub).color(theme::TEXT_DIM)).wrap());
        });
        ui.add_space(8.0);
        return;
    }
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(180.0, 180.0), egui::Sense::hover());
        ctx.art.paint(ui, rect, h.thumb, h.seed, if h.round { Shape::Circle } else { Shape::Rounded(theme::RADIUS_U8) });
        ui.add_space(18.0);
        ui.vertical(|ui| {
            ui.add_space(40.0);
            ui.label(RichText::new(h.kind).small().strong().color(theme::TEXT_DIM));
            ui.label(RichText::new(h.title).size(34.0).strong());
            ui.add_space(4.0);
            ui.label(RichText::new(h.sub).color(theme::TEXT_DIM));
        });
    });
    ui.add_space(12.0);
}

/// A description (artist bio, album review) shortened to `rows` lines with a "Read more" link
/// that expands it in place.
fn about(ui: &mut egui::Ui, text: &str, rows: usize, salt: impl std::hash::Hash + std::fmt::Debug) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let id = ui.make_persistent_id(("about", salt));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let width = ui.available_width().min(760.0);
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(egui::FontId::proportional(14.0), theme::TEXT_DIM));
    job.wrap.max_width = width;
    if !open {
        job.wrap.max_rows = rows;
        job.wrap.overflow_character = Some('…');
    }
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.label(galley);
    if (elided || open) && theme::link(ui, RichText::new(if open { "Show less" } else { "Read more" }).size(13.0).strong()).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
}

pub fn album_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, id: Id) {
    let lib = ctx.lib;
    let Some(a) = lib.album(id) else {
        ui.label(RichText::new("This album is no longer in the library.").color(theme::TEXT_DIM));
        return;
    };
    let ids = lib.album_track_ids(id);
    let total: u64 = ids.iter().filter_map(|t| lib.track(*t)).map(|t| t.duration_ms as u64).sum();
    let year = if a.year > 0 { format!("{} · ", a.year) } else { String::new() };
    let sub = format!("{}{}{} tracks · {}", year, a.genre.as_deref().map(|g| format!("{g} · ")).unwrap_or_default(), ids.len(), fmt_long_duration(total));
    let kind = if crate::ytm::catalog::is_yt(id) { "YOUTUBE MUSIC ALBUM" } else { "ALBUM" };
    hero(ui, ctx, Hero { thumb: a.thumb.as_deref(), seed: &a.title, round: false, kind, title: &a.title, sub: &sub });
    let artist_id = a.artist_id;
    ui.horizontal(|ui| {
        if lib.artist(artist_id).is_some() {
            if theme::link(ui, RichText::new(&*a.artist).size(15.0).strong()).clicked() {
                ctx.actions.push(UiAction::Navigate(Route::Artist(artist_id)));
            }
        } else {
            ui.label(RichText::new(&*a.artist).size(15.0).strong());
        }
    });
    if let Some(summary) = a.summary.as_deref() {
        ui.add_space(4.0);
        about(ui, summary, 2, ("album", id));
    }
    ui.add_space(8.0);
    let yt = crate::ytm::catalog::is_yt(id);
    ui.horizontal(|ui| {
        // YouTube Music albums: no radio or offline download (Plex features).
        play_buttons(ui, ctx, &ids, (!yt).then_some(RadioSeed::Album(id)));
        if !yt {
            download_button(ui, ctx, vec![(crate::cache::offline::PinKind::Album, id)], &ids);
        }
    });
    ui.add_space(8.0);
    track_table(ui, ctx, &ids, TableOpts { album: false, artist: true, track_numbers: true, art: false, playlist: None }, "album-tracks");
}

pub fn artist_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, id: Id) {
    let lib = ctx.lib;
    let Some(a) = lib.artist(id) else {
        ui.label(RichText::new("This artist is no longer in the library.").color(theme::TEXT_DIM));
        return;
    };
    let yt = crate::ytm::catalog::is_yt(id);
    // Album ids: the Plex index keeps positions in `lib.albums`; YouTube artists list theirs.
    let albums: Vec<Id> = if yt {
        lib.ext.artist_albums.get(&id).cloned().unwrap_or_default()
    } else {
        lib.artist_albums.get(&id).map(|v| v.iter().map(|&i| lib.albums[i].id).collect()).unwrap_or_default()
    };
    let albums: Vec<&crate::library_model::Album> = albums.iter().filter_map(|a| lib.album(*a)).collect();
    let ids = lib.artist_track_ids(id);
    let noun = if yt { ("top song", "top songs") } else { ("track", "tracks") };
    let sub = format!("{}{} · {}", a.genre.as_deref().map(|g| format!("{g} · ")).unwrap_or_default(), plural(albums.len(), "album", "albums"), plural(ids.len(), noun.0, noun.1));
    let mut open = None;
    let mut open_artist = None;
    // One scroll area for the whole page (like Spotify), so Discography is reachable in small
    // windows instead of being squeezed into whatever height is left.
    egui::ScrollArea::vertical().id_salt(("artist-page", id)).auto_shrink([false, false]).show(ui, |ui| {
        let kind = if yt { "YOUTUBE MUSIC ARTIST" } else { "ARTIST" };
        hero(ui, ctx, Hero { thumb: a.thumb.as_deref(), seed: &a.title, round: true, kind, title: &a.title, sub: &sub });
        play_buttons(ui, ctx, &ids, (!yt).then_some(RadioSeed::Artist(id)));
        ui.add_space(10.0);
        // Popular: most played tracks of the artist.
        let mut top: Vec<Id> = ids.clone();
        // YouTube lists its top songs in order already.
        if !yt {
            top.sort_by_key(|t| std::cmp::Reverse(lib.track(*t).map(|t| t.view_count).unwrap_or(0)));
        }
        top.truncate(5);
        ui.label(RichText::new("Popular").size(18.0).strong());
        track_list(ui, ctx, &top, TableOpts { album: true, artist: false, track_numbers: false, art: true, playlist: None }, top.len(), "artist-popular");
        ui.add_space(10.0);
        ui.label(RichText::new("Discography").size(18.0).strong());
        ui.add_space(6.0);
        let subs: Vec<String> = albums.iter().map(|al| if al.year > 0 { al.year.to_string() } else { "Album".into() }).collect();
        card_grid_inline(
            ui,
            ctx.art,
            albums.len(),
            false,
            |i| {
                let al = albums[i];
                CardItem { badge: None, thumb: al.thumb.as_deref(), title: &al.title, subtitle: &subs[i], seed: &al.title }
            },
            |i, r| {
                if r.clicked() {
                    open = Some(albums[i].id);
                }
            },
        );
        // "Fans also like": hidden until the lookup is done, and when nothing matches.
        let similar: Vec<&crate::library_model::Artist> =
            ctx.similar.get(&id).map(|ids| ids.iter().filter_map(|s| lib.artist(*s)).collect()).unwrap_or_default();
        if !similar.is_empty() {
            ui.add_space(10.0);
            ui.label(RichText::new("Fans also like").size(18.0).strong());
            ui.add_space(6.0);
            card_row(
                ui,
                ctx.art,
                similar.len(),
                true,
                "artist-similar",
                |i| CardItem { badge: None, thumb: similar[i].thumb.as_deref(), title: &similar[i].title, subtitle: "Artist", seed: &similar[i].title },
                |i, r| {
                    if r.clicked() {
                        open_artist = Some(similar[i].id);
                    }
                },
            );
        }
        if let Some(bio) = a.summary.as_deref().filter(|b| !b.trim().is_empty()) {
            ui.add_space(10.0);
            ui.label(RichText::new("About").size(18.0).strong());
            ui.add_space(4.0);
            about(ui, bio, 3, ("artist", id));
            ui.add_space(10.0);
        }
    });
    if let Some(a) = open_artist {
        ctx.actions.push(UiAction::Navigate(Route::Artist(a)));
    }
    if let Some(id) = open {
        ctx.actions.push(UiAction::Navigate(Route::Album(id)));
    }
}

pub fn playlist_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, id: Id) {
    let lib = ctx.lib;
    let Some(p) = lib.playlist(id) else {
        ui.label(RichText::new("This playlist no longer exists.").color(theme::TEXT_DIM));
        return;
    };
    // Plex entries and this device's YouTube entries, merged (the table rows, and what Play
    // queues).
    let rows = crate::ytm::overlay::visible(lib, p, ctx.overlay);
    let ids: Vec<Id> = crate::ytm::overlay::row_ids(p, ctx.overlay, &rows);
    let total: u64 = ids.iter().filter_map(|t| lib.track(*t)).map(|t| t.duration_ms as u64).sum();
    let yt = crate::ytm::catalog::is_yt(id);
    let local = lib.local_view(id);
    let kind_label = if yt {
        "YouTube Music · ".to_string()
    } else if local.is_some() {
        format!("{ON_THIS_DEVICE} · ")
    } else if p.smart {
        "Smart playlist · ".to_string()
    } else {
        String::new()
    };
    let sub = format!("{kind_label}{} · {}", plural(ids.len(), "track", "tracks"), fmt_long_duration(total));
    hero(ui, ctx, Hero { thumb: p.composite.as_deref(), seed: &p.title, round: false, kind: "PLAYLIST", title: &p.title, sub: &sub });
    if ctx.is_touch() {
        // Touch: the buttons wrap, ⋮ opens a sheet, and Edit turns on remove buttons and drag handles.
        let editing = ctx.editing() == Some(id);
        ui.horizontal_wrapped(|ui| {
            play_buttons_of(ui, ctx, &ids, None, yt.then_some(id));
            if !yt {
                download_button(ui, ctx, vec![(crate::cache::offline::PinKind::Playlist, id)], &ids);
            }
            if !p.smart {
                if icons::button(ui, Icon::More, 26.0, false).clicked() {
                    ctx.open_sheet(MenuSheet::Playlist(id));
                }
                if !ids.is_empty() {
                    let label = if editing { "Done" } else { "Edit" };
                    let clicked = if editing { theme::primary_button(ui, label).clicked() } else { theme::secondary_button(ui, label).clicked() };
                    if clicked {
                        if let Some(t) = ctx.touch.as_deref_mut() {
                            t.edit = if editing { None } else { Some(id) };
                        }
                        ctx.selection.clear();
                    }
                }
            }
        });
    } else { ui.horizontal(|ui| {
        play_buttons_of(ui, ctx, &ids, None, yt.then_some(id));
        if !yt {
            download_button(ui, ctx, vec![(crate::cache::offline::PinKind::Playlist, id)], &ids);
        }
        if !p.smart {
            let more = icons::button(ui, Icon::More, 30.0, false).on_hover_text("More options");
            egui::Popup::menu(&more).show(|ui| {
                ui.set_min_width(160.0);
                if ui.button("Rename…").clicked() {
                    ctx.actions.push(UiAction::RenamePlaylist(id));
                    ui.close();
                }
                if ui.button("Delete playlist…").clicked() {
                    ctx.actions.push(UiAction::DeletePlaylist(id));
                    ui.close();
                }
            });
        }
    }); }
    ui.add_space(8.0);
    if let Some(text) = local.and_then(|v| v.hidden.describe()) {
        ui.add(egui::Label::new(RichText::new(text).color(theme::TEXT_DIM)).wrap());
        ui.add_space(6.0);
        if ids.is_empty() {
            ui.label(RichText::new("They are still in the playlist and come back once they can be shown.").color(theme::TEXT_DIM));
            return;
        }
    }
    if ids.is_empty() && !p.smart {
        let menu = if ctx.is_touch() { "•••" } else { "right-click" };
        let how = format!("“Add to playlist” in a song's {menu} menu");
        if local.is_some() {
            let text = format!("This playlist is empty. Add songs with {how}, or a whole album or playlist with the + on its page. Plex and YouTube Music songs can be mixed.");
            ui.add(egui::Label::new(RichText::new(text).color(theme::TEXT_DIM)).wrap());
            return;
        }
        ui.label(RichText::new(format!("This playlist is empty. Add songs with {how}.")).color(theme::TEXT_DIM));
        return;
    }
    let playlist = (!p.smart).then_some(id);
    track_table(ui, ctx, &ids, TableOpts { album: true, artist: true, track_numbers: false, art: true, playlist }, "playlist-tracks");
    if let Some(pl) = playlist {
        end_playlist_drag(ui, pl);
    }
}

pub fn mix_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, key: &str) {
    let lib = ctx.lib;
    let Some(m) = ctx.mixes.get(key) else {
        ui.label(RichText::new("This mix is not available any more.").color(theme::TEXT_DIM));
        return;
    };
    let ids: Vec<Id> = m.ids.iter().copied().filter(|t| lib.track(*t).is_some()).collect();
    let total: u64 = ids.iter().filter_map(|t| lib.track(*t)).map(|t| t.duration_ms as u64).sum();
    let sub = format!("{} · {} tracks · {}", m.description, ids.len(), fmt_long_duration(total));
    let thumb = ids.first().and_then(|t| lib.track(*t)).and_then(|t| t.thumb.as_deref());
    hero(ui, ctx, Hero { thumb, seed: &m.title, round: false, kind: "MIX", title: &m.title, sub: &sub });
    ui.horizontal(|ui| {
        play_buttons(ui, ctx, &ids, None);
        // A mix changes over time, so its current songs are kept one by one.
        let pins = ids.iter().map(|t| (crate::cache::offline::PinKind::Track, *t)).collect();
        download_button(ui, ctx, pins, &ids);
    });
    ui.add_space(8.0);
    track_table(ui, ctx, &ids, TableOpts { album: true, artist: true, track_numbers: false, art: true, playlist: None }, "mix-tracks");
}

pub fn radio_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, station: Option<&RadioStation>) {
    let Some(st) = station else {
        ui.label(RichText::new("No radio station yet. Start one from a track, album or artist.").color(theme::TEXT_DIM));
        return;
    };
    let lib = ctx.lib;
    let ids: Vec<Id> = st.ids.iter().copied().filter(|t| lib.track(*t).is_some()).collect();
    let total: u64 = ids.iter().filter_map(|t| lib.track(*t)).map(|t| t.duration_ms as u64).sum();
    // "With A, B and C" from the first distinct artists, like Spotify's radio header.
    let mut artists: Vec<&str> = Vec::new();
    for t in ids.iter().filter_map(|t| lib.track(*t)) {
        let a = t.display_artist();
        if !artists.contains(&a) {
            artists.push(a);
            if artists.len() == 3 {
                break;
            }
        }
    }
    let with = match artists.as_slice() {
        [] => String::new(),
        [a] => format!("With {a} · "),
        [a, b] => format!("With {a} and {b} · "),
        [a, b, c, ..] => format!("With {a}, {b}, {c} and more · "),
    };
    let sub = if st.loading { "Finding similar tracks…".to_string() } else { format!("{with}{} tracks · {}", ids.len(), fmt_long_duration(total)) };
    let title = format!("{} Radio", st.name);
    hero(ui, ctx, Hero { thumb: st.thumb.as_deref(), seed: &st.name, round: st.round, kind: "RADIO", title: &title, sub: &sub });
    if st.loading {
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0);
            ui.label(RichText::new("Building your station…").color(theme::TEXT_DIM));
        });
        return;
    }
    play_buttons(ui, ctx, &ids, None);
    ui.add_space(8.0);
    track_table(ui, ctx, &ids, TableOpts { album: true, artist: true, track_numbers: false, art: true, playlist: None }, "radio-tracks");
}

pub fn genre_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, genre: &Arc<str>) {
    let lib = ctx.lib;
    let albums: Vec<usize> = (0..lib.albums.len()).filter(|&i| lib.albums[i].genre.as_deref() == Some(&**genre)).collect();
    let ids: Vec<Id> = albums.iter().flat_map(|&i| lib.album_track_ids(lib.albums[i].id)).collect();
    ui.label(RichText::new("GENRE").small().strong().color(theme::TEXT_DIM));
    ui.label(RichText::new(&**genre).size(34.0).strong());
    ui.label(RichText::new(format!("{} albums · {} tracks", albums.len(), ids.len())).color(theme::TEXT_DIM));
    ui.add_space(8.0);
    play_buttons(ui, ctx, &ids, None);
    ui.add_space(8.0);
    let mut open = None;
    card_grid(
        ui,
        ctx.art,
        albums.len(),
        false,
        "genre-albums",
        |i| {
            let a = &lib.albums[albums[i]];
            CardItem { badge: None, thumb: a.thumb.as_deref(), title: &a.title, subtitle: &a.artist, seed: &a.title }
        },
        |i, r| {
            if r.clicked() {
                open = Some(lib.albums[albums[i]].id);
            }
        },
    );
    if let Some(id) = open {
        ctx.actions.push(UiAction::Navigate(Route::Album(id)));
    }
}

/// `yt_home`: YouTube Music's Home page while YouTube Music is on (its section follows the mixes).
pub fn home_view(ui: &mut egui::Ui, ctx: &mut ViewCtx, greeting: &str, yt_home: Option<&super::youtube::PageState>) {
    let lib = ctx.lib;
    egui::ScrollArea::vertical().id_salt("home").auto_shrink([false, false]).show(ui, |ui| {
        ui.label(RichText::new(greeting).size(28.0).strong());
        ui.label(
            RichText::new(format!(
                "{} · {} · {} · {}",
                plural(lib.artists.len(), "artist", "artists"),
                plural(lib.albums.len(), "album", "albums"),
                plural(lib.tracks.len(), "track", "tracks"),
                plural(lib.playlists.len() + lib.local.len(), "playlist", "playlists")
            ))
            .color(theme::TEXT_DIM),
        );

        section(ui, "Recently added");
        let recent = lib.recently_added_albums(12);
        let mut open = None;
        card_row(
            ui,
            ctx.art,
            recent.len(),
            false,
            "home-recent",
            |i| {
                let a = &lib.albums[recent[i]];
                CardItem { badge: None, thumb: a.thumb.as_deref(), title: &a.title, subtitle: &a.artist, seed: &a.title }
            },
            |i, r| {
                if r.clicked() {
                    open = Some(Route::Album(lib.albums[recent[i]].id));
                }
            },
        );

        // One card per mix; clicking one opens it as a playlist-like page.
        let mixes = &ctx.mixes.list;
        if !mixes.is_empty() {
            section(ui, "Made for you");
            let subs: Vec<String> = mixes.iter().map(|m| plural(m.ids.len(), "track", "tracks")).collect();
            card_row(
                ui,
                ctx.art,
                mixes.len(),
                false,
                "home-mixes",
                |i| {
                    let m = &mixes[i];
                    let first = lib.track(m.ids[0]);
                    CardItem { badge: None, thumb: first.and_then(|t| t.thumb.as_deref()), title: &m.title, subtitle: &subs[i], seed: &m.title }
                },
                |i, r| {
                    if r.clicked() {
                        open = Some(Route::Mix(mixes[i].key.clone()));
                    }
                },
            );
        }

        if yt_home.is_some() {
            super::youtube::home_section(ui, ctx, yt_home);
        }

        // Those on this device, then the server's.
        let playlists: Vec<_> = lib.local.iter().map(|v| &v.playlist).take(12).chain(lib.playlists.iter().take(12)).collect();
        if !playlists.is_empty() {
            section(ui, "Your playlists");
            card_row(
                ui,
                ctx.art,
                playlists.len(),
                false,
                "home-playlists",
                |i| {
                    let p = playlists[i];
                    CardItem { badge: playlist_badge(p), thumb: p.composite.as_deref(), title: &p.title, subtitle: "Playlist", seed: &p.title }
                },
                |i, r| {
                    if r.clicked() {
                        open = Some(Route::Playlist(playlists[i].id));
                    }
                },
            );
        }

        // Artists with the most plays.
        let mut plays: std::collections::HashMap<Id, u64> = std::collections::HashMap::new();
        for t in &lib.tracks {
            *plays.entry(t.artist_id).or_default() += t.view_count as u64;
        }
        let mut top: Vec<usize> = (0..lib.artists.len()).collect();
        top.sort_by_key(|&i| std::cmp::Reverse(plays.get(&lib.artists[i].id).copied().unwrap_or(0)));
        top.truncate(10);
        if !top.is_empty() {
            section(ui, "Your top artists");
            card_row(
                ui,
                ctx.art,
                top.len(),
                true,
                "home-artists",
                |i| {
                    let a = &lib.artists[top[i]];
                    CardItem { badge: None, thumb: a.thumb.as_deref(), title: &a.title, subtitle: "Artist", seed: &a.title }
                },
                |i, r| {
                    if r.clicked() {
                        open = Some(Route::Artist(lib.artists[top[i]].id));
                    }
                },
            );
        }
        if let Some(r) = open {
            ctx.actions.push(UiAction::Navigate(r));
        }
    });
}
