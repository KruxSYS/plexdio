//! UI side of artwork: texture LRU fed by `cache::images::ImageService`, plus generated
//! placeholders for items without art (or while art loads).

use crate::cache::images::{ArtKey, ImageService};
use egui::{Color32, Rect, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};

use super::icons::{self, Icon};

/// Textures kept alive beyond the ones on screen (each is at most 400x400 RGBA).
const MAX_TEXTURES: usize = 96;
/// Textures drawn this recently count as on screen and are never evicted.
const IN_VIEW_FRAMES: u64 = 3;
/// Decoded images turned into textures per frame (see `begin_frame`).
const MAX_UPLOADS_PER_FRAME: usize = 4;

pub struct ArtCache {
    pub svc: ImageService,
    textures: HashMap<ArtKey, (TextureHandle, u64)>,
    pending: HashSet<ArtKey>,
    failed: HashMap<ArtKey, f64>,
    frame: u64,
    now: f64,
    offline: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Rounded(u8),
    Circle,
}

/// Snap requested sizes to a few buckets so the same art isn't fetched at many sizes.
pub fn bucket(px: f32) -> u32 {
    if px <= 72.0 {
        64
    } else if px <= 200.0 {
        200
    } else {
        400
    }
}

fn hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Muted colour pair derived from a title, for placeholders.
pub fn placeholder_colors(seed: &str) -> (Color32, Color32) {
    let h = hash(seed);
    let hue = (h % 360) as f32 / 360.0;
    let c1 = egui::ecolor::Hsva::new(hue, 0.45, 0.42, 1.0);
    let c2 = egui::ecolor::Hsva::new((hue + 0.08) % 1.0, 0.55, 0.22, 1.0);
    (c1.into(), c2.into())
}

