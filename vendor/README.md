# Vendored crates

## hdrshot-egui-backend 0.2.0

The CPU rasteriser for egui (MIT OR Apache-2.0, licence files kept), patched in through
`[patch.crates-io]` in the workspace `Cargo.toml`. Changes, all marked "Plexdio" in the source:

- `BufferMutRef::y_offset` / `BufferMutRef::band`: a buffer can be a horizontal band of the frame,
  addressed in frame coordinates, so bands draw exactly what the whole frame would.
- `EguiSoftwareRender::begin_banded` / `render_band` / `end_banded`: prepare the frame's meshes
  once, then draw any number of bands from several threads (`ui/runner.rs` uses rayon).
- `render.rs`: triangles wholly outside the clip rectangle are skipped before any setup or
  texture sampling (each band only pays for its own triangles).

Why: a maximised window on a large monitor has 2–4× the pixels of the default window, and one
core rasterising all of them made scrolling long lists stutter (0.2.4).
