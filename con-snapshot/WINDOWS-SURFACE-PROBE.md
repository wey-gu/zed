# Windows D3D11 scene experiment

Experimental fork branch only. No con dependency change or production rollout.
Based on con's GPUI core snapshot at 655ce8bbc10e1f1ef3d1d5bdf5a3405008157792.
The companion gpui-pre-windows 0.3.7 package comes from crates.io (Zed
1a28cff4b409169bac058bca40dfbfeb7621d19b). Its manifest selects the sibling
experimental core. The renderer and window changes are marked in source.
No changes to the Apple packages or the main Zed crates.

## Contract

- Ask the window for its D3D11 device. No device, invalid or incompatible
  texture, size mismatch or false return from paint_d3d11_surface means
  paint the existing CPU image path for that frame.
- Use straight-alpha BGRA8, single sample, single mip and a single layer.
  D3d11Surface::new retains the view without copying. Use it only if the
  producer guarantees that the texture stays immutable through replay.
- For a producer on a separate device on the same adapter, open the shared
  texture on the window device. Take a keyed read lease, create a private
  D3d11Surface::snapshot on the render thread and release the lease.
  The private GPU copy prevents subsequent writes racing a cached scene.
  Only S_OK grants ownership. On timeout reuse the last good frame.
  Abandon the allocation on device loss or abandoned ownership.
- Scene order, clipping, corner radii and opacity use the existing sprite
  shader. External surfaces use a separate lazy instance buffer. Drop both
  shader bindings after submission. Stale views from a different device
  are skipped at draw time. A real host must invalidate cached scenes and
  request a full repaint after device loss.

## Reproduce on Windows

Run from con-snapshot/gpui-pre-windows on a Windows host with D3D11.

~~~powershell
cargo test --features test-support --lib surface_probe -- --include-ignored --nocapture --test-threads=1
~~~

The WARP and hardware tests use an offscreen render target. Each checks
a clipped region, a rounded corner, a half-opacity sample, and a later
opaque GPUI quad. Replay the scene after releasing the producer handle.
The dual-device case tests a busy lease and overwrites the producer
texture before replay. The test reads the final output for assertions.
The drawing code never maps the terminal texture into CPU memory.

## Development sample

AMD Radeon Graphics, Windows SSH session, debug test profile. The probe
alternates transfer order, warms up 10 iterations, then measures 100 per path.
Both paths clear a source and wait for a one-pixel verification readback.
The CPU route maps a staging texture and uploads directly from RowPitch.
The GPU route copies into a preallocated destination. Times in milliseconds.

| Full frame | Staging + upload median / p95 | GPU copy median / p95 |
| --- | ---: | ---: |
| 1280×720 | 1.348 / 4.262 | 0.268 / 0.381 |
| 1920×1080 | 2.447 / 10.581 | 0.433 / 0.545 |
| 3840×2160 | 36.028 / 45.186 | 1.619 / 2.313 |

This is a synchronous transfer comparison on one adapter. It excludes
allocation, shared-device synchronization, terminal rendering, the existing
partial-damage optimization, actual window composition and scanout.
The offscreen tests exercise scene batching and the drawing backend directly.
They do not drive a live Window or the con application.

## Before considering adoption

Validate an opt-in con producer with bounded reusable textures and a retained
CPU fallback. Exercise actual HWND presentation, modal and split ordering,
rapid resize, occlusion, adapter changes and forced device loss. Compare
input latency, VRAM and power against the shipped strip path on multiple
adapters. Require separate approval and upstream review before switching.