/// What [`ArtCache`] evicts: nothing up to [`MAX_TEXTURES`]; past it, the least recently
/// drawn down to three quarters of the limit, skipping any drawn in the last
/// [`IN_VIEW_FRAMES`] frames (on screen).
fn victims<'a, K: Clone + 'a>(used: impl Iterator<Item = (&'a K, u64)>, len: usize, frame: u64) -> Vec<K> {
    if len <= MAX_TEXTURES {
        return Vec::new();
    }
    let in_view = frame.saturating_sub(IN_VIEW_FRAMES);
    let mut stale: Vec<(&K, u64)> = used.filter(|(_, u)| *u < in_view).collect();
    stale.sort_by_key(|x| x.1);
    stale.into_iter().take(len - MAX_TEXTURES * 3 / 4).map(|(k, _)| k.clone()).collect()
}

impl ArtCache {
    pub fn new(svc: ImageService) -> Self {
        Self {
            svc,
            textures: HashMap::new(),
            pending: HashSet::new(),
            failed: HashMap::new(),
            frame: 0,
            now: 0.0,
            offline: false,
        }
    }

    pub fn set_offline(&mut self, offline: bool) {
        if self.offline != offline {
            // Things that failed offline may load now.
            self.failed.clear();
        }
        self.offline = offline;
    }

    /// Stop loading these images (queued requests are dropped; loaded textures stay until
    /// they are evicted).
    pub fn forget(&mut self, thumbs: &std::collections::HashSet<String>) {
        self.pending.retain(|k| !thumbs.contains(&k.thumb));
        self.svc.forget(thumbs);
    }

    /// Drop these images everywhere: textures, pending requests and the disk cache.
    pub fn purge(&mut self, thumbs: &std::collections::HashSet<String>) -> usize {
        self.textures.retain(|k, _| !thumbs.contains(&k.thumb));
        self.failed.retain(|k, _| !thumbs.contains(&k.thumb));
        self.pending.retain(|k| !thumbs.contains(&k.thumb));
        self.svc.remove(thumbs)
    }

    /// Drop all textures and pending state (library switch).
    pub fn reset(&mut self) {
        self.textures.clear();
        self.pending.clear();
        self.failed.clear();
        self.svc.clear_queue();
    }

    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        self.now = ctx.input(|i| i.time);
        // A fling through a grid finishes dozens of decodes at once; uploading them all in one
        // frame stalls it. A few per frame, the rest on the frames right after.
        let ready = self.svc.drain_up_to(MAX_UPLOADS_PER_FRAME);
        if ready.len() == MAX_UPLOADS_PER_FRAME {
            ctx.request_repaint();
        }
        for (key, res) in ready {
            self.pending.remove(&key);
            match res {
                Ok(img) => {
                    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.rgba);
                    let tex = ctx.load_texture(format!("art:{}:{}", key.thumb, key.size), ci, TextureOptions::LINEAR);
                    self.textures.insert(key, (tex, self.frame));
                }
                Err(e) => {
                    log::debug!("art {} failed: {e}", key.thumb);
                    self.failed.insert(key, self.now);
                }
            }
        }
        self.evict();
    }

    /// Over [`MAX_TEXTURES`], drop the least recently drawn textures down to three quarters of
    /// it, but never one drawn in the last [`IN_VIEW_FRAMES`] frames. A big window can show more
    /// covers than the limit (a maximised album grid on a wide monitor); evicting those made
    /// them flash back to placeholders and reload over and over while scrolling.
    fn evict(&mut self) {
        let drop = victims(self.textures.iter().map(|(k, (_, used))| (k, *used)), self.textures.len(), self.frame);
        for k in drop {
            self.textures.remove(&k);
        }
    }

    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Texture for `thumb` at about `px` physical pixels, requesting it if needed.
    pub fn get(&mut self, thumb: &str, px: f32) -> Option<egui::TextureId> {
        let size = bucket(px);
        let key = ArtKey { thumb: thumb.to_string(), size };
        if let Some((tex, used)) = self.textures.get_mut(&key) {
            *used = self.frame;
            return Some(tex.id());
        }
        // A bigger or smaller version is better than a placeholder while loading.
        let alt = [64, 200, 400]
            .into_iter()
            .filter(|s| *s != size)
            .find_map(|s| self.textures.get(&ArtKey { thumb: thumb.to_string(), size: s }).map(|(t, _)| t.id()));
        let retry_after = if self.offline { 30.0 } else { 20.0 };
        let failed_recently = self.failed.get(&key).is_some_and(|t| self.now - t < retry_after);
        if !failed_recently && self.pending.insert(key.clone()) {
            self.svc.request(key);
        }
        alt
    }

    /// Paint art (or a placeholder) into `rect`.
    pub fn paint(&mut self, ui: &egui::Ui, rect: Rect, thumb: Option<&str>, seed: &str, shape: Shape) {
        let ppp = ui.ctx().pixels_per_point();
        let tex = thumb.filter(|t| !t.is_empty()).and_then(|t| self.get(t, rect.width().max(rect.height()) * ppp));
        let p = ui.painter_at(rect.expand(1.0));
        match tex {
            Some(id) => match shape {
                Shape::Rounded(r) => {
                    p.add(egui::Shape::Rect(
                        egui::epaint::RectShape::filled(rect, r, Color32::WHITE)
                            .with_texture(id, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))),
                    ));
                }
                Shape::Circle => {
                    // Approximate a circular crop with a textured polygon fan.
                    let c = rect.center();
                    let r = rect.width().min(rect.height()) / 2.0;
                    let mut mesh = egui::Mesh::with_texture(id);
                    let n = 48;
                    // Pushed directly: `colored_vertex` asserts the mesh has no texture.
                    mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: egui::pos2(0.5, 0.5), color: Color32::WHITE });
                    for i in 0..=n {
                        let a = i as f32 / n as f32 * std::f32::consts::TAU;
                        let d = egui::vec2(a.cos(), a.sin());
                        let idx = mesh.vertices.len() as u32;
                        mesh.vertices.push(egui::epaint::Vertex {
                            pos: c + d * r,
                            uv: egui::pos2(0.5 + d.x * 0.5, 0.5 + d.y * 0.5),
                            color: Color32::WHITE,
                        });
                        if i > 0 {
                            mesh.add_triangle(0, idx - 1, idx);
                        }
                    }
                    p.add(egui::Shape::mesh(mesh));
                }
            },
            None => {
                let (c1, c2) = placeholder_colors(seed);
                match shape {
                    Shape::Rounded(r) => {
                        p.rect_filled(rect, r, c2);
                        let inner = rect.shrink(rect.width() * 0.08);
                        p.rect_filled(Rect::from_min_max(inner.min, egui::pos2(inner.max.x, inner.center().y + inner.height() * 0.2)), r, c1.linear_multiply(0.35));
                    }
                    Shape::Circle => {
                        p.circle_filled(rect.center(), rect.width().min(rect.height()) / 2.0, c2);
                    }
                }
                let icon = Rect::from_center_size(rect.center(), rect.size() * 0.36);
                icons::paint(&p, icon, if shape == Shape::Circle { Icon::Radio } else { Icon::Library }, c1.linear_multiply(1.6));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_on_screen_are_never_evicted() {
        // 120 covers on screen this frame (a wide maximised grid), 20 older ones off screen.
        let frame = 1000;
        let mut used: Vec<(u32, u64)> = (0..120).map(|k| (k, frame)).collect();
        used.extend((120..140).map(|k| (k, 500 + k as u64)));
        let v = victims(used.iter().map(|(k, u)| (k, *u)), used.len(), frame);
        assert_eq!(v.len(), 20, "only the off-screen ones go: {v:?}");
        assert!(v.iter().all(|k| *k >= 120));
        // Under the limit nothing goes; over it, the oldest stale ones go first, down to 3/4.
        assert!(victims(used[..90].iter().map(|(k, u)| (k, *u)), 90, frame).is_empty());
        let old: Vec<(u32, u64)> = (0..100).map(|k| (k, k as u64)).collect();
        let v = victims(old.iter().map(|(k, u)| (k, *u)), 100, frame);
        assert_eq!(v, (0..28).collect::<Vec<_>>());
    }
}

