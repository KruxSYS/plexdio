//! Android: egui drawn with OpenGL ES (egui_glow on an EGL window surface) instead of the CPU
//! rasteriser, which at 1080×2400 cannot keep up with scrolling (docs/android-perf.md).
//!
//! The EGL context and the painter (fonts, artwork textures) live as long as the app; only the
//! window surface comes and goes with the activity's window (`attach` / `detach`). If any of
//! this fails the runner uses the CPU path instead.

use glutin::config::{Config, ConfigTemplateBuilder};
use glutin::context::{ContextApi, ContextAttributesBuilder, NotCurrentContext, PossiblyCurrentContext, Version};
use glutin::display::{Display, DisplayApiPreference};
use glutin::prelude::*;
use glutin::surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;
use winit::window::Window;

enum Ctx {
    Current(PossiblyCurrentContext),
    NotCurrent(NotCurrentContext),
    /// Only while switching between the two.
    Gone,
}

pub struct Gl {
    display: Display,
    config: Config,
    ctx: Ctx,
    surface: Option<Surface<WindowSurface>>,
    size: (u32, u32),
    /// Destroyed in `drop` while the context is current; leaked otherwise (process ending).
    painter: std::mem::ManuallyDrop<egui_glow::Painter>,
    /// The app's video picture (visualiser) as a texture, uploaded each frame it changes.
    video_tex: Option<egui::TextureId>,
}

/// Test hook (`--ez plexdio_test_gl_resume_fail true`): every `attach` fails, as if the device
/// could not make an EGL surface for the new window, to exercise the CPU fallback on resume.
pub static FAIL_ATTACH_FOR_TESTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const VIDEO_TEX: egui::TextureId = egui::TextureId::User(0x706c_6578);

impl Gl {
    /// Create the EGL display, context, a surface for `window` and the painter.
    pub fn new(window: &Window) -> Result<Self, String> {
        let t = Instant::now();
        let raw_display = window.display_handle().map_err(|e| format!("display handle: {e}"))?.as_raw();
        let raw_window = window.window_handle().map_err(|e| format!("window handle: {e}"))?.as_raw();
        // SAFETY: the handles come from a live winit window on this (the event loop's) thread.
        let display = unsafe { Display::new(raw_display, DisplayApiPreference::Egl) }.map_err(|e| format!("EGL display: {e}"))?;
        let template = ConfigTemplateBuilder::new().with_alpha_size(8).compatible_with_native_window(raw_window).build();
        // SAFETY: as above.
        let config = unsafe { display.find_configs(template) }
            .map_err(|e| format!("EGL configs: {e}"))?
            // No multisampling: egui anti-aliases with feathered edges itself.
            .min_by_key(|c| c.num_samples())
            .ok_or("no EGL config for the window")?;
        let attrs = ContextAttributesBuilder::new().with_context_api(ContextApi::Gles(Some(Version::new(3, 0)))).build(Some(raw_window));
        let fallback = ContextAttributesBuilder::new().with_context_api(ContextApi::Gles(Some(Version::new(2, 0)))).build(Some(raw_window));
        // SAFETY: as above.
        let not_current = unsafe { display.create_context(&config, &attrs).or_else(|_| display.create_context(&config, &fallback)) }
            .map_err(|e| format!("EGL context: {e}"))?;
        let surface = create_surface(&display, &config, window)?;
        let ctx = not_current.make_current(&surface).map_err(|e| format!("EGL make current: {e}"))?;
        vsync(&surface, &ctx);
        // SAFETY: the context is current on this thread, and the loader returns its functions.
        let glow = unsafe { egui_glow::glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let painter = egui_glow::Painter::new(Arc::new(glow), "", None, false).map_err(|e| format!("GL painter: {e}"))?;
        let size = window.inner_size();
        log::info!("renderer: OpenGL ES ({:.0} ms to set up)", t.elapsed().as_secs_f64() * 1000.0);
        Ok(Self {
            display,
            config,
            ctx: Ctx::Current(ctx),
            surface: Some(surface),
            size: (size.width, size.height),
            painter: std::mem::ManuallyDrop::new(painter),
            video_tex: None,
        })
    }

    /// A new window (back from the background): make a surface for it and make the context
    /// current. The painter and its textures are kept.
    pub fn attach(&mut self, window: &Window) -> Result<(), String> {
        if FAIL_ATTACH_FOR_TESTS.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("forced by plexdio_test_gl_resume_fail".into());
        }
        let surface = create_surface(&self.display, &self.config, window)?;
        let ctx = match std::mem::replace(&mut self.ctx, Ctx::Gone) {
            Ctx::NotCurrent(c) => c.make_current(&surface).map_err(|e| format!("EGL make current: {e}"))?,
            Ctx::Current(c) => {
                c.make_current(&surface).map_err(|e| format!("EGL make current: {e}"))?;
                c
            }
            Ctx::Gone => return Err("EGL context lost".into()),
        };
        vsync(&surface, &ctx);
        let size = window.inner_size();
        self.ctx = Ctx::Current(ctx);
        self.surface = Some(surface);
        self.size = (size.width, size.height);
        Ok(())
    }

