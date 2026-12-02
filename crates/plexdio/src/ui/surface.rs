//! The window's pixels: the frame the software renderer draws into, and showing it.
//!
//! Desktop uses softbuffer. On Android softbuffer allocates (and zeroes) a new full-screen
//! buffer every frame and swizzles it into the window pixel by pixel on present, about 20 ms a
//! frame at 1080×2400 on the emulator. `AndroidSurface` instead keeps one RGBX frame, sets the
//! window's buffer geometry only when the size changes, and copies rows into the locked window
//! buffer with `memcpy` (docs/android-perf.md).

use egui_software_backend::ColorFieldOrder;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Instant;
use winit::window::Window;

/// Byte order of the frame's pixels, for the renderer (textures are swizzled to match).
#[cfg(not(target_os = "android"))]
pub const ORDER: ColorFieldOrder = ColorFieldOrder::Bgra;
#[cfg(target_os = "android")]
pub const ORDER: ColorFieldOrder = ColorFieldOrder::Rgba;

/// An opaque colour as a frame pixel.
pub fn pixel(c: egui::Color32) -> u32 {
    if cfg!(target_os = "android") {
        u32::from_le_bytes([c.r(), c.g(), c.b(), 255])
    } else {
        u32::from_be_bytes([0, c.r(), c.g(), c.b()])
    }
}

#[cfg(not(target_os = "android"))]
pub struct Surface {
    inner: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    size: Option<(NonZeroU32, NonZeroU32)>,
    /// Not measured separately on desktop.
    pub lock_ms: f64,
}

#[cfg(not(target_os = "android"))]
impl Surface {
    pub fn new(window: &Rc<Window>) -> Result<Self, String> {
        let context = softbuffer::Context::new(window.clone()).map_err(|e| format!("softbuffer context: {e}"))?;
        let inner = softbuffer::Surface::new(&context, window.clone()).map_err(|e| format!("softbuffer surface: {e}"))?;
        Ok(Self { inner, size: None, lock_ms: 0.0 })
    }

    /// Size the frame to `w × h`; only does work when the size changed.
    pub fn resize(&mut self, w: NonZeroU32, h: NonZeroU32) -> Result<(), String> {
        if self.size != Some((w, h)) {
            self.inner.resize(w, h).map_err(|e| format!("surface resize failed: {e}"))?;
            self.size = Some((w, h));
        }
        Ok(())
    }

    /// Let `draw` fill the frame (0x00RRGGBB pixels), then show it. Returns the ms spent showing.
    pub fn frame(&mut self, draw: impl FnOnce(&mut [u32])) -> Result<f64, String> {
        let mut buffer = self.inner.buffer_mut().map_err(|e| format!("surface buffer unavailable: {e}"))?;
        draw(&mut buffer);
        let t = Instant::now();
        buffer.present().map_err(|e| format!("present failed: {e}"))?;
        Ok(t.elapsed().as_secs_f64() * 1000.0)
    }
}

#[cfg(target_os = "android")]
pub struct Surface {
    window: ndk::native_window::NativeWindow,
    size: (usize, usize),
    /// The frame, RGBX bytes (little-endian `u32`s), kept between frames.
    frame: Vec<u32>,
    /// Keeps the winit window (and so the ANativeWindow) alive as long as we use it.
    _owner: Rc<Window>,
    /// Time the last present waited for a free window buffer (part of its total).
    pub lock_ms: f64,
}

