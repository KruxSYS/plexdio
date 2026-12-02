//! Server and music-library picker.

use crate::plex::models::Directory;
use crate::ui::app::{PlexdioApp, ProbeStatus, Screen};
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use egui::{Color32, RichText, Sense};

enum Action {
    Select(String),
    Open(String, Directory),
    Refresh,
    Back,
    SignOut,
}

impl PlexdioApp {
    pub fn server_screen(&mut self, ui: &mut egui::Ui) {
        let mut action = None;
        let can_go_back = self.pms.is_some() && self.section.is_some();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(if crate::ui::layout::is_touch(ui.ctx()) { egui::Margin::symmetric(16, 12) } else { egui::Margin::symmetric(40, 28) }))
            .show(ui, |ui| {
                let touch = crate::ui::layout::is_touch(ui.ctx());
                // User name, refresh and sign out, right-aligned.
                let account = |ui: &mut egui::Ui, action: &mut Option<Action>| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::secondary_button(ui, "Sign out").clicked() {
                            *action = Some(Action::SignOut);
                        }
                        if icons::button(ui, Icon::Refresh, 24.0, false).on_hover_text("Refresh servers").clicked() {
                            *action = Some(Action::Refresh);
                        }
                        if let Some(u) = &self.user {
                            ui.label(RichText::new(u.display_name()).color(theme::TEXT_DIM));
                        }
                    });
                };
                ui.horizontal(|ui| {
                    if can_go_back && icons::button(ui, Icon::Back, 26.0, false).on_hover_text("Back").clicked() {
                        action = Some(Action::Back);
                    }
                    ui.heading("Choose a music library");
                    if !touch {
                        account(ui, &mut action);
                    }
                });
                if touch {
                    // Phones: the account controls get their own row under the title.
                    ui.horizontal(|ui| account(ui, &mut action));
                }
                ui.add_space(6.0);
                if let Some(e) = &self.servers_error {
                    ui.label(RichText::new(e).color(theme::ERROR));
                    ui.add_space(6.0);
                }
                if self.servers.is_empty() && self.servers_error.is_none() {
                    ui.horizontal(|ui| {
                        theme::spinner(ui, 18.0);
                        ui.label(RichText::new("Looking for servers…").color(theme::TEXT_DIM));
                    });
                }
                ui.add_space(10.0);
                if crate::ui::layout::is_touch(ui.ctx()) {
                    // Touch: servers, then the libraries of the selected one, in one scrolling column.
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        action = action.take().or(self.server_list(ui));
                        ui.add_space(16.0);
                        action = action.take().or(self.library_list(ui));
                    });
                } else {
                    ui.columns(2, |cols| {
                        action = action.take().or(self.server_list(&mut cols[0]));
                        action = action.take().or(self.library_list(&mut cols[1]));
                    });
                }
            });
        match action {
            Some(Action::Select(id)) => self.select_server(&id),
            Some(Action::Open(id, sec)) => self.open_library(&id, sec),
            Some(Action::Refresh) => {
                self.servers.clear();
                self.refresh_servers();
            }
            Some(Action::Back) => self.screen = Screen::Main,
            Some(Action::SignOut) => self.sign_out(),
            None => {}
        }
    }

    /// The servers column: one row per server with its reachability.
    fn server_list(&self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
                    // Left: servers.
        ui.label(RichText::new("SERVERS").small().strong().color(theme::TEXT_DIM));
        ui.add_space(4.0);
        for entry in &self.servers {
            let id = entry.res.client_identifier.clone();
            let selected = self.selected_server.as_deref() == Some(id.as_str());
            let (status, color) = match &entry.status {
                ProbeStatus::Checking => ("Checking…".to_string(), theme::TEXT_DIM),
                ProbeStatus::Ok(c) => (
                    format!(
                        "{} · {} ms",
                        if c.relay { "Relay" } else if c.local { "Local" } else { "Remote" },
                        c.latency_ms
                    ),
                    theme::OK,
                ),
                ProbeStatus::Failed(e) => (format!("Unavailable: {e}"), theme::ERROR),
            };
            let owner = if entry.res.owned {
                "Owned".to_string()
            } else {
                format!("Shared by {}", entry.res.source_title.as_deref().unwrap_or("a friend"))
            };
            if row(ui, selected, &entry.res.name, &format!("{owner}  ·  {status}"), color).clicked() {
                action = Some(Action::Select(id));
            }
        }
        action
    }

    /// The music libraries of the selected server.
    fn library_list(&self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
                    // Right: libraries of the selected server.
        ui.label(RichText::new("MUSIC LIBRARIES").small().strong().color(theme::TEXT_DIM));
        ui.add_space(4.0);
        let Some(sel) = self.selected_server.clone() else { return action };
        let Some(entry) = self.servers.iter().find(|s| s.res.client_identifier == sel) else { return action };
        match (&entry.status, &entry.sections) {
            (ProbeStatus::Failed(_), _) => {
                ui.label(RichText::new("This server can't be reached right now.").color(theme::TEXT_DIM));
                if theme::secondary_button(ui, "Try again").clicked() {
                    action = Some(Action::Select(sel.clone()));
                }
            }
            (_, None) => {
                theme::spinner(ui, 18.0);
            }
            (_, Some(Err(e))) => {
                ui.label(RichText::new(e).color(theme::ERROR));
            }
            (_, Some(Ok(secs))) if secs.is_empty() => {
                ui.label(RichText::new("No music libraries on this server.").color(theme::TEXT_DIM));
            }
            (_, Some(Ok(secs))) => {
                for s in secs {
                    let current = self.section.as_ref().is_some_and(|c| c.uuid == s.uuid)
                        && self.pms.as_ref().is_some_and(|p| p.conn.server_id == sel);
                    let title = s.title.clone().unwrap_or_else(|| "Music".into());
                    let sub = if current { "Currently open" } else { "Open library" };
                    if row(ui, current, &title, sub, theme::TEXT_DIM).clicked() {
                        action = Some(Action::Open(sel.clone(), s.clone()));
                    }
                }
            }
        }
        action
    }

}

fn row(ui: &mut egui::Ui, selected: bool, title: &str, sub: &str, sub_color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), Sense::click());
    let fill = if selected {
        theme::SELECTED
    } else if resp.hovered() {
        theme::CARD_HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    if selected {
        theme::selection_marker(ui.painter(), rect);
    }
    let p = ui.painter();
    // Truncated to the row so long text (e.g. an "Unavailable: …" error) can't run into the
    // other column.
    let text_w = (rect.width() - 24.0).max(0.0);
    let line = |text: &str, size: f32, color: Color32, y: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
        let galley = p.layout_job(job);
        p.galley(rect.min + egui::vec2(16.0, y - galley.size().y / 2.0), galley, color);
    };
    line(title, 16.0, theme::TEXT, 18.0);
    line(sub, 12.5, sub_color, 40.0);
    ui.add_space(4.0);
    resp
}