    /// The window is going away: release the surface; the context and textures stay.
    pub fn detach(&mut self) {
        if let Ctx::Current(c) = std::mem::replace(&mut self.ctx, Ctx::Gone) {
            match c.make_not_current() {
                Ok(nc) => self.ctx = Ctx::NotCurrent(nc),
                Err(e) => log::error!("EGL make not current: {e}"),
            }
        }
        self.surface = None;
    }

    pub fn is_attached(&self) -> bool {
        self.surface.is_some()
    }

    /// Draw a frame: clear, the app's video picture (if any) under egui, then egui. Returns the
    /// ms spent issuing the drawing and the ms spent presenting (swap, which waits for the GPU
    /// and vsync).
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        w: NonZeroU32,
        h: NonZeroU32,
        ppp: f32,
        clear: egui::Color32,
        video: Option<&super::runner::VideoFrame>,
        primitives: &[egui::ClippedPrimitive],
        textures: &mut egui::TexturesDelta,
    ) -> Result<(f64, f64), String> {
        let (Some(surface), Ctx::Current(ctx)) = (&self.surface, &self.ctx) else {
            return Err("no GL surface".into());
        };
        if self.size != (w.get(), h.get()) {
            surface.resize(ctx, w, h);
            self.size = (w.get(), h.get());
        }
        let t = Instant::now();
        let size = [w.get(), h.get()];
        self.painter.clear(size, clear.to_normalized_gamma_f32());
        if let Some(v) = video.filter(|v| v.w > 0 && v.h > 0 && v.pixels.len() >= v.w * v.h) {
            let image = egui::ColorImage::new(
                [v.w, v.h],
                v.pixels[..v.w * v.h].iter().map(|&p| egui::Color32::from_rgb((p >> 16) as u8, (p >> 8) as u8, p as u8)).collect(),
            );
            let options = if v.smooth { egui::TextureOptions::LINEAR } else { egui::TextureOptions::NEAREST };
            self.painter.set_texture(VIDEO_TEX, &egui::epaint::ImageDelta::full(image, options));
            self.video_tex = Some(VIDEO_TEX);
            let mut mesh = egui::Mesh::with_texture(VIDEO_TEX);
            mesh.add_rect_with_uv(v.rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w.get() as f32 / ppp, h.get() as f32 / ppp));
            let prim = egui::ClippedPrimitive { clip_rect: screen, primitive: egui::epaint::Primitive::Mesh(mesh) };
            self.painter.paint_primitives(size, ppp, std::slice::from_ref(&prim));
        } else if let Some(id) = self.video_tex.take() {
            self.painter.free_texture(id);
        }
        self.painter.paint_and_update_textures(size, ppp, primitives, textures);
        let render_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        surface.swap_buffers(ctx).map_err(|e| format!("EGL swap: {e}"))?;
        Ok((render_ms, t.elapsed().as_secs_f64() * 1000.0))
    }
}

/// An EGL window surface for `window`, at its current size.
fn create_surface(display: &Display, config: &Config, window: &Window) -> Result<Surface<WindowSurface>, String> {
    let raw_window = window.window_handle().map_err(|e| format!("window handle: {e}"))?.as_raw();
    let size = window.inner_size();
    let w = NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN);
    let h = NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN);
    let attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(raw_window, w, h);
    // SAFETY: the window handle stays valid while the surface exists: the runner drops the
    // surface (`Gl::detach`) before the window goes away.
    unsafe { display.create_window_surface(config, &attrs) }.map_err(|e| format!("EGL surface: {e}"))
}

/// Wait for vsync on swap: no point drawing frames the screen will not show.
fn vsync(surface: &Surface<WindowSurface>, ctx: &PossiblyCurrentContext) {
    if let Err(e) = surface.set_swap_interval(ctx, SwapInterval::Wait(NonZeroU32::MIN)) {
        log::debug!("swap interval: {e}");
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        // The painter's GL objects need the context current; at exit it is, in the background
        // it is not and the process is ending anyway.
        if matches!(self.ctx, Ctx::Current(_)) {
            self.painter.destroy();
            // SAFETY: not used again; `drop` runs once.
            unsafe { std::mem::ManuallyDrop::drop(&mut self.painter) };
        }
    }
}