#[cfg(target_os = "android")]
impl Surface {
    pub fn new(window: &Rc<Window>) -> Result<Self, String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = window.window_handle().map_err(|e| format!("no window handle: {e}"))?;
        let RawWindowHandle::AndroidNdk(h) = handle.as_raw() else {
            return Err("not an Android window".into());
        };
        // SAFETY: winit's handle points at the live ANativeWindow; clone_from_ptr takes its own
        // reference, released on drop.
        let native = unsafe { ndk::native_window::NativeWindow::clone_from_ptr(h.a_native_window.cast()) };
        Ok(Self { window: native, size: (0, 0), frame: Vec::new(), _owner: window.clone(), lock_ms: 0.0 })
    }

    /// Size the frame and the window's buffers to `w × h`; only does work when the size changed
    /// (setting the geometry reallocates the window's buffer queue).
    pub fn resize(&mut self, w: NonZeroU32, h: NonZeroU32) -> Result<(), String> {
        let size = (w.get() as usize, h.get() as usize);
        if size != self.size {
            self.window
                .set_buffers_geometry(
                    w.get() as i32,
                    h.get() as i32,
                    Some(ndk::hardware_buffer_format::HardwareBufferFormat::R8G8B8X8_UNORM),
                )
                .map_err(|e| format!("surface resize failed: {e}"))?;
            self.frame = vec![0; size.0 * size.1];
            self.size = size;
        }
        Ok(())
    }

    /// Let `draw` fill the frame (RGBX pixels), then copy it into the window. Returns the ms
    /// spent showing.
    pub fn frame(&mut self, draw: impl FnOnce(&mut [u32])) -> Result<f64, String> {
        draw(&mut self.frame);
        let t = Instant::now();
        let mut lock = self.window.lock(None).map_err(|e| format!("cannot lock the window: {e}"))?;
        self.lock_ms = t.elapsed().as_secs_f64() * 1000.0;
        let (lw, lh, stride) = (lock.width(), lock.height(), lock.stride());
        let (w, h) = self.size;
        let (cw, ch) = (w.min(lw), h.min(lh));
        let bits = lock.bits().cast::<u32>();
        for y in 0..ch {
            // SAFETY: the locked buffer has `lh` rows of `stride` 4-byte pixels (format set to
            // RGBX in `resize`); `cw <= lw <= stride` and `y < lh`. The frame row is in bounds.
            unsafe {
                std::ptr::copy_nonoverlapping(self.frame.as_ptr().add(y * w), bits.add(y * stride), cw);
            }
        }
        drop(lock); // unlock and post
        Ok(t.elapsed().as_secs_f64() * 1000.0)
    }
}

/// The visualiser's frames are 0x00RRGGBB; on Android the frame is RGBX bytes: swap red and
/// blue in the rectangle it was drawn to (x0, y0, x1, y1 in pixels, clamped here).
pub fn video_to_frame_order(buf: &mut [u32], bw: usize, bh: usize, rect: (i32, i32, i32, i32)) {
    if !cfg!(target_os = "android") {
        return;
    }
    let (rx, ry, rw, rh) = rect;
    let x0 = rx.max(0) as usize;
    let y0 = ry.max(0) as usize;
    let x1 = (rx.saturating_add(rw).max(0) as usize).min(bw);
    let y1 = (ry.saturating_add(rh).max(0) as usize).min(bh);
    for y in y0..y1.max(y0) {
        for p in &mut buf[y * bw + x0..y * bw + x1.max(x0)] {
            *p = 0xff00_0000 | ((*p & 0xff) << 16) | (*p & 0xff00) | ((*p >> 16) & 0xff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_pixels_match_the_platform_byte_order() {
        let p = pixel(egui::Color32::from_rgb(1, 2, 3));
        if cfg!(target_os = "android") {
            assert_eq!(p.to_le_bytes(), [1, 2, 3, 255]);
        } else {
            assert_eq!(p, 0x0001_0203);
        }
    }

    #[test]
    fn video_swizzle_stays_inside_the_buffer() {
        let mut buf = vec![0x0011_2233u32; 4 * 3];
        video_to_frame_order(&mut buf, 4, 3, (-2, 1, 10, 10));
        if cfg!(target_os = "android") {
            assert_eq!(buf[0], 0x0011_2233);
            assert_eq!(buf[4].to_le_bytes(), [0x11, 0x22, 0x33, 0xff]);
        } else {
            assert!(buf.iter().all(|&p| p == 0x0011_2233));
        }
    }
}
