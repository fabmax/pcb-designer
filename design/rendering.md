# Rendering (`render`)

- Instanced primitives in one 32-byte instance: capsule, circle/ring, rounded rect, arc,
  triangle. Triangles mark outer edges (anti-aliased); inner edges are hard so polygons
  show no seams (but a fan's hairline gaps can show: see the app icon).
- A triangle's quad is the triangle itself, every edge pushed out by a pixel (sharp
  corners capped at 1.5 px, else the edge-distance AA draws a spike past a sliver's tip).
  Never its bounding box: fills and masks tessellate into long slivers whose boxes
  covered the board ~70 times over (a zoomed-in Gerber view was fragment bound). Inner
  edges are cut in the fragment shader in framebuffer pixels (`to_px`, the uniform's
  `origin`/`size` = the pass's viewport: `canvas.rs` repeats egui's rounding), each edge
  in a canonical direction, so the two triangles sharing it compute bitwise the same
  value and every pixel goes to exactly one: no pinholes, no doubled pixels under
  translucency (`offscreen::fills_have_no_seams`).
- Polygons: ear clipping (`render::tess`) for small ones, i_triangle for zone fills
  (holes, O(n log n); earcut took 1.9 s on a fill with thousands of holes).
- **Text** (the `font` crate, re-exported as `render::font`, so what lays text out
  without drawing it needs no GPU: DRC's copper text boxes, Gerber, the KiCad export):
  JetBrains Mono Regular and Bold, embedded (`crates/font/fonts`, SIL OFL; the app stays
  MIT/Apache). `ttf-parser` reads outlines; each glyph is flattened (2 font units
  tolerance), cleaned with i_overlay (non-zero) and triangulated with i_triangle once,
  cached per weight and char (`glyph`), and placed per text (`Placement`: anchor, cap
  height, rotation, alignment, weight, mirror) as triangles (`text_triangles`, the view)
  or outlines (`text_shapes`, Gerber).
  - `Text.size` is the cap height; lines are `line_spacing()` apart (the font's ascender
    − descender + gap); Bottom = last baseline, Top = first cap top. `text_box`
    (advances, descender to cap top) is the hit box and the editor's frame. No shaping
    or kerning; missing chars get `.notdef`. Both weights share the layout functions
    (monospace: same advances; a test checks).
  - `Text.bold` replaced the stroke width: board and footprint texts default to Bold,
    KiCad board imports are Bold, schematic ones follow `(bold yes)`.
  - Cost: a glyph is ~20–60 triangles, so texts are most of the stress scenes' instances
    (see [performance.md](performance.md)).
- Background (`fs_grid`): grid dots 1 pt in radius and origin axes 1 pt wide, scaled by
  the uniform's `ppp` (pixels per point) so HiDPI screens don't halve them; major lines
  are a physical pixel. Lines use box-filtered coverage (`line_alpha`): a zero-width line
  with a half-pixel falloff vanished between pixel centres while panning.
- Small details hide when zoomed out (`LayerDesc::min_zoom`), and a layer can hide
  zoomed in (`max_zoom`). `LayerDesc::opacity` scales a layer's alpha via a per-layer
  dynamic uniform buffer (`@group(1) @binding(0)`) and `Scene::set_draw_order` reorders
  draws (`Scene::draw_layers`); `opacity == 0` skips the draw. `LayerDesc::shown_with`
  ties a layer's visibility to another's (one menu entry for several). Per-layer
  buffers; only dirty items upload; pan/zoom is a uniform.
- `Scene::set_item` gives up a shrunk item's tail as garbage (else `instance_count`
  drifts from a rebuild). `Scene::snapshot` doesn't consume the incremental upload.
- `Offscreen` renders to PNG (tests, MCP screenshots, `render_board`, the app icon). Its
  background is opaque. Each one is its own wgpu instance and device, without
  `InstanceFlags::DEBUG`: with it (debug builds) the Vulkan loader's
  `vkSetDebugUtilsObjectNameEXT` segfaults when threads create devices at once (parallel
  tests on Linux CI, Mesa lavapipe); `renderers_are_made_in_parallel` catches it there.

## The finished board (`board3d`, `orbit`)

- Surfaces, edge walls and hole barrels are triangles; everything flat on a surface is a
  texture (`Map`): copper, mask opening, silkscreen and covered holes in R, G, B and A, drawn
  by the canvas shader with max blending. Only the visible part of the side seen is drawn,
  at 1.5 texels per pixel (at most 4096²), and again only when the camera leaves it
  (`Region::serves`): sharp at every zoom, and turning mostly reuses it.
- `fs_surface` takes the relief from the map's steps (35 µm copper, 20 µm mask) over a
  radius of at least a pixel; exposed metal only from the copper, else the mask's step shows
  on pads. The studio (soft boxes) is procedural and fixed to the camera.
- The picture has its own 4× multisampled target with depth (egui's pass has none), made in
  the callback's `prepare` and copied in `paint`; unchanged uniforms skip it. The shader tone
  maps itself, so samples resolve without bright fringes. The backdrop isn't tone mapped.
- `OrbitCamera` has no pole: past 90° the board leans the other way. `flipped` keeps the
  lean (elevation − 180°), so the other side is lit the same.
