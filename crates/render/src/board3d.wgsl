// A manufactured board as a solid: its surfaces (solder mask over copper and laminate,
// exposed finish, silkscreen) shaded from a map of the layers, its routed edge and drilled
// holes as geometry, lit like a product photo. World units are millimeters, Z up from the
// board's middle plane; the lights stay with the camera.

struct Board {
    view_proj: mat4x4<f32>,
    // Camera position; w: the side seen (1 top, -1 bottom).
    eye: vec4<f32>,
    cam_right: vec4<f32>,
    cam_up: vec4<f32>,
    cam_back: vec4<f32>,
    // What the map covers: min, size.
    region: vec4<f32>,
    // Half the thickness, the map's texel size (mm), shadow strength, how lumpy the finish is.
    params: vec4<f32>,
    // Where the shadow map lies: min, size.
    shadow_rect: vec4<f32>,
    mask_laminate: vec4<f32>,
    mask_copper: vec4<f32>,
    silk: vec4<f32>,
    // rgb, roughness.
    finish: vec4<f32>,
    backdrop_center: vec4<f32>,
    backdrop_edge: vec4<f32>,
    // Size in pixels.
    viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> b: Board;
@group(0) @binding(1) var map_tex: texture_2d<f32>;
@group(0) @binding(2) var map_sampler: sampler;
@group(0) @binding(3) var shadow_tex: texture_2d<f32>;
@group(0) @binding(4) var shadow_sampler: sampler;

const LAMINATE: vec3<f32> = vec3<f32>(0.56, 0.45, 0.22);
const PI: f32 = 3.14159265;

// ---------------------------------------------------------------------------------------
// Noise

fn hash(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(0.1031, 0.1030));
    q += dot(q, q.yx + 33.33);
    return fract((q.x + q.y) * q.x);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(i), hash(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(hash(i + vec2<f32>(0.0, 1.0)), hash(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

// Slope of a bumpy surface with features of `size` mm; gone once they are below a pixel.
fn bumps(p: vec2<f32>, size: f32, px: f32) -> vec2<f32> {
    let q = p / size;
    let e = 0.2;
    let n = noise(q);
    return vec2<f32>(noise(q + vec2<f32>(e, 0.0)) - n, noise(q + vec2<f32>(0.0, e)) - n) / e
        * (1.0 - smoothstep(0.25, 0.9, px / size));
}

// The glass cloth in the laminate: bundles over and under each other, around 0.
fn weave(p: vec2<f32>, px: f32) -> f32 {
    // Bundles are never quite straight or alike.
    let q = p / 0.42 + 0.22 * vec2<f32>(noise(p * 0.8), noise(p * 0.8 + 31.0));
    let cell = floor(q);
    let f = fract(q) - 0.5;
    let over = fract((cell.x + cell.y) * 0.5) < 0.25;
    let across = select(f.y, f.x, over);
    let along = select(f.x, f.y, over);
    let bundle = (1.0 - 4.0 * across * across) * (1.0 - 1.6 * along * along);
    let strands = 0.12 * sin(across * 60.0);
    return (bundle - 0.55 + strands) * (0.5 + hash(cell)) * (1.0 - smoothstep(0.1, 0.45, px / 0.42));
}

// ---------------------------------------------------------------------------------------
// Light: a dim studio with soft boxes, in camera space (x right, y up, z to the viewer).

fn soft_box(d: vec3<f32>, c: vec3<f32>, half_size: vec2<f32>, blur: f32) -> f32 {
    let t = dot(d, c);
    if (t <= 0.02) {
        return 0.0;
    }
    let u = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), c));
    let v = cross(c, u);
    let p = abs(vec2<f32>(dot(d, u), dot(d, v)) / t);
    let k = smoothstep(half_size + blur, half_size - blur, p);
    // A blurred light spreads the same energy.
    let area = (half_size.x * half_size.y) / ((half_size.x + 0.5 * blur) * (half_size.y + 0.5 * blur));
    return k.x * k.y * area;
}

fn studio(d: vec3<f32>, rough: f32) -> vec3<f32> {
    let blur = 0.03 + 1.3 * rough;
    let room = mix(0.10, 0.80, smoothstep(-0.9, 1.1, d.y + 0.55 * d.z));
    var c = vec3<f32>(room) * vec3<f32>(0.97, 0.99, 1.03);
    // The big key light over the board, a strip to the right, a low fill from the left.
    c += 2.3 * soft_box(d, normalize(vec3<f32>(-0.35, 1.0, 0.55)), vec2<f32>(0.75, 0.42), blur) * vec3<f32>(1.0, 0.98, 0.95);
    c += 1.7 * soft_box(d, normalize(vec3<f32>(1.0, 0.35, 0.45)), vec2<f32>(0.16, 0.9), blur) * vec3<f32>(0.94, 0.97, 1.0);
    c += 0.8 * soft_box(d, normalize(vec3<f32>(-1.0, -0.1, 0.6)), vec2<f32>(0.35, 0.6), blur);
    return c;
}

// Diffuse light arriving at a surface facing `n` (camera space).
fn irradiance(n: vec3<f32>) -> vec3<f32> {
    let key = max(dot(n, normalize(vec3<f32>(-0.35, 0.8, 0.75))), 0.0);
    let fill = max(dot(n, normalize(vec3<f32>(0.8, 0.1, 0.6))), 0.0);
    return vec3<f32>(0.46 + 0.14 * n.y) + 0.62 * key * vec3<f32>(1.0, 0.985, 0.96)
        + 0.16 * fill * vec3<f32>(0.95, 0.98, 1.0);
}

fn to_camera(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(v, b.cam_right.xyz), dot(v, b.cam_up.xyz), dot(v, b.cam_back.xyz));
}

// Specular reflectance of a rough surface under an even environment (Karis' fit).
fn env_brdf(f0: vec3<f32>, rough: f32, nv: f32) -> vec3<f32> {
    let r = rough * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + vec3<f32>(ab.y);
}

fn reflection(n: vec3<f32>, v: vec3<f32>, f0: vec3<f32>, rough: f32) -> vec3<f32> {
    let nv = max(dot(n, v), 0.02);
    let r = reflect(-v, n);
    return studio(normalize(to_camera(r)), rough) * env_brdf(f0, rough, nv);
}

// Khronos' PBR neutral tone mapping (keeps the base colours as they are), then sRGB.
fn display(color: vec3<f32>, at: vec2<f32>) -> vec4<f32> {
    return encode(tone(color), at);
}

fn tone(color: vec3<f32>) -> vec3<f32> {
    var c = max(color, vec3<f32>(0.0));
    let start = 0.76;
    let x = min(c.r, min(c.g, c.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    c -= vec3<f32>(offset);
    let peak = max(c.r, max(c.g, c.b));
    if (peak > start) {
        let d = 1.0 - start;
        let new_peak = 1.0 - d * d / (peak + d - start);
        c *= new_peak / peak;
        let g = 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0);
        c = mix(c, vec3<f32>(new_peak), g);
    }
    return c;
}

fn encode(c: vec3<f32>, at: vec2<f32>) -> vec4<f32> {
    let s = select(1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
    // A little noise against banding in the soft gradients.
    return vec4<f32>(s + (hash(at) - 0.5) / 255.0, 1.0);
}

// ---------------------------------------------------------------------------------------
// Backdrop, and the board's shadow on it

struct FullOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> FullOut {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: FullOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    out.uv = uv;
    return out;
}

fn backdrop(at: vec2<f32>) -> vec3<f32> {
    let p = (at / b.viewport.xy - vec2<f32>(0.5, 0.42)) * vec2<f32>(1.0, 1.15);
    return mix(b.backdrop_center.rgb, b.backdrop_edge.rgb, smoothstep(0.0, 0.8, length(p)));
}

@fragment
fn fs_backdrop(in: FullOut) -> @location(0) vec4<f32> {
    return encode(backdrop(in.pos.xy), in.pos.xy);
}

struct ShadowOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_shadow(@builtin(vertex_index) vi: u32) -> ShadowOut {
    let uv = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    var out: ShadowOut;
    // Just behind the far surface, whichever side is seen.
    let z = -b.eye.w * (b.params.x + 0.4);
    out.pos = b.view_proj * vec4<f32>(b.shadow_rect.xy + uv * b.shadow_rect.zw, z, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_shadow(in: ShadowOut) -> @location(0) vec4<f32> {
    let s = textureSample(shadow_tex, shadow_sampler, in.uv).r * b.params.z;
    return encode(backdrop(in.pos.xy) * (1.0 - s), in.pos.xy);
}

// ---------------------------------------------------------------------------------------
// The board

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // What it is (the `MATERIAL_…` of board3d.rs) and the hole's radius.
    @location(2) material: f32,
    @location(3) radius: f32,
};

struct SolidOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) material: f32,
    @location(3) @interpolate(flat) radius: f32,
};

@vertex
fn vs_solid(in: VertexIn) -> SolidOut {
    var out: SolidOut;
    out.pos = b.view_proj * vec4<f32>(in.pos, 1.0);
    out.world = in.pos;
    out.normal = in.normal;
    out.material = in.material;
    out.radius = in.radius;
    return out;
}

// What the map holds: copper, mask opening, silkscreen, tented hole.
fn height(m: vec4<f32>) -> f32 {
    return 0.035 * m.r + 0.02 * (1.0 - m.g) + 0.012 * m.b * (1.0 - m.g) - 0.05 * m.a;
}

@fragment
fn fs_surface(in: SolidOut) -> @location(0) vec4<f32> {
    let side = b.eye.w;
    let p = in.world.xy;
    let uv = vec2<f32>(p.x - b.region.x, b.region.y + b.region.w - p.y) / b.region.zw;
    let m = textureSample(map_tex, map_sampler, uv);
    // Pixel size on the surface (the smaller way: the other is foreshortened).
    let px = min(length(dpdx(p)), length(dpdy(p)));

    // Edges of copper, mask and ink catch the light: slopes of the stepped surface.
    var slope = vec2<f32>(0.0);
    // Of the copper alone: mask beside a pad doesn't bend its metal.
    var bare = vec2<f32>(0.0);
    var around = 0.0;
    for (var ring = 1; ring <= 2; ring++) {
        let r = max(0.028, 0.75 * max(px, b.params.y)) * f32(ring);
        let d = r / b.region.zw;
        let me = textureSample(map_tex, map_sampler, uv + vec2<f32>(d.x, 0.0));
        let mw = textureSample(map_tex, map_sampler, uv - vec2<f32>(d.x, 0.0));
        let mn = textureSample(map_tex, map_sampler, uv - vec2<f32>(0.0, d.y));
        let ms = textureSample(map_tex, map_sampler, uv + vec2<f32>(0.0, d.y));
        let h = vec4<f32>(height(me), height(mw), height(mn), height(ms));
        slope += vec2<f32>(h.x - h.y, h.z - h.w) / (4.0 * r);
        bare += 0.035 * vec2<f32>(me.r - mw.r, mn.r - ms.r) / (4.0 * r);
        around += 0.125 * (h.x + h.y + h.z + h.w);
    }
    let copper = m.r;
    let open = m.g;
    let silk = smoothstep(0.1, 0.9, m.b) * (1.0 - open);
    let metal = copper * open;
    let cloth = weave(p, px);

    // Liquid mask levels out over what it covers; hot air leaves solder lumpy.
    slope = mix(slope * mix(0.6, 1.0, open), bare, metal);
    slope += bumps(p, 1.7, px) * 0.004 * (1.0 - open);
    slope += bumps(p, 0.45, px) * 0.16 * b.params.w * metal;
    slope += bumps(p + 7.0, 0.05, px) * 0.05 * metal;
    slope += bumps(p, 0.08, px) * 0.07 * (1.0 - metal) * max(open, silk);
    let n = normalize(vec3<f32>(-slope, side));
    let v = normalize(b.eye.xyz - in.world);

    // Steps shade the lower side.
    let occlusion = 1.0 - 0.55 * (1.0 - metal) * clamp((around - height(m)) / 0.03, 0.0, 1.0);

    let laminate = LAMINATE * (1.0 + 0.35 * cloth);
    let coated = mix(b.mask_laminate.rgb * (1.0 + 0.13 * cloth), b.mask_copper.rgb, copper);
    var base = mix(coated * (1.0 - 0.45 * m.a), laminate, open);
    base = mix(base, b.silk.rgb, silk);

    let e = irradiance(to_camera(n));
    var color = base * (1.0 - metal) * e * occlusion;

    // The gloss of mask (laminate and ink are matt), over a faint glint of covered copper.
    let gloss = (1.0 - open) * (1.0 - silk);
    let rough = mix(0.62, 0.07, gloss);
    color += reflection(n, v, vec3<f32>(0.04), rough) * (1.0 - metal) * mix(0.55, 1.0, gloss) * occlusion;
    color += reflection(n, v, b.mask_copper.rgb, 0.45) * 0.22 * copper * gloss;

    // The finish is metal: only reflections, a blend of a sharp and a wide lobe.
    if (metal > 0.0) {
        let wide = reflection(n, v, b.finish.rgb, min(b.finish.w + 0.35, 1.0));
        let sharp = reflection(n, v, b.finish.rgb, b.finish.w);
        color += (0.45 * wide + 0.65 * sharp + 0.10 * b.finish.rgb * e) * metal * occlusion;
    }
    return display(color, in.pos.xy);
}

@fragment
fn fs_wall(in: SolidOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let v = normalize(b.eye.xyz - in.world);
    let e = irradiance(to_camera(n));
    let half_t = b.params.x;
    // Depth below the surface seen.
    let depth = half_t - in.world.z * b.eye.w;
    var shade = 1.0;
    if (in.radius > 0.0) {
        shade = 0.16 + 0.84 * exp(-0.75 * depth / in.radius);
    }
    let around = atan2(n.y, n.x) * max(in.radius, 1.0);
    let px = max(length(dpdx(in.world)), length(dpdy(in.world)));
    var color = vec3<f32>(0.0);
    if (in.material < 0.5 || (in.material > 1.5 && in.material < 2.5)) {
        // Cut laminate: layers of glass and resin, rough from the router.
        let run = select(dot(in.world.xy, vec2<f32>(-n.y, n.x)), around, in.radius > 0.0);
        let fade = 1.0 - smoothstep(0.04, 0.2, px);
        let layers = 0.16 * sin(in.world.z * 2.0 * PI / 0.19) * fade;
        let fibres = (noise(vec2<f32>(run * 9.0, in.world.z * 30.0)) - 0.5) * 0.35 * fade;
        let base = LAMINATE * 1.12 * (1.0 + layers + fibres);
        color = base * e * shade + reflection(n, v, vec3<f32>(0.04), 0.7) * 0.5 * shade;
        // The films of mask on both sides, cut through.
        if (in.material < 0.5) {
            let film = smoothstep(half_t - 0.045, half_t - 0.03, abs(in.world.z));
            color = mix(color, b.mask_laminate.rgb * e, film * 0.8);
        }
    } else if (in.material < 1.5) {
        // Plated barrel.
        let rough = min(b.finish.w + 0.25, 1.0);
        color = (reflection(n, v, b.finish.rgb, rough) + 0.4 * b.finish.rgb * e) * shade;
    } else {
        // The mask closing a hole's far end, seen from inside.
        color = b.mask_laminate.rgb * e * shade * 0.7;
    }
    return display(color, in.pos.xy);
}

// ---------------------------------------------------------------------------------------
// Copies: a mip level from the one above, and the finished picture into the window

@group(0) @binding(0) var source: texture_2d<f32>;

@fragment
fn fs_halve(in: FullOut) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.pos.xy) * 2;
    let last = vec2<i32>(textureDimensions(source)) - 1;
    return 0.25 * (textureLoad(source, min(p, last), 0)
        + textureLoad(source, min(p + vec2<i32>(1, 0), last), 0)
        + textureLoad(source, min(p + vec2<i32>(0, 1), last), 0)
        + textureLoad(source, min(p + vec2<i32>(1, 1), last), 0));
}

@group(0) @binding(1) var source_sampler: sampler;

@fragment
fn fs_copy(in: FullOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(source, source_sampler, in.uv, 0.0);
}
