// PhotoCraft GPU compositor kernels.
//
// Every pass renders one chunk of the canvas into a straight-alpha RGBA32F accumulator, reading
// its inputs with `textureLoad` at the same pixel. Effect-map kernels (`fs_m*`) render
// single-channel maps over a layer's effect region instead (`chunk` = the region). The functions mirror `photocraft-compose`
// (the CPU reference) operation for operation; keep them in sync.

struct Chunk {
    origin: vec2<i32>,
    size: vec2<i32>,
};

struct Op {
    mode: i32,
    kind: i32,
    flags: u32,
    _pad0: u32,
    opacity: f32,
    mask_density: f32,
    mask_default: f32,
    fill: f32,       // layer Fill for fs_blend (psblend::composite_fill); 1 elsewhere
    tex_origin: vec2<i32>,
    tex_size: vec2<i32>,
    mask_origin: vec2<i32>,
    mask_size: vec2<i32>,
    color: vec4<f32>,
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
    map_origin: vec2<i32>,
    map_size: vec2<i32>,
    p4: vec4<f32>,
    // fs_layerbatch's third extra layer and the rest of its second (see `batch_layer`); zero
    // elsewhere. With them the record fills its 256-byte stride.
    q0: vec4<f32>,
    q1: vec4<f32>,
    q2: vec4<f32>,
    q3: vec4<f32>,
    q4: vec4<f32>,
};

const F_MASK: u32 = 1u;          // layer has an enabled mask
const F_MASK_TEX: u32 = 2u;      // mask pixels live in `mask_tex`
const F_TEX: u32 = 4u;           // layer pixels live in `layer_tex`
const F_GRADIENT: u32 = 8u;      // gradient fill (stops in `lut_tex`)
const F_KNOCKOUT: u32 = 16u;     // effect paint: the layer knocks out the coverage (drop shadow)
const F_NO_LAYER: u32 = 32u;    // effect merge: A already holds the layer (only the opacity mix)
const F_OUTLINE: u32 = 131072u;      // outside strokes: filled shape outline (effects::outline_share)
const F_VECTOR: u32 = 64u;       // effect paint: shape layer (outside stroke never inside)
const F_ATOP: u32 = 128u;        // effect merge: clipped layer over an opaque base
const F_GATE: u32 = 256u;        // effect paint: coverage only inside the layer's shape
const F_REL: u32 = 512u;         // effect paint: coverage relative to the layer's alpha
const F_STROKE_OUT: u32 = 1024u; // effect paint: outside stroke band
const F_FIRST: u32 = 2048u;      // outside strokes: nothing accumulated yet
const F_CHANNELS: u32 = 4096u;   // lerp: per-channel weights in p0 (channel restrictions)
const F_LAB: u32 = 65536u;      // Lab document: Normal mixes in CIELAB
const F_HDR: u32 = 262144u;     // 32-bit float document: HDR blends and Exposure retain values above 1
const F_QUANT: u32 = 32768u;    // lerp: A rounded to p0.x steps (adjustment results, integer docs)
const F_ADD_DIFF: u32 = 16384u;  // lerp: A + (B - C) premultiplied (clips on pass-through groups)
const F_BLEND_IF: u32 = 524288u; // lerp: B back towards A by the Blend If ranges in p0..p3
const F_REPLACE: u32 = 8388608u; // effect paint: Normal inside/center stroke replaces A by its coverage
const F_TEXT_GAMMA: u32 = 8192u; // blend / atop / fx merge: type layer, mix coverage at gamma p4.w
const F_AMOUNT_COVER: u32 = 4194304u; // adjmix: B (Shading/Lighting with its clipped layers) at full coverage where opacity × mask > 0
const F_FX_MASK: u32 = 2097152u;   // lerp: B (A with an effect painted) back towards A by the pass mask (the effect's own mask); p0.x linear, p0.y A reads as zero
const F_ALPHA: u32 = 16777216u;   // adjmix: B is a Blur whose alpha is blurred too
const F_LAYER_SHAPE: u32 = 1048576u; // fx merge: B is the shape; layer = its colour at fill p0.x inside it × its alpha

@group(0) @binding(0) var<uniform> chunk: Chunk;
@group(0) @binding(1) var<uniform> op: Op;
@group(1) @binding(0) var tex_a: texture_2d<f32>;
@group(1) @binding(1) var tex_b: texture_2d<f32>;
@group(1) @binding(2) var layer_tex: texture_2d<f32>;
@group(1) @binding(3) var mask_tex: texture_2d<f32>;
@group(1) @binding(4) var lut_tex: texture_2d<f32>;
@group(1) @binding(5) var tex_c: texture_2d<f32>;
@group(1) @binding(6) var map_tex: texture_2d<f32>;
@group(1) @binding(7) var pat_tex: texture_2d<f32>;

// The full-chunk triangle's vertex stage lives in `vertex_shader` (kit.rs): one entry point per
// pipeline build job, so no two threads share a compiled vertex shader.
struct VOut { @builtin(position) pos: vec4<f32> };

fn local(pos: vec4<f32>) -> vec2<i32> { return vec2<i32>(floor(pos.xy)); }
fn doc_px(p: vec2<i32>) -> vec2<i32> { return chunk.origin + p; }

fn inside(p: vec2<i32>, size: vec2<i32>) -> bool {
    return p.x >= 0 && p.y >= 0 && p.x < size.x && p.y < size.y;
}

// Rust's f32::round (half away from zero) for non-negative inputs.
fn round_half_up(x: f32) -> f32 { return floor(x + 0.5); }
fn rem_euclid(x: f32, m: f32) -> f32 { return x - floor(x / m) * m; }

fn mask_value(d: vec2<i32>) -> f32 {
    if ((op.flags & F_MASK) == 0u) {
        return 1.0;
    }
    var v = op.mask_default;
    if ((op.flags & F_MASK_TEX) != 0u) {
        let m = d - op.mask_origin;
        if (inside(m, op.mask_size)) {
            v = textureLoad(mask_tex, m, 0).r;
        }
    }
    return 1.0 - op.mask_density * (1.0 - v);
}

fn lut(row: i32, v: f32) -> f32 {
    let x = clamp(v, 0.0, 1.0) * 4095.0;
    let i = i32(floor(x));
    let j = min(i + 1, 4095);
    let f = x - f32(i);
    return textureLoad(lut_tex, vec2(i, row), 0).r * (1.0 - f) + textureLoad(lut_tex, vec2(j, row), 0).r * f;
}

// A gradient's LUT: as `lut`, keeping its hard edges when it has the 13-row layout
// (plan::lower::add_edges): row 4 is where in each step an edge falls (-1: none), rows 5-8 and
// 9-12 the colour just before and just after it.
fn glut(row: i32, v: f32) -> f32 {
    if (textureDimensions(lut_tex).y < 13u) { return lut(row, v); }
    let x = clamp(v, 0.0, 1.0) * 4095.0;
    let i = i32(floor(x));
    let e = textureLoad(lut_tex, vec2(i, 4), 0).r;
    if (e < 0.0) { return lut(row, v); }
    let f = x - f32(i);
    // On the edge itself, the colour before it (as the CPU's stop search).
    if (f <= e) {
        let before = textureLoad(lut_tex, vec2(i, 5 + row), 0).r;
        if (e <= 0.0) { return before; }
        return mix(textureLoad(lut_tex, vec2(i, row), 0).r, before, f / e);
    }
    let after = textureLoad(lut_tex, vec2(i, 9 + row), 0).r;
    if (e >= 1.0) { return after; }
    return mix(after, textureLoad(lut_tex, vec2(min(i + 1, 4095), row), 0).r, (f - e) / (1.0 - e));
}

fn gray(c: vec3<f32>) -> f32 { return 0.299 * c.r + 0.587 * c.g + 0.114 * c.b; }

// ---- blend modes (photocraft_color::blend + compose::psblend) ------------------------------

const M_NORMAL: i32 = 1;
const M_DISSOLVE: i32 = 2;

// Backdrop extremes within EDGE of 0 / 1 count as exact (psblend::EDGE): composited values that
// should be 1 come out a rounding step below it, which would flip Color Burn's corner case.
const EDGE: f32 = 1e-4;
fn color_burn(cb: f32, cs: f32) -> f32 {
    if (cb >= 1.0 - EDGE) { return 1.0; }
    if (cs <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - cb) / cs, 1.0);
}
fn color_dodge(cb: f32, cs: f32) -> f32 {
    if (cb <= EDGE) { return 0.0; }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (1.0 - cs), 1.0);
}
fn hard_light(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) { return cb * 2.0 * cs; }
    let s = 2.0 * cs - 1.0;
    return cb + s - cb * s;
}
// The W3C curve, as Photoshop: D(cb) is the cubic below a quarter, sqrt above it (#8804).
fn soft_light_ps(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) { return 2.0 * cb * cs + cb * cb * (1.0 - 2.0 * cs); }
    let b = max(cb, 0.0);
    var d = sqrt(b);
    if (b <= 0.25) { d = ((16.0 * b - 12.0) * b + 4.0) * b; }
    return 2.0 * cb * (1.0 - cs) + d * (2.0 * cs - 1.0);
}
fn vivid_light_ps(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) {
        if (cs <= 0.0) { return 0.0; }
        return 1.0 - min((1.0 - cb) / (2.0 * cs), 1.0);
    }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (2.0 * (1.0 - cs)), 1.0);
}
fn vivid_light_generic(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) {
        if (cb >= 1.0 - EDGE) { return 1.0; }
        if (cs <= 0.0) { return 0.0; }
        return 1.0 - min((1.0 - cb) / (2.0 * cs), 1.0);
    }
    if (cb <= EDGE) { return 0.0; }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (2.0 * (1.0 - cs)), 1.0);
}

// f32::MAX exactly. The decimal 3.40282347e38 is just above it: naga rounds it down, but browsers'
// WebGPU compiler rejects it, which left the web app without a GPU compositor.
const F32_MAX: f32 = 0x1.fffffep+127f;

// FXC (the DX12 compiler between naga's HLSL and the driver) stops following a switch this size
// once every case returns: "error X3507: 'blend_channel': Not all control paths return a value",
// and then no compositor pipeline builds — the whole session composites on the CPU. Each case
// assigns instead; the one return at the end is what FXC's flow analysis can follow.
fn blend_channel(mode: i32, cb: f32, cs: f32) -> f32 {
    // Linear Dodge / Divide clip at 1 at integer depths, at f32::MAX in 32-bit documents.
    let hi = select(1.0, F32_MAX, (op.flags & F_HDR) != 0u);
    var r = cs;                                                 // Normal, Dissolve, PassThrough
    switch mode {
        case 3: { r = min(cb, cs); }                            // Darken
        case 4: { r = cb * cs; }                                // Multiply
        case 5: { r = color_burn(cb, cs); }                     // ColorBurn
        case 6: { r = max(cb + cs - 1.0, 0.0); }                // LinearBurn
        case 8: { r = max(cb, cs); }                            // Lighten
        case 9: { r = cb + cs - cb * cs; }                      // Screen
        case 10: { r = color_dodge(cb, cs); }                   // ColorDodge
        case 11: { r = min(cb + cs, hi); }                      // LinearDodge
        case 13: { r = hard_light(cs, cb); }                    // Overlay
        case 14: { r = soft_light_ps(cb, cs); }                 // SoftLight
        case 15: { r = hard_light(cb, cs); }                    // HardLight
        case 16: { r = vivid_light_ps(cb, cs); }                // VividLight (Photoshop)
        case 17: { r = clamp(cb + 2.0 * cs - 1.0, 0.0, 1.0); }  // LinearLight
        case 18: {                                              // PinLight
            if (cs <= 0.5) { r = min(cb, 2.0 * cs); } else { r = max(cb, 2.0 * cs - 1.0); }
        }
        case 19: {                                              // HardMix (Photoshop)
            r = select(0.0, 1.0, vivid_light_generic(cb, cs) >= 0.5 - 1e-6);
        }
        case 20: { r = abs(cb - cs); }                          // Difference
        case 21: { r = cb + cs - 2.0 * cb * cs; }               // Exclusion
        case 22: { r = max(cb - cs, 0.0); }                     // Subtract
        case 23: {                                              // Divide
            if (cs <= 0.0) { r = select(1.0, 0.0, cb <= 0.0); } else { r = min(cb / cs, hi); }
        }
        case 28: {                                              // Reflect
            if (cs >= 1.0) { r = 1.0; } else { r = min(cb * cb / (1.0 - cs), 1.0); }
        }
        case 29: {                                              // Glow
            if (cb >= 1.0) { r = 1.0; } else { r = min(cs * cs / (1.0 - cb), 1.0); }
        }
        case 30: { r = 1.0 - abs(1.0 - cb - cs); }               // Negation
        case 31: {                                              // XOR (8-bit channel operation)
            let b = u32(floor(clamp(cb, 0.0, 1.0) * 255.0 + 0.5));
            let s = u32(floor(clamp(cs, 0.0, 1.0) * 255.0 + 0.5));
            r = f32(b ^ s) / 255.0;
        }
        case 32: {                                              // Paint.NET Color Burn
            if (cs <= 0.0) { r = 0.0; } else { r = max(1.0 - (1.0 - cb) / cs, 0.0); }
        }
        case 33: {                                              // Paint.NET Color Dodge
            if (cs >= 1.0) { r = 1.0; } else { r = min(cb / (1.0 - cs), 1.0); }
        }
        default: { r = cs; }
    }
    return r;
}

fn lum(c: vec3<f32>) -> f32 { return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b; }

// photocraft_color::blend::clip_color: towards grey until within 0..top; a luminosity outside
// that range has no in-gamut colour (and max − lum is rounding noise), so it gives its grey.
fn clip_color(c: vec3<f32>, top: f32) -> vec3<f32> {
    let l = lum(c);
    let n = min(min(c.r, c.g), c.b);
    let x = max(max(c.r, c.g), c.b);
    var out = c;
    if (n < 0.0) {
        let d = l - n;
        if (l > 0.0 && d > 0.0) { out = l + (out - l) * l / d; } else { out = vec3(l); }
    }
    if (x > top) {
        let d = x - l;
        if (l < top && d > 0.0) { out = l + (out - l) * (top - l) / d; } else { out = vec3(l); }
    }
    return out;
}
fn set_lum(c: vec3<f32>, l: f32, top: f32) -> vec3<f32> { return clip_color(c + (l - lum(c)), top); }
fn sat(c: vec3<f32>) -> f32 { return max(max(c.r, c.g), c.b) - min(min(c.r, c.g), c.b); }
fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    if (mx > mn) { return (c - mn) * s / (mx - mn); }
    return vec3(0.0);
}

fn blend_rgb(mode: i32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    // blend_rgb_within: 32-bit documents keep values above 1 (f32::MAX).
    let top = select(1.0, F32_MAX, (op.flags & F_HDR) != 0u);
    switch mode {
        case 24: { return set_lum(set_sat(cs, sat(cb)), lum(cb), top); } // Hue
        case 25: { return set_lum(set_sat(cb, sat(cs)), lum(cb), top); } // Saturation
        case 26: { return set_lum(cs, lum(cb), top); }                  // Color
        case 27: { return set_lum(cb, lum(cs), top); }                  // Luminosity
        case 7: { return select(cb, cs, lum(cs) < lum(cb)); }      // DarkerColor
        case 12: { return select(cb, cs, lum(cs) > lum(cb)); }     // LighterColor
        default: {
            return vec3(blend_channel(mode, cb.r, cs.r), blend_channel(mode, cb.g, cs.g), blend_channel(mode, cb.b, cs.b));
        }
    }
}

fn composite(mode: i32, b: vec4<f32>, s: vec4<f32>, opacity: f32) -> vec4<f32> {
    let ab = b.a;
    let as_ = s.a * opacity;
    if (as_ <= 0.0) { return b; }
    if ((op.flags & F_LAB) != 0u && mode == M_NORMAL && ab > 0.0) {
        // psblend::composite on Lab documents: Normal mixes in CIELAB.
        let ao = as_ + ab * (1.0 - as_);
        let m = srgb_to_lab(b.rgb) * (ab * (1.0 - as_) / ao) + srgb_to_lab(s.rgb) * (as_ / ao);
        return vec4(lab_to_srgb(m), ao);
    }
    let bl = blend_rgb(mode, b.rgb, s.rgb);
    let ao = as_ + ab * (1.0 - as_);
    if (ao <= 0.0) { return vec4(0.0); }
    let rgb = ((1.0 - as_) * ab * b.rgb + (1.0 - ab) * as_ * s.rgb + as_ * ab * bl) / ao;
    return vec4(rgb, ao);
}

// `psblend::text_encode` / `text_decode`: linear light raised to 1 / gamma.
fn text_enc(c: vec3<f32>, g: f32) -> vec3<f32> {
    let l = vec3(srgb_to_linear(max(c.r, 0.0)), srgb_to_linear(max(c.g, 0.0)), srgb_to_linear(max(c.b, 0.0)));
    return pow(l, vec3(1.0 / g));
}
fn text_dec(v: vec3<f32>, g: f32) -> vec3<f32> {
    let l = pow(max(v, vec3(0.0)), vec3(g));
    return vec3(linear_to_srgb(l.r), linear_to_srgb(l.g), linear_to_srgb(l.b));
}

// `psblend::composite_gamma`: coverage mixed in the text blending space (type layers, 1.45).
fn composite_g(mode: i32, b: vec4<f32>, s: vec4<f32>, opacity: f32, gamma_on: bool) -> vec4<f32> {
    if (!gamma_on) { return composite(mode, b, s, opacity); }
    let ab = b.a;
    let as_ = s.a * opacity;
    if (as_ <= 0.0) { return b; }
    let bl = blend_rgb(mode, b.rgb, s.rgb);
    let ao = as_ + ab * (1.0 - as_);
    if (ao <= 0.0) { return vec4(0.0); }
    let g = op.p4.w; // psblend::text_gamma
    let pw = (1.0 - as_) * ab * text_enc(b.rgb, g) + (1.0 - ab) * as_ * text_enc(s.rgb, g) + as_ * ab * text_enc(bl, g);
    return vec4(text_dec(pw / ao, g), ao);
}

// psblend::fill_is_special: Color Burn, Linear Burn, Color Dodge, Linear Dodge, Vivid Light,
// Linear Light, Hard Mix, Difference (mode_index 5, 6, 10, 11, 16, 17, 19, 20).
fn fill_is_special(mode: i32) -> bool {
    return mode == 5 || mode == 6 || mode == 10 || mode == 11 || mode == 16 || mode == 17 || mode == 19 || mode == 20;
}

// psblend::composite_fill, with a single blend_rgb call (fs_blend's only composite: every
// inlined blend_rgb copy grows the shader, and WARP compiles it slowly). Normal modes take Fill
// as coverage; below 100% Fill the special eight blend a source pulled toward the mode's neutral
// colour (Hard Mix: (cb - f(1 - cs)) / (1 - f)) at `opacity`, Fill staying coverage over
// transparency. Lab documents mix Normal in CIELAB; type layers mix in the text gamma space.
fn composite_fill(mode: i32, b: vec4<f32>, s: vec4<f32>, opacity: f32, fill: f32, gamma_on: bool) -> vec4<f32> {
    // The same code as fs_layerbatch_normal, so a layer gives the same bits whichever pass
    // draws it (a render resumed from the prefix cache splits runs differently).
    if (mode == M_NORMAL && !gamma_on && (op.flags & F_LAB) == 0u) { return composite_normal_fill(b, s, opacity, fill); }
    let f = clamp(fill, 0.0, 1.0);
    let special = f < 1.0 && fill_is_special(mode);
    let ab = b.a;
    var over = s.a * opacity;
    var alone = over * f;
    if (!special) { over = alone; }
    if (over <= 0.0) { return b; }
    let ao = ab + (1.0 - ab) * alone;
    if (ao <= 0.0) { return vec4(0.0); }
    if (!special && !gamma_on && (op.flags & F_LAB) != 0u && mode == M_NORMAL && ab > 0.0) {
        let m = srgb_to_lab(b.rgb) * (ab * (1.0 - over) / ao) + srgb_to_lab(s.rgb) * (over / ao);
        return vec4(lab_to_srgb(m), ao);
    }
    var neutral = 0.0;
    if (mode == 5 || mode == 6) { neutral = 1.0; }
    if (mode == 16 || mode == 17) { neutral = 0.5; }
    var cs = s.rgb;
    if (special) { cs = vec3(neutral) + (s.rgb - vec3(neutral)) * f; }
    var bl = blend_rgb(mode, b.rgb, cs);
    if (special && mode == 19) { bl = clamp((b.rgb - f * (vec3(1.0) - s.rgb)) / (1.0 - f), vec3(0.0), vec3(1.0)); }
    let wb = ab * (1.0 - over) / ao;
    let wbs = ab * over / ao;
    let ws = (1.0 - ab) * alone / ao;
    if (!gamma_on) { return vec4(wb * b.rgb + wbs * bl + ws * s.rgb, ao); }
    let g = op.p4.w;
    return vec4(text_dec(wb * text_enc(b.rgb, g) + wbs * text_enc(bl, g) + ws * text_enc(s.rgb, g), g), ao);
}

// composite_fill for Normal outside Lab documents and without text gamma: Fill is plain coverage
// and the blend is the source. Kept apart so fs_layerbatch_normal doesn't carry every other
// mode's code, which costs registers and so pixels in flight.
fn composite_normal_fill(b: vec4<f32>, s: vec4<f32>, opacity: f32, fill: f32) -> vec4<f32> {
    let ab = b.a;
    let over = s.a * opacity * clamp(fill, 0.0, 1.0);
    if (over <= 0.0) { return b; }
    let ao = ab + (1.0 - ab) * over;
    if (ao <= 0.0) { return vec4(0.0); }
    let wb = ab * (1.0 - over) / ao;
    let wbs = ab * over / ao;
    let ws = (1.0 - ab) * over / ao;
    return vec4(wb * b.rgb + wbs * s.rgb + ws * s.rgb, ao);
}

// photocraft_color::convert::{srgb_to_lab, lab_to_srgb} (D50, Bradford to sRGB).
const D50: vec3<f32> = vec3(0.96422, 1.0, 0.82521);
fn lab_f(t: f32) -> f32 {
    if (t > 0.008856452) { return pow(t, 1.0 / 3.0); }   // (6/29)^3
    return t / 0.12841855 + 0.13793103;                    // 3 (6/29)^2, 4/29
}
fn lab_finv(t: f32) -> f32 {
    if (t > 0.20689656) { return t * t * t; }             // 6/29
    return 0.12841855 * (t - 0.13793103);
}
fn srgb_to_lab(c: vec3<f32>) -> vec3<f32> {
    let lin = vec3(srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b));
    let x = (0.436074 * lin.r + 0.385064 * lin.g + 0.143080 * lin.b) / D50.x;
    let y = (0.222504 * lin.r + 0.716878 * lin.g + 0.060618 * lin.b) / D50.y;
    let z = (0.013932 * lin.r + 0.097104 * lin.g + 0.714173 * lin.b) / D50.z;
    let fx = lab_f(x);
    let fy = lab_f(y);
    let fz = lab_f(z);
    return vec3(116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz));
}
fn lab_to_srgb(lab: vec3<f32>) -> vec3<f32> {
    let fy = (lab.x + 16.0) / 116.0;
    let fx = fy + lab.y / 500.0;
    let fz = fy - lab.z / 200.0;
    let xyz = vec3(lab_finv(fx) * D50.x, lab_finv(fy) * D50.y, lab_finv(fz) * D50.z);
    let r = 3.133856 * xyz.x - 1.616867 * xyz.y - 0.490615 * xyz.z;
    let g = -0.978768 * xyz.x + 1.916142 * xyz.y + 0.033454 * xyz.z;
    let b = 0.071945 * xyz.x - 0.228991 * xyz.y + 1.405243 * xyz.z;
    return vec3(linear_to_srgb(clamp(r, 0.0, 1.0)), linear_to_srgb(clamp(g, 0.0, 1.0)), linear_to_srgb(clamp(b, 0.0, 1.0)));
}

fn dissolve_noise(d: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(d.x) * 0x8da6b343u) ^ (bitcast<u32>(d.y) * 0xd8163841u) ^ 0x9e3779b9u;
    h = h ^ (h >> 15u);
    h = h * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    return f32(h & 0xffffu) / 65536.0;
}

// ---- adjustments (compose::adjust) ----------------------------------------------------------

fn srgb_to_linear(v: f32) -> f32 {
    if (v <= 0.04045) { return v / 12.92; }
    return pow((v + 0.055) / 1.055, 2.4);
}
fn linear_to_srgb(v: f32) -> f32 {
    if (v <= 0.0031308) { return v * 12.92; }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}
fn t_decode(v: f32, g: f32) -> f32 {
    if (g <= 0.0) { return srgb_to_linear(max(v, 0.0)); }
    return pow(max(v, 0.0), g);
}
fn t_encode(v: f32, g: f32) -> f32 {
    if (g <= 0.0) { return linear_to_srgb(max(v, 0.0)); }
    return pow(max(v, 0.0), 1.0 / g);
}

// compose::adjust::vibrance_lin: Photoshop's Vibrance slider (v in [-1, 1]) as an HSV change in
// linear light that keeps the hue; b0 = boost fit (c0, c1, p, q), b1 = (r0, ra, rt).
fn vibrance_lin(c: vec3<f32>, v: f32, b0: vec4<f32>, b1: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    if (mx <= 0.0 || mx - mn <= 1e-9) { return c; }
    let t = 1.0 - mn / mx;
    let shape = t * (1.0 - t) * (2.0 - t + t * t) * mx * max(1.0 - mx, 0.0);
    var t2: f32;
    var v2: f32;
    if (v < 0.0) {
        let a = -v;
        t2 = t * (1.0 - a / 4.0) * (1.0 - a + a * t * (1.0 + t) / 2.0);
        v2 = mx - a * shape;
    } else {
        let d = mx - mn;
        var h: f32;
        if (mx == c.r) { h = rem_euclid((c.g - c.b) / d, 6.0); }
        else if (mx == c.g) { h = (c.b - c.r) / d + 2.0; }
        else { h = (c.r - c.g) / d + 4.0; }
        h = h * 60.0;
        var w = 0.0;
        if (h <= 30.0) { w = 1.0; }
        else if (h < 45.0) { w = (45.0 - h) / 15.0; }
        else if (h >= 300.0) { w = (h - 300.0) / 60.0; }
        let a = v * (1.0 - w) + 0.64 * pow(v, 1.6) * w;
        let boost = (b0.x * a + b0.y * a * a) * pow(t, b0.z) * pow(1.0 - t, b0.w)
            * exp((b1.x + b1.y * a + b1.z * (1.0 - t)) * max(1.0 - mx, 0.0));
        t2 = min(t * (1.0 + boost), 1.0);
        v2 = mx + v / 4.0 * shape;
    }
    let m2 = v2 * (1.0 - t2);
    let k = (v2 - m2) / (mx - mn);
    return vec3(m2) + (c - vec3(mn)) * k;
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    let l = (mx + mn) / 2.0;
    if (abs(mx - mn) < 1e-7) { return vec3(0.0, 0.0, l); }
    let d = mx - mn;
    var s: f32;
    if (l > 0.5) { s = d / (2.0 - mx - mn); } else { s = d / (mx + mn); }
    var h: f32;
    if (mx == c.r) {
        h = rem_euclid((c.g - c.b) / d, 6.0);
    } else if (mx == c.g) {
        h = (c.b - c.r) / d + 2.0;
    } else {
        h = (c.r - c.g) / d + 4.0;
    }
    return vec3(h / 6.0, s, l);
}
fn hue_ch(p: f32, q: f32, t0: f32) -> f32 {
    let t = rem_euclid(t0, 1.0);
    if (t < 1.0 / 6.0) { return p + (q - p) * 6.0 * t; }
    if (t < 0.5) { return q; }
    if (t < 2.0 / 3.0) { return p + (q - p) * (2.0 / 3.0 - t) * 6.0; }
    return p;
}
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> vec3<f32> {
    if (s <= 0.0) { return vec3(l); }
    var q: f32;
    if (l < 0.5) { q = l * (1.0 + s); } else { q = l + s - l * s; }
    let p = 2.0 * l - q;
    return vec3(hue_ch(p, q, h + 1.0 / 3.0), hue_ch(p, q, h), hue_ch(p, q, h - 1.0 / 3.0));
}

fn posterize(v: f32, n: f32) -> f32 {
    let x = round_half_up(clamp(v, 0.0, 1.0) * 255.0);
    let bin = min(floor(x * n / 256.0), n - 1.0);
    return floor(bin * 255.0 / (n - 1.0)) / 255.0;
}

// compose::adjust::posterize_in at 16 bits: bins of the 16-bit sample, landing on 8-bit levels
// through a 16-bit step. Every product and sum here is a whole number below 2^24, exact in f32;
// 16-bit layers reach the GPU as half floats, though, so a sample within their precision of a
// bin's edge can land in the neighbouring bin (the CPU, which exports, is exact).
fn posterize16(v: f32, n: f32) -> f32 {
    let x = floor(clamp(v, 0.0, 1.0) * 32768.0 + 0.5);
    let bin = min(floor(x * n / 32768.0), n - 1.0);
    let step = floor(bin * 32768.0 / (n - 1.0));
    return floor((step * 255.0 + 16384.0) / 32768.0) / 255.0;
}

// Document pixel being adjusted (for ordered dither).
var<private> adj_px: vec2<i32>;

fn lut_at(i: i32) -> f32 {
    return textureLoad(lut_tex, vec2(i % 4096, i / 4096), 0).r;
}

fn lut3(n: i32, r: i32, g: i32, b: i32) -> vec3<f32> {
    let i = ((b * n + g) * n + r) * 3;
    return vec3(lut_at(i), lut_at(i + 1), lut_at(i + 2));
}

// Shading: compose::adjust::shading (see there for the rules). `op.color` = mood colour and the
// transfer exponent; p0 = depth, saturation, hue shift, split hue; p1 = protect neutrals, ambient
// amount, protect darks, steps; p2 = ambient direction (a, b), mood amount; p3.y = saturation
// curve. The gamut table is in the LUT rows: 257 lightness steps × 360 hues.
const SHADING_KIND: i32 = 19;
const SHADING_TABLE_L: i32 = 257;
const SHADING_TABLE_H: i32 = 360;

fn shading_ss(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
fn shading_cbrt(v: f32) -> f32 { return sign(v) * pow(abs(v), 1.0 / 3.0); }
fn shading_to_oklab(c: vec3<f32>) -> vec3<f32> {
    let l = shading_cbrt(0.41222146 * c.r + 0.53633255 * c.g + 0.051445995 * c.b);
    let m = shading_cbrt(0.2119035 * c.r + 0.6806995 * c.g + 0.10739696 * c.b);
    let s = shading_cbrt(0.08830246 * c.r + 0.28171885 * c.g + 0.6299787 * c.b);
    return vec3(0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
                1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
                0.025904037 * l + 0.78277177 * m - 0.80867577 * s);
}
fn shading_from_oklab(c: vec3<f32>) -> vec3<f32> {
    let l_ = c.x + 0.39633778 * c.y + 0.21580376 * c.z;
    let m_ = c.x - 0.105561346 * c.y - 0.06385417 * c.z;
    let s_ = c.x - 0.08948418 * c.y - 1.2914855 * c.z;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    return vec3(4.0767417 * l3 - 3.3077116 * m3 + 0.23096994 * s3,
                -1.268438 * l3 + 2.6097574 * m3 - 0.34131938 * s3,
                -0.0041960863 * l3 - 0.7034186 * m3 + 1.7076147 * s3);
}
// The parameters past the four words, stored right after the gamut table (gpu::plan::lower::
// rows_with). Shading: 0 chroma retention, 1 self-bounce, 2 terminator hue, 3 terminator amount,
// 4 its position, 5 its width, 6 physical (0/1), 7..9 the ambient light (linear, luminance 1),
// 10 picker axes ("Shading 2", 0/1), 11 its saturation shift.
// Lighting: 0 gloss, 1 gloss size, 2 metallic (0/1).
fn shading_extra(i: i32) -> f32 { return lut_at(SHADING_TABLE_L * SHADING_TABLE_H + i); }
// compose::adjust::shading::hue_diff.
fn shading_hue_diff(from_h: f32, to_h: f32) -> f32 {
    let x = to_h - from_h + 180.0;
    return x - floor(x / 360.0) * 360.0 - 180.0;
}
fn shading_table(li: i32, hi: i32) -> f32 { return lut_at(li * SHADING_TABLE_H + hi % SHADING_TABLE_H); }
fn shading_max_chroma(l: f32, h: f32) -> f32 {
    let lf = clamp(l, 0.0, 1.0) * f32(SHADING_TABLE_L - 1);
    let hf = (h - floor(h / 360.0) * 360.0) * f32(SHADING_TABLE_H) / 360.0;
    let l0 = i32(floor(lf));
    let h0 = i32(floor(hf));
    let l1 = min(l0 + 1, SHADING_TABLE_L - 1);
    let h1 = (h0 + 1) % SHADING_TABLE_H;
    let fl = lf - f32(l0);
    let fh = hf - f32(h0);
    let a = shading_table(l0, h0) + (shading_table(l0, h1) - shading_table(l0, h0)) * fh;
    let b = shading_table(l1, h0) + (shading_table(l1, h1) - shading_table(l1, h0)) * fh;
    return a + (b - a) * fl;
}
// compose::adjust::shading::{rgb_to_hsb, hsb_to_rgb, swing}: Saturation Curve swings the
// colour picker's saturation out and back on the way; the curve is p3.y for both kinds.
fn shading_hsb(c: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    let d = mx - mn;
    var h = 0.0;
    if (d > 0.0) {
        if (mx == c.r) {
            let x = (c.g - c.b) / d;
            h = 60.0 * (x - floor(x / 6.0) * 6.0);
        } else if (mx == c.g) {
            h = 60.0 * ((c.b - c.r) / d + 2.0);
        } else {
            h = 60.0 * ((c.r - c.g) / d + 4.0);
        }
    }
    var s = 0.0;
    if (mx > 0.0) { s = d / mx; }
    return vec3(h, s, mx);
}
fn shading_rgb(hsb: vec3<f32>) -> vec3<f32> {
    var h = (hsb.x - floor(hsb.x / 360.0) * 360.0) / 60.0;
    if (h >= 6.0) { h = 0.0; }
    let s = hsb.y;
    let v = hsb.z;
    let f = h - floor(h);
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let i = i32(floor(h));
    if (i == 0) { return vec3(v, t, p); }
    if (i == 1) { return vec3(q, v, p); }
    if (i == 2) { return vec3(p, v, t); }
    if (i == 3) { return vec3(p, q, v); }
    if (i == 4) { return vec3(t, p, v); }
    return vec3(v, p, q);
}
// compose::adjust::shading::{path_at, hue_at, band, bend}: the Advanced Curve and the Hue Curve.
// Extras 15 and 16 are their flags; the Advanced Curve's table (256 points along the curve,
// saturation and brightness progress) follows from 17, the Hue Curve's (256 turns) from 529.
fn shading_path_on() -> bool { return shading_extra(15) > 0.5; }
fn shading_hue_on() -> bool { return shading_extra(16) > 0.5; }
fn shading_path_at(a: f32) -> vec2<f32> {
    let x = clamp(a, 0.0, 1.0) * 255.0;
    let i = min(i32(floor(x)), 255);
    let j = min(i + 1, 255);
    let p = vec2(shading_extra(17 + 2 * i), shading_extra(18 + 2 * i));
    let q = vec2(shading_extra(17 + 2 * j), shading_extra(18 + 2 * j));
    return p + (q - p) * (x - f32(i));
}
fn shading_hue_at(a: f32) -> f32 {
    let x = clamp(a, 0.0, 1.0) * 255.0;
    let i = min(i32(floor(x)), 255);
    let j = min(i + 1, 255);
    let t0 = shading_extra(529 + i);
    return t0 + (shading_extra(529 + j) - t0) * (x - f32(i));
}
fn shading_band(p: f32, v0: f32, v1: f32, before: f32, beyond: f32) -> f32 {
    if (p < 0.0) { return v0 + (before - v0) * min(-p / 0.5, 1.0); }
    if (p > 1.0) { return v1 + (beyond - v1) * min((p - 1.0) / 0.5, 1.0); }
    return v0 + (v1 - v0) * p;
}
fn shading_bend(path: vec3<f32>, base: vec3<f32>, end: vec3<f32>, at: vec2<f32>, turn: f32, a: f32, k: f32, kv: f32, lighting: bool, literal: bool) -> vec3<f32> {
    if (abs(at.x - a) <= 1e-6 && abs(at.y - a) <= 1e-6 && abs(turn - a) <= 1e-6) { return path; }
    let hp = shading_hsb(clamp(path, vec3(0.0), vec3(1.0)));
    let h0 = shading_hsb(clamp(base, vec3(0.0), vec3(1.0)));
    let h1 = shading_hsb(clamp(end, vec3(0.0), vec3(1.0)));
    var before = 1.0;
    var beyond = 0.0;
    if (lighting) { before = 0.0; beyond = 1.0; }
    var ds = shading_band(at.x, h0.y, h1.y, 0.0, 1.0) - shading_band(a, h0.y, h1.y, 0.0, 1.0);
    var dv = shading_band(at.y, h0.z, h1.z, before, beyond) - shading_band(a, h0.z, h1.z, before, beyond);
    if (literal) {
        // Literal Curve: the drawn shape, the same scale both ways (the path's length).
        let scale = length(vec2(h1.y - h0.y, h1.z - h0.z)) / sqrt(2.0);
        ds = (at.x - a) * scale;
        dv = (at.y - a) * scale * (beyond - before);
    }
    ds = ds * clamp(k, 0.0, 1.0);
    if (ds > 0.0) { ds = ds * shading_ss(0.0, 0.02, max(hp.y, max(h0.y, h1.y))); }
    dv = dv * clamp(kv, 0.0, 1.0);
    var hue = hp.x;
    if (!(hp.y > 1e-3)) {
        if (h1.y > 1e-3) { hue = h1.x; } else { hue = h0.x; }
    }
    if (abs(turn - a) > 1e-6 && h0.y > 1e-3 && h1.y > 1e-3) { hue = hue + (turn - a) * shading_hue_diff(h0.x, h1.x); }
    return shading_rgb(vec3(hue, clamp(hp.y + ds, 0.0, 1.0), clamp(hp.z + dv, 0.0, 1.0)));
}

// compose::adjust::shading::{Prepared::stepped, shade_lin, mood, apply_shading}: document-encoded
// `c` at amount `amount` (opacity × mask).
fn shading_px(c: vec3<f32>, amount: f32) -> vec3<f32> {
    let g = op.color.w;
    var a = clamp(amount, 0.0, 1.0);
    let steps = op.p1.w;
    if (steps >= 1.0) { a = floor(a * steps + 0.5) / steps; }
    if (a <= 0.0) { return c; }
    let lin = clamp(vec3(t_decode(c.r, g), t_decode(c.g, g), t_decode(c.b, g)), vec3(0.0), vec3(1.0));
    let r = shading_path(lin, a);
    var shaded = r.xyz;
    if (shading_path_on() || shading_hue_on()) {
        let kv = 1.0 - op.p1.z * (1.0 - shading_ss(0.2, 0.5, shading_to_oklab(lin).x));
        var at = vec2(a, a);
        if (shading_path_on()) { at = shading_path_at(a); }
        var turn = a;
        if (shading_hue_on()) { turn = shading_hue_at(a); }
        shaded = shading_bend(shaded, c, shading_path(lin, 1.0).xyz, at, turn, a, r.w, kv, false, op.p3.x > 0.5);
    }
    let mk = op.p2.z * a;
    if (mk <= 0.0) { return shaded; }
    return shaded * (vec3(1.0) - mk * (vec3(1.0) - op.color.rgb));
}

// compose::adjust::shading::Prepared::shade_lin_weighted: linear `lin` (clamped) on the path at
// amount `a` (stepped), document-encoded, with how much of the curves the colour takes in w.
fn shading_path(lin: vec3<f32>, a: f32) -> vec4<f32> {
    let g = op.color.w;
    if (a <= 0.0) { return vec4(t_encode(lin.r, g), t_encode(lin.g, g), t_encode(lin.b, g), 0.0); }
    let amt = a;
    let lab = shading_to_oklab(lin);
    let l = lab.x;
    let chroma = length(lab.yz);
    let hue0 = degrees(atan2(lab.z, lab.y));
    let hue = hue0 - floor(hue0 / 360.0) * 360.0;
    let keep = 1.0 - op.p1.z * (1.0 - shading_ss(0.2, 0.5, l));
    let ae = amt * keep;
    let c0 = 0.05 * op.p1.x;
    var w = 1.0;
    if (c0 > 0.0) { w = shading_ss(0.3 * c0, 1.3 * c0, chroma); }
    let l2 = l * (1.0 - op.p0.x * ae);
    let ratio = clamp(l2 / max(l, 1e-6), 0.0, 1.0);
    let dd0 = hue - op.p0.w + 180.0;
    let dd = dd0 - floor(dd0 / 360.0) * 360.0 - 180.0;
    let to_pole = 180.0 - abs(dd);
    let taper = shading_ss(0.0, 30.0, abs(dd)) * shading_ss(0.0, 70.0, to_pole);
    var h2 = 0.0;
    var base = 0.0;
    if (shading_extra(6) > 0.5) {
        // Physical: the local colour lit by the ambient colour, at its own lightness.
        let amb = vec3(shading_extra(7), shading_extra(8), shading_extra(9));
        let pl = shading_to_oklab(lin * (vec3(1.0) + (amb - vec3(1.0)) * ae * 0.5));
        let k = l / max(pl.x, 1e-6);
        let hp = degrees(atan2(pl.z, pl.y));
        h2 = hp - floor(hp / 360.0) * 360.0;
        base = length(pl.yz * k);
    } else {
        let turned = min(op.p0.z * ae * w * taper, to_pole);
        h2 = hue + select(-1.0, 1.0, dd >= 0.0) * turned;
        base = chroma;
    }
    let picker = shading_extra(10) > 0.5;
    var retention = shading_extra(0);
    if (picker) { retention = 0.0; }
    var kept = base * pow(max(ratio, 1e-6), 1.0 - retention);
    let sbv = shading_extra(1);
    if (sbv > 0.0 && chroma > 1e-5) {
        // Self-bounce: multi-bounce occlusion per channel, as a hue turn and chroma ratio.
        let v = ratio * ratio * ratio;
        let pb = shading_to_oklab(lin * v / max(vec3(1.0) - (1.0 - v) * lin, vec3(1e-6)));
        let cb = length(pb.yz) * l2 / max(pb.x, 1e-6);
        let sb = sbv * w;
        h2 = h2 + shading_hue_diff(hue, degrees(atan2(pb.z, pb.y))) * sb;
        kept = kept * (1.0 + (clamp(cb / max(chroma * ratio, 1e-6), 0.0, 4.0) - 1.0) * sb);
    }
    let cmax = max(shading_max_chroma(l2, h2), 0.0);
    var push = clamp(op.p0.y * ae * w, 0.0, 1.0);
    if (picker) { push = clamp(shading_extra(11) * ae * w, -1.0, 1.0); }
    var c2 = kept * (1.0 + push);
    if (push >= 0.0) { c2 = kept + max(cmax - kept, 0.0) * push; }
    c2 = min(c2, cmax);
    // Terminator band: a bump on the amount, toward the band hue and the gamut edge.
    let x = (a - shading_extra(4)) / shading_extra(5);
    var bump = 0.0;
    if (abs(x) < 1.0) { bump = (1.0 - x * x) * (1.0 - x * x); }
    let th = shading_extra(2);
    let tk = shading_extra(3) * bump * shading_ss(-0.2, 1.0, cos(radians(shading_hue_diff(h2, th)))) * keep * w;
    if (tk > 0.0) {
        h2 = h2 + shading_hue_diff(h2, th) * tk * 0.6;
        let cm2 = max(shading_max_chroma(l2, h2), 0.0);
        c2 = min(c2 + max(cm2 - c2, 0.0) * tk * 0.6, max(cm2, c2));
    }
    let tint = 0.06 * op.p1.y * ae;
    let r = radians(h2);
    let out_lab = vec3(l2, c2 * cos(r) + op.p2.x * tint, c2 * sin(r) + op.p2.y * tint);
    let out_lin = clamp(shading_from_oklab(out_lab), vec3(0.0), vec3(1.0));
    return vec4(t_encode(out_lin.r, g), t_encode(out_lin.g, g), t_encode(out_lin.b, g), keep * w);
}

// Lighting: compose::adjust::lighting (the mirror of Shading). `op.color` = glow colour and the
// transfer exponent; p0 = lift, saturation, hue shift, light hue; p1 = protect neutrals, light
// amount, protect darks, steps; p2 = light direction (a, b), glow amount; p3.y = saturation
// curve, p3.z = highlight fade, p3.w = the light colour's OKLab chroma. The same gamut table in
// the LUT rows.
const LIGHTING_KIND: i32 = 20;

// compose::adjust::lighting::{Prepared::stepped, light_lin, glow, apply_lighting}: document-encoded
// `c` at amount `amount` (opacity × mask).
fn lighting_px(c: vec3<f32>, amount: f32) -> vec3<f32> {
    let g = op.color.w;
    var a = clamp(amount, 0.0, 1.0);
    let steps = op.p1.w;
    if (steps >= 1.0) { a = floor(a * steps + 0.5) / steps; }
    if (a <= 0.0) { return c; }
    let lin = clamp(vec3(t_decode(c.r, g), t_decode(c.g, g), t_decode(c.b, g)), vec3(0.0), vec3(1.0));
    let r = lighting_path(lin, a);
    var lit = r.xyz;
    // Glow and the Advanced Curve's brightness spare linework too (Protect Darks).
    let keep = 1.0 - op.p1.z * (1.0 - shading_ss(0.15, 0.35, shading_to_oklab(lin).x));
    if (shading_path_on() || shading_hue_on()) {
        var at = vec2(a, a);
        if (shading_path_on()) { at = shading_path_at(a); }
        var turn = a;
        if (shading_hue_on()) { turn = shading_hue_at(a); }
        lit = shading_bend(lit, c, lighting_path(lin, 1.0).xyz, at, turn, a, r.w, keep, true, op.p3.x > 0.5);
    }
    let gk = op.p2.z * a * keep;
    if (gk <= 0.0) { return lit; }
    return vec3(1.0) - (vec3(1.0) - lit) * (vec3(1.0) - gk * op.color.rgb);
}

// compose::adjust::lighting::lifted: lightness `l` lifted toward white by `t` (lighter colours
// take it as if applied √(0.5 / (1 − L)) times over).
fn lighting_lifted(l: f32, t0: f32) -> f32 {
    let room = 1.0 - l;
    if (!(room > 0.0) || !(t0 > 0.0)) { return l; }
    if (t0 >= 1.0) { return 1.0; }
    let k = sqrt(max(0.5 / room, 1.0));
    return l + room * (1.0 - pow(1.0 - t0, k));
}

// compose::adjust::lighting::Prepared::light_lin_weighted: linear `lin` (clamped) on the path at
// amount `a` (stepped), document-encoded, with how much of the curves the colour takes in w.
fn lighting_path(lin: vec3<f32>, a: f32) -> vec4<f32> {
    let g = op.color.w;
    if (a <= 0.0) { return vec4(t_encode(lin.r, g), t_encode(lin.g, g), t_encode(lin.b, g), 0.0); }
    let amt = a;
    let lab = shading_to_oklab(lin);
    let l = lab.x;
    let chroma = length(lab.yz);
    let hue0 = degrees(atan2(lab.z, lab.y));
    let hue = hue0 - floor(hue0 / 360.0) * 360.0;
    let keep = 1.0 - op.p1.z * (1.0 - shading_ss(0.15, 0.35, l));
    let ae = amt * keep;
    let c0 = 0.05 * op.p1.x;
    var w = 1.0;
    if (c0 > 0.0) { w = shading_ss(0.3 * c0, 1.3 * c0, chroma); }
    let l2 = lighting_lifted(l, op.p0.x * ae);
    let away0 = op.p0.w + 180.0;
    let away = away0 - floor(away0 / 360.0) * 360.0;
    let dd0 = hue - away + 180.0;
    let dd = dd0 - floor(dd0 / 360.0) * 360.0 - 180.0;
    let to_light = 180.0 - abs(dd);
    let taper = shading_ss(0.0, 30.0, abs(dd)) * shading_ss(0.0, 70.0, to_light);
    let turned = min(op.p0.z * ae * w * taper, to_light);
    let h2 = hue + select(-1.0, 1.0, dd >= 0.0) * turned;
    let cm0 = max(shading_max_chroma(l, hue), 1e-4);
    let cm1 = max(shading_max_chroma(l2, h2), 0.0);
    let rel = min(chroma / cm0, 1.0);
    let kept = min(chroma + (rel * cm1 - chroma) * 0.5, cm1);
    let c2 = kept + max(cm1 - kept, 0.0) * clamp(op.p0.y * ae * w, 0.0, 1.0);
    let tint = 0.06 * op.p1.y * ae;
    // Highlight Fade: p3.z = amount, p3.w = the light colour's chroma.
    let metallic = shading_extra(2) > 0.5;
    var fade = op.p3.z * shading_ss(0.7, 1.0, a) * keep;
    if (metallic) { fade = 0.0; }
    let fl = op.p3.w * 0.5 * fade;
    let r = radians(h2);
    let cf = c2 * (1.0 - fade);
    var out_lab = vec3(l2, cf * cos(r) + op.p2.x * (tint + fl), cf * sin(r) + op.p2.y * (tint + fl));
    // Gloss: the top of the light toward white and a pale light colour (metal: its own colour).
    let gsk = shading_extra(0) * shading_ss(1.0 - shading_extra(1), 1.0, a) * keep;
    if (gsk > 0.0) {
        let lg = out_lab.x + max(1.0 - out_lab.x, 0.0) * gsk * select(0.85, 0.5, metallic);
        var tg = op.p2.xy * op.p3.w * 0.35;
        if (metallic) {
            let cm = max(shading_max_chroma(lg, h2), 0.0) * 0.8 * w;
            tg = vec2(cm * cos(r), cm * sin(r));
        }
        out_lab = vec3(lg, out_lab.yz + (tg - out_lab.yz) * gsk);
    }
    let out_lin = clamp(shading_from_oklab(out_lab), vec3(0.0), vec3(1.0));
    return vec4(t_encode(out_lin.r, g), t_encode(out_lin.g, g), t_encode(out_lin.b, g), keep * w);
}

// Grain: compose::adjust::{grain_hash, grain_white, grain_noise}; the raw noise is integer-exact.
fn grain_hash(x: i32, y: i32, seed: u32) -> u32 {
    var h = (bitcast<u32>(x) * 0x8da6b343u) ^ (bitcast<u32>(y) * 0xd8163841u) ^ (seed * 0xcb1ab31fu);
    h = h ^ (h >> 16u);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15u);
    h = h * 0x846ca68bu;
    return h ^ (h >> 16u);
}

fn grain_white(x: i32, y: i32) -> f32 {
    let h = grain_hash(x, y, 0u);
    return f32((h & 255u) + ((h >> 8u) & 255u) + ((h >> 16u) & 255u) + (h >> 24u)) - 510.0;
}

fn grain_noise(p: vec2<i32>, k0: vec4<f32>, k1: vec4<f32>) -> f32 {
    var k = array<f32, 6>(k0.x, k0.y, k0.z, k0.w, k1.x, k1.y);
    var cls = array<i32, 9>(0, 1, 3, 1, 2, 4, 3, 4, 5);
    var sum = 0.0;
    for (var dy = -2; dy <= 2; dy++) {
        for (var dx = -2; dx <= 2; dx++) {
            sum += k[cls[abs(dx) * 3 + abs(dy)]] * grain_white(p.x + dx, p.y + dy);
        }
    }
    return sum;
}

fn bayer4(p: vec2<i32>) -> f32 {
    var m = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    return (m[(p.y & 3) * 4 + (p.x & 3)] + 0.5) / 16.0 - 0.5;
}

// compose::adjust::lut3d_sample
fn color_lookup(c: vec3<f32>, n: i32, tetra: bool) -> vec3<f32> {
    let m = f32(n - 1);
    let pos = clamp(c, vec3(0.0), vec3(1.0)) * m;
    let i0 = min(vec3<i32>(floor(pos)), vec3(n - 2));
    let f = pos - vec3<f32>(i0);
    let r = i0.x;
    let g = i0.y;
    let b = i0.z;
    if (tetra) {
        let c000 = lut3(n, r, g, b);
        let c111 = lut3(n, r + 1, g + 1, b + 1);
        if (f.x > f.y) {
            if (f.y > f.z) {
                return (1.0 - f.x) * c000 + (f.x - f.y) * lut3(n, r + 1, g, b) + (f.y - f.z) * lut3(n, r + 1, g + 1, b) + f.z * c111;
            } else if (f.x > f.z) {
                return (1.0 - f.x) * c000 + (f.x - f.z) * lut3(n, r + 1, g, b) + (f.z - f.y) * lut3(n, r + 1, g, b + 1) + f.y * c111;
            }
            return (1.0 - f.z) * c000 + (f.z - f.x) * lut3(n, r, g, b + 1) + (f.x - f.y) * lut3(n, r + 1, g, b + 1) + f.y * c111;
        }
        if (f.z > f.y) {
            return (1.0 - f.z) * c000 + (f.z - f.y) * lut3(n, r, g, b + 1) + (f.y - f.x) * lut3(n, r, g + 1, b + 1) + f.x * c111;
        } else if (f.z > f.x) {
            return (1.0 - f.y) * c000 + (f.y - f.z) * lut3(n, r, g + 1, b) + (f.z - f.x) * lut3(n, r, g + 1, b + 1) + f.x * c111;
        }
        return (1.0 - f.y) * c000 + (f.y - f.x) * lut3(n, r, g + 1, b) + (f.x - f.z) * lut3(n, r + 1, g + 1, b) + f.z * c111;
    }
    let c00 = mix(lut3(n, r, g, b), lut3(n, r + 1, g, b), f.x);
    let c10 = mix(lut3(n, r, g + 1, b), lut3(n, r + 1, g + 1, b), f.x);
    let c01 = mix(lut3(n, r, g, b + 1), lut3(n, r + 1, g, b + 1), f.x);
    let c11 = mix(lut3(n, r, g + 1, b + 1), lut3(n, r + 1, g + 1, b + 1), f.x);
    return mix(mix(c00, c10, f.y), mix(c01, c11, f.y), f.z);
}

// One Selective Color range: its CMYK percentages (LUT row 0, 4 per range) weighted by `w`.
fn selective_row(r: i32, w: f32, c: vec3<f32>, relative: bool) -> vec3<f32> {
    let k = lut_at(r * 4 + 3) / 100.0;
    var d = vec3(lut_at(r * 4), lut_at(r * 4 + 1), lut_at(r * 4 + 2)) / 100.0 + k;
    if (relative) {
        d = d * (1.0 - c);
    } else {
        // Absolute: scaled by the room the ink has (adding: 2 × (1 − ink), removing: 2 × ink, capped at 1).
        d = d * select(min(2.0 * (1.0 - c), vec3(1.0)), min(2.0 * c, vec3(1.0)), d > vec3(0.0));
    }
    return select(vec3(0.0), d * w, w > 0.0);
}

// compose::adjust::selective_color (ranges × CMYK percentages in LUT row 0). Written without
// loops: FXC (D3D12) aborts compiling loops with dynamic indexing inside `adjust`'s switch.
fn selective_color(c: vec3<f32>, relative: bool) -> vec3<f32> {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    let md = c.r + c.g + c.b - mx - mn;
    var delta = selective_row(0, select(0.0, mx - md, c.r >= mx), c, relative);
    delta += selective_row(1, select(0.0, md - mn, c.b <= mn), c, relative);
    delta += selective_row(2, select(0.0, mx - md, c.g >= mx), c, relative);
    delta += selective_row(3, select(0.0, md - mn, c.r <= mn), c, relative);
    delta += selective_row(4, select(0.0, mx - md, c.b >= mx), c, relative);
    delta += selective_row(5, select(0.0, md - mn, c.g <= mn), c, relative);
    delta += selective_row(6, max((mn - 0.5) * 2.0, 0.0), c, relative);
    delta += selective_row(7, clamp(1.0 - abs(mx - 0.5) - abs(mn - 0.5), 0.0, 1.0), c, relative);
    delta += selective_row(8, max((0.5 - mx) * 2.0, 0.0), c, relative);
    return clamp(c - delta, vec3(0.0), vec3(1.0));
}

// Exposure on one channel (p = exposure scale, offset, gamma, transfer gamma). Per channel, not a
// loop over `c[i]`: FXC aborts on that inside `adjust`'s switch.
fn exposure(v: f32, p: vec4<f32>) -> f32 {
    if ((op.flags & F_HDR) != 0u) {
        let lin = v * p.x + p.y;
        if (p.z == 1.0) { return lin; }
        return sign(lin) * pow(abs(lin), 1.0 / p.z);
    }
    let lin = pow(max(t_decode(v, p.w) * p.x + p.y, 0.0), 1.0 / p.z);
    return clamp(t_encode(lin, p.w), 0.0, 1.0);
}

// Mirrors compose::adjust::levels_float; coefficients are master, R, G, B in LUT row 0.
fn levels_float(record: i32, v: f32) -> f32 {
    let base = record * 5;
    let t = (v - lut_at(base)) / max(lut_at(base + 1) - lut_at(base), 0.000001);
    let mapped = sign(t) * pow(abs(t), 1.0 / lut_at(base + 2));
    return lut_at(base + 3) + mapped * (lut_at(base + 4) - lut_at(base + 3));
}

fn tone_channel(row: i32, v: f32, identity: f32, extrapolate: f32) -> f32 {
    if (identity > 0.5) { return v; }
    // Mirrors compose::adjust::lut_extended: past 0..1 along the end segments' slopes, measured
    // over TONE_SLOPE_SPAN (16) table steps.
    if (extrapolate > 0.5 && abs(v) <= 3.0e38) {
        if (v < 0.0) {
            let a = textureLoad(lut_tex, vec2(0, row), 0).r;
            let b = textureLoad(lut_tex, vec2(16, row), 0).r;
            return a + v * (b - a) * (4095.0 / 16.0);
        }
        if (v > 1.0) {
            let a = textureLoad(lut_tex, vec2(4079, row), 0).r;
            let b = textureLoad(lut_tex, vec2(4095, row), 0).r;
            return b + (v - 1.0) * (b - a) * (4095.0 / 16.0);
        }
    }
    return lut(row, v);
}

fn adjust(c: vec3<f32>) -> vec3<f32> {
    let hdr = (op.flags & F_HDR) != 0u;
    let p0 = op.p0;
    let p1 = op.p1;
    let p2 = op.p2;
    let p3 = op.p3;
    switch op.kind {
        case 1: { return 1.0 - c; }                                            // Invert
        case 2: {                                                              // Threshold (compose::adjust::threshold_white)
            // p0.x = 8-bit level; p0.y = 1: 8-bit levels, 2: 16-bit samples against p0.z, 0: float.
            // Sums of 30 R + 59 G + 11 B over whole samples are exact in f32.
            var white = lum(c) * 255.0 >= p0.x;
            if p0.y > 0.5 {
                let q = select(32768.0, 255.0, p0.y < 1.5);
                let v = floor(clamp(c, vec3(0.0), vec3(1.0)) * q + 0.5);
                let s = 30.0 * v.r + 59.0 * v.g + 11.0 * v.b;
                white = select(s >= 100.0 * p0.z, s > 100.0 * p0.x - 50.0, p0.y < 1.5);
            }
            return vec3(select(0.0, 1.0, white));
        }
        case 3: {                                                              // Posterize (p0.x levels; p0.y = 1: 16-bit)
            if p0.y > 0.5 { return vec3(posterize16(c.r, p0.x), posterize16(c.g, p0.x), posterize16(c.b, p0.x)); }
            return vec3(posterize(c.r, p0.x), posterize(c.g, p0.x), posterize(c.b, p0.x));
        }
        case 4: {                                                              // B/C legacy: brightness before (p0.x) or after (p0.w) contrast around the pivot (p0.z); 32-bit unclipped
            let v = (c + p0.x - p0.z) * p0.y + p0.z + p0.w;
            if (hdr) { return v; }
            return clamp(v, vec3(0.0), vec3(1.0));
        }
        case 6: { return vec3(exposure(c.r, p0), exposure(c.g, p0), exposure(c.b, p0)); }  // Exposure
        case 7: { return vec3(tone_channel(0, c.r, p0.x, p0.w), tone_channel(1, c.g, p0.y, p0.w), tone_channel(2, c.b, p0.z, p0.w)); } // Levels / Curves / modern Brightness/Contrast (compose::adjust::modern_lut)
        case 17: { return vec3(levels_float(0, levels_float(1, c.r)), levels_float(0, levels_float(2, c.g)), levels_float(0, levels_float(3, c.b))); }
        case 8: {                                                              // Hue/Saturation
            let hsl = rgb_to_hsl(c);
            var hh: f32;
            var ss: f32;
            // Range edits (LUT rows indexed by the original hue), in full however dull the colour.
            var dh = 0.0;
            var ds = 0.0;
            var dl = 0.0;
            if (p1.x > 0.5) {
                dh = lut(0, hsl.x);
                ds = lut(1, hsl.x);
                dl = lut(2, hsl.x);
            }
            let sat = clamp(p0.y + ds, -1.0, 1.0);
            let light = clamp(p0.z, -1.0, 1.0);
            if (p0.w > 0.5) {
                // compose::adjust::hue_saturation: Colorize at the lightened / darkened lightness.
                var ll = hsl.z * (1.0 + light);
                if (light > 0.0) { ll = hsl.z + (1.0 - hsl.z) * light; }
                return hsl_to_rgb(rem_euclid(p0.x, 360.0) / 360.0, min(abs(sat), 1.0), ll);
            }
            // Lightness first, then hue and saturation of the result.
            var lc = c * (1.0 + light);
            if (light > 0.0) { lc = c + (1.0 - c) * light; }
            let lh = rgb_to_hsl(lc);
            hh = rem_euclid(lh.x + (p0.x + dh) / 360.0, 1.0);
            var rgb: vec3<f32>;
            if (hdr) {
                // 32-bit: the chroma scaled around the lightness, unclipped, by Photoshop's factor
                // in whole numbers (compose::adjust::hue_saturation_in, hdr_saturation_factor).
                var k: f32;
                if (sat <= 0.0) {
                    k = 1.0 - floor(-sat * 256.0 + 1e-4) / 256.0;
                } else {
                    let steps = min(u32(floor(sat * 254.0 + 1e-4)), 254u);
                    k = f32(min(65280u / (255u - steps), 32767u)) / 256.0;
                }
                let d = (max(max(lc.r, lc.g), lc.b) - min(min(lc.r, lc.g), lc.b)) * k;
                let lo = lh.z - d / 2.0;
                let hi = lh.z + d / 2.0;
                rgb = vec3(hue_ch(lo, hi, hh + 1.0 / 3.0), hue_ch(lo, hi, hh), hue_ch(lo, hi, hh - 1.0 / 3.0));
            } else {
                // Raising saturation divides by 1 - s; lowering it multiplies by 1 + s.
                if (sat > 0.0) {
                    ss = clamp(lh.y / max(1.0 - sat, 1.0 / 512.0), 0.0, 1.0);
                } else {
                    ss = clamp(lh.y * (1.0 + sat), 0.0, 1.0);
                }
                rgb = hsl_to_rgb(hh, ss, lh.z);
            }
            // compose::adjust::range_lightness: towards the brightest channel when raised, the darkest when lowered.
            let rl = clamp(dl, -1.0, 1.0);
            if (rl > 0.0) {
                rgb = rgb + (vec3(max(rgb.r, max(rgb.g, rgb.b))) - rgb) * rl;
            } else if (rl < 0.0) {
                rgb = rgb + (vec3(min(rgb.r, min(rgb.g, rgb.b))) - rgb) * -rl;
            }
            return rgb;
        }
        case 9: {                                                              // Vibrance
            // compose::adjust::vibrance_px: linear light (transfer p0.z), Vibrance (p0.x, boost
            // fit p1, p2.xyz) then Saturation (p0.y) towards 0.288 R + 0.712 G; p0.w the ceiling.
            var l = vec3(t_decode(c.r, p0.z), t_decode(c.g, p0.z), t_decode(c.b, p0.z));
            if (p0.x != 0.0) { l = vibrance_lin(l, p0.x, p1, p2.xyz); }
            if (p0.y != 0.0) {
                let g = 0.288 * l.r + 0.712 * l.g;
                l = clamp(vec3(g) + (1.0 + p0.y) * (l - vec3(g)), vec3(0.0), vec3(p0.w));
            }
            l = clamp(l, vec3(0.0), vec3(p0.w));
            return vec3(t_encode(l.r, p0.z), t_encode(l.g, p0.z), t_encode(l.b, p0.z));
        }
        case 10: {                                                             // Channel mixer (32-bit unclipped)
            let lo = select(0.0, -F32_MAX, hdr);
            let hi = select(1.0, F32_MAX, hdr);
            let r = clamp(dot(p0.xyz, c) + p0.w, lo, hi);
            if (p3.x > 0.5) { return vec3(r); }
            return vec3(r, clamp(dot(p1.xyz, c) + p1.w, lo, hi), clamp(dot(p2.xyz, c) + p2.w, lo, hi));
        }
        case 11: {                                                             // Photo filter
            // compose::adjust::photo_filter_matrix (rows p0..p2) in linear light, then SetLum.
            // 32-bit samples are linear already and stay unclipped.
            if (hdr) { return vec3(dot(p0.xyz, c), dot(p1.xyz, c), dot(p2.xyz, c)); }
            let g = p3.y;
            let lin = vec3(t_decode(c.r, g), t_decode(c.g, g), t_decode(c.b, g));
            var f = vec3(t_encode(dot(p0.xyz, lin), g), t_encode(dot(p1.xyz, lin), g), t_encode(dot(p2.xyz, lin), g));
            if (p3.x > 0.5) { f = set_lum(f, lum(c), 1.0); }
            return clamp(f, vec3(0.0), vec3(1.0));
        }
        case 12: {                                                             // Black & White
            // compose::adjust::black_white_gray: grey + secondary + primary parts, weighted.
            var w = array<f32, 6>(p0.x, p0.y, p0.z, p0.w, p1.x, p1.y);
            let mx = max(c.r, max(c.g, c.b));
            let mn = min(c.r, min(c.g, c.b));
            let mid = c.r + c.g + c.b - mx - mn;
            var primary = 4;
            if (c.r >= c.g && c.r >= c.b) { primary = 0; } else if (c.g >= c.b) { primary = 2; }
            var secondary = 5;
            if (c.b <= c.r && c.b <= c.g) { secondary = 1; } else if (c.r <= c.g) { secondary = 3; }
            // 32-bit: superwhites stay, up to Photoshop's 16
            let g = clamp(mn + (mid - mn) * w[secondary] / 100.0 + (mx - mid) * w[primary] / 100.0, 0.0, select(1.0, 16.0, hdr));
            if (p1.z > 0.5) {
                if (hdr) { return set_lum(p2.rgb, g, F32_MAX); }                // 32-bit: nothing clips at 1
                return clamp(set_lum(p2.rgb, g, 1.0), vec3(0.0), vec3(1.0));   // Color blend of the tint
            }
            return vec3(g);
        }
        case 13: {                                                             // Gradient map (driven by the W3C luminosity)
            var t = lum(c);
            if (p0.x > 0.5) { t = 1.0 - t; }
            var o = vec3(glut(0, t), glut(1, t), glut(2, t));
            if (p0.y > 0.5) { o = clamp(o + bayer4(adj_px) / 255.0, vec3(0.0), vec3(1.0)); }
            return o;
        }
        case 15: { return selective_color(c, p0.x > 0.5); }                       // Selective color
        case 16: {                                                             // Color lookup (3D LUT)
            var o = color_lookup(c, i32(p0.x), p0.y > 0.5);
            if (p0.z > 0.5) { o = clamp(o + bayer4(adj_px) / 255.0, vec3(0.0), vec3(1.0)); }
            return o;
        }
        case 18: {                                                             // Grain (compose::adjust::grain_px)
            let l = clamp(0.3 * c.r + 0.59 * c.g + 0.11 * c.b, 0.0, 1.0);
            let weight = 1.0 / 3.0 + 2.0 / 3.0 * 4.0 * l * (1.0 - l);
            let d = weight * grain_noise(adj_px, p0, p1);
            if (hdr) { return max(c + d, vec3(0.0)); }
            return clamp(c + d, vec3(0.0), vec3(1.0));
        }
        default: { return c; }
    }
}

// ---- fills ----------------------------------------------------------------------------------

fn gradient_t(d: vec2<i32>) -> f32 {
    // p0 = (angle°, scale, reverse, style), p1 = frame (x0, y0, w, h)
    let w = max(op.p1.z, 1.0);
    let h = max(op.p1.w, 1.0);
    // p2.xy: centre offset as a fraction of the bounds (gradient overlays; 0 for fills).
    let cx = op.p1.x + w / 2.0 + op.p2.x * w;
    let cy = op.p1.y + h / 2.0 + op.p2.y * h;
    let a = radians(op.p0.x);
    let s = sin(a);
    let c = cos(a);
    let dx = f32(d.x) + 0.5 - cx;
    let dy = f32(d.y) + 0.5 - cy;
    let along = dx * c - dy * s;
    let across = dx * s + dy * c;
    let len = max(sqrt((c * w) * (c * w) + (s * h) * (s * h)), 1.0) * max(op.p0.y, 1e-3);
    // effects::gradient_t: Linear / Reflected span the bounds' chord along the angle.
    let chord = max(min(w / max(abs(c), 1e-6), h / max(abs(s), 1e-6)), 1.0) * max(op.p0.y, 1e-3);
    // Linear / Reflected sample the pixel's top-left corner (effects::gradient_t).
    let corner = 0.5 * (c - s);
    var t: f32;
    switch i32(op.p0.w) {
        case 1: { t = sqrt(dx * dx + dy * dy) / (len / 2.0); }                  // Radial
        case 2: { t = rem_euclid((a - atan2(-dy, dx)) / 6.28318530718, 1.0); }   // Angle
        case 3: { t = abs((along - corner) / (chord / 2.0)); }                  // Reflected
        case 4: { t = (abs(along) + abs(across)) / (len / 2.0); }               // Diamond
        default: { t = (along - corner) / chord + 0.5; }                        // Linear
    }
    t = clamp(t, 0.0, 1.0);
    if (op.p0.z > 0.5) { t = 1.0 - t; }
    return t;
}

// photocraft_color::dither_noise: the gradient dither's position hash, in [0, 1).
fn dither_noise(d: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(d.x) * 0x9E3779B1u) ^ (bitcast<u32>(d.y) * 0x85EBCA77u);
    h = h ^ (h >> 15u);
    h = h * 0x2C1B3C6Du;
    h = h ^ (h >> 12u);
    return f32(h & 0xFFFFu) / 65535.0;
}

fn layer_texel(d: vec2<i32>) -> vec4<f32> {
    if ((op.flags & F_GRADIENT) != 0u) {
        let t = gradient_t(d);
        var c = vec4(glut(0, t), glut(1, t), glut(2, t), glut(3, t));
        // p2.w: dither (gradient fills), rounded to p2.z levels on integer documents.
        if (op.p2.w > 0.5) {
            var rgb = clamp(c.rgb + (dither_noise(d) - 0.5) / 255.0, vec3(0.0), vec3(1.0));
            if (op.p2.z > 0.0) { rgb = floor(rgb * op.p2.z + 0.5) / op.p2.z; }
            c = vec4(rgb, c.a);
        }
        return c;
    }
    if ((op.flags & F_TEX) != 0u) {
        let q = d - op.tex_origin;
        if (inside(q, op.tex_size)) {
            return textureLoad(layer_tex, q, 0);
        }
    }
    return op.color;
}

// ---- passes ---------------------------------------------------------------------------------

// A layer's own pixels (raster / fill), times its mask.
@fragment
fn fs_content(in: VOut) -> @location(0) vec4<f32> {
    let d = doc_px(local(in.pos));
    var c = layer_texel(d);
    c.a = c.a * mask_value(d);
    return c;
}

// Multiply alpha of A by the mask (isolated group content).
@fragment
fn fs_mask(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    var c = textureLoad(tex_a, p, 0);
    let m = mask_value(doc_px(p));
    if (op.p0.x > 0.5) {
        // Line Thinning: erases where its mask is, at its opacity (compose erase_atop).
        c.a = c.a * (1.0 - clamp(m * op.opacity, 0.0, 1.0));
    } else {
        c.a = c.a * m;
    }
    return c;
}

// blend_into(backdrop = b, src = s, mode, opacity) at chunk pixel p, including Dissolve.
fn blend_px(p: vec2<i32>, b: vec4<f32>, src: vec4<f32>) -> vec4<f32> {
    var s = src;
    if (s.a <= 0.0) { return b; }
    if (op.mode == M_DISSOLVE) {
        s.a = select(0.0, 1.0, dissolve_noise(doc_px(p)) < s.a * op.opacity * op.fill);
        return composite(M_NORMAL, b, s, 1.0);
    }
    return composite_fill(op.mode, b, s, op.opacity, op.fill, (op.flags & F_TEXT_GAMMA) != 0u);
}

// blend_into(backdrop = A, src = B, mode, opacity), including Dissolve.
@fragment
fn fs_blend(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    return blend_px(p, textureLoad(tex_a, p, 0), textureLoad(tex_b, p, 0));
}

// fs_content then fs_blend in one pass: the layer's own pixels (times its mask) blended straight
// onto A, without writing them to a chunk texture and reading them back.
@fragment
fn fs_layerblend(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let d = doc_px(p);
    var s = layer_texel(d);
    s.a = s.a * mask_value(d);
    return blend_px(p, textureLoad(tex_a, p, 0), s);
}

// The pixel at document pixel d of an extra layer of fs_layerbatch: an unmasked plain layer whose
// pixels are in texture `t` (0: tex_b, 1: tex_c, 2: map_tex). Three vec4 of the record describe
// it: geo = (texture origin x, y, size w, h), color = its colour outside the texture,
// prm = (opacity, fill, mode, 1 when it has a texture), all whole numbers stored as floats.
fn batch_texel(t: i32, d: vec2<i32>, geo: vec4<f32>, color: vec4<f32>, prm: vec4<f32>) -> vec4<f32> {
    let q = d - vec2<i32>(geo.xy);
    if (prm.w > 0.5 && inside(q, vec2<i32>(geo.zw))) {
        if (t == 0) {
            return textureLoad(tex_b, q, 0);
        } else if (t == 1) {
            return textureLoad(tex_c, q, 0);
        }
        return textureLoad(map_tex, q, 0);
    }
    return color;
}

// One extra layer of fs_layerbatch (see batch_texel) blended onto b at document pixel d.
fn batch_layer(t: i32, d: vec2<i32>, b: vec4<f32>, geo: vec4<f32>, color: vec4<f32>, prm: vec4<f32>) -> vec4<f32> {
    let s = batch_texel(t, d, geo, color, prm);
    if (s.a <= 0.0) { return b; }
    return composite_fill(i32(prm.z), b, s, prm.x, prm.y, false);
}

// batch_layer of a Normal layer outside Lab documents.
fn batch_layer_normal(t: i32, d: vec2<i32>, b: vec4<f32>, geo: vec4<f32>, color: vec4<f32>, prm: vec4<f32>) -> vec4<f32> {
    let s = batch_texel(t, d, geo, color, prm);
    if (s.a <= 0.0) { return b; }
    return composite_normal_fill(b, s, prm.x, prm.y);
}

// fs_layerblend of this pass's layer, then `op.kind` (at most 3) more plain layers: consecutive
// LayerBlend passes the executor draws as one, reading and writing the chunk once for all of them.
@fragment
fn fs_layerbatch(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let d = doc_px(p);
    var s = layer_texel(d);
    s.a = s.a * mask_value(d);
    var b = blend_px(p, textureLoad(tex_a, p, 0), s);
    if (op.kind >= 1) { b = batch_layer(0, d, b, op.p0, op.p1, op.p2); }
    if (op.kind >= 2) { b = batch_layer(1, d, b, op.p3, op.q0, op.q1); }
    if (op.kind >= 3) { b = batch_layer(2, d, b, op.q2, op.q3, op.q4); }
    return b;
}

// fs_layerbatch for a run of Normal layers without text gamma, outside Lab documents.
@fragment
fn fs_layerbatch_normal(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let d = doc_px(p);
    var s = layer_texel(d);
    s.a = s.a * mask_value(d);
    var b = textureLoad(tex_a, p, 0);
    if (s.a > 0.0) { b = composite_normal_fill(b, s, op.opacity, op.fill); }
    if (op.kind >= 1) { b = batch_layer_normal(0, d, b, op.p0, op.p1, op.p2); }
    if (op.kind >= 2) { b = batch_layer_normal(1, d, b, op.p3, op.q0, op.q1); }
    if (op.kind >= 3) { b = batch_layer_normal(2, d, b, op.q2, op.q3, op.q4); }
    return b;
}

// composite_atop(base = A, src = B): blend as if the base were opaque, keep its alpha.
@fragment
fn fs_atop(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let base = textureLoad(tex_a, p, 0);
    if (base.a <= 0.0) { return base; }
    let s = textureLoad(tex_b, p, 0);
    if (op.mode == M_DISSOLVE) {
        return select(base, vec4(s.rgb, base.a), dissolve_noise(doc_px(p)) < s.a * op.opacity * op.fill);
    }
    // Fill inside the blend of the special eight, Opacity as coverage (composite_fill).
    let r = composite_fill(op.mode, vec4(base.rgb, 1.0), s, op.opacity, op.fill, (op.flags & F_TEXT_GAMMA) != 0u);
    return vec4(r.rgb, base.a);
}

// Adjustment applied to A (transparent pixels untouched).
// ---- Chromatic Aberration (compose::adjust::chromatic) ------------------------------------
//
// It reads neighbouring pixels: the executor draws every chunk grown by the layers' reach, so
// the samples it needs lie inside the chunk. Samples are clamped to the canvas and the chunk.

const CA_BLUR_KIND: i32 = 21;
const CA_KIND: i32 = 22;

// The canvas (p2: x0, y0, x1, y1) within this chunk: the pixels samples are clamped to.
fn ca_lo() -> vec2<i32> { return max(vec2<i32>(op.p2.xy), chunk.origin); }
fn ca_hi() -> vec2<i32> { return min(vec2<i32>(op.p2.zw), chunk.origin + chunk.size) - vec2<i32>(1, 1); }

// One direction of the softness blur (p0: sigma, radius, 0 across / 1 down, 1 when A is the
// straight backdrop). Out: premultiplied red, premultiplied blue, alpha (compose `Planes`).
fn ca_blur(p: vec2<i32>) -> vec4<f32> {
    let sigma = op.p0.x;
    let radius = i32(op.p0.y);
    let dir = select(vec2<i32>(1, 0), vec2<i32>(0, 1), op.p0.z > 0.5);
    let first = op.p0.w > 0.5;
    let lo = ca_lo();
    let hi = ca_hi();
    let d = doc_px(p);
    var total = 0.0;
    for (var t = -radius; t <= radius; t++) {
        total += exp(-f32(t * t) / (2.0 * sigma * sigma));
    }
    var acc = vec3<f32>(0.0);
    for (var t = -radius; t <= radius; t++) {
        let k = exp(-f32(t * t) / (2.0 * sigma * sigma)) / total;
        let q = clamp(d + dir * t, lo, hi) - chunk.origin;
        let s = textureLoad(tex_a, q, 0);
        if (first) {
            acc += k * vec3(s.r * s.a, s.b * s.a, s.a);
        } else {
            acc += k * s.rgb;
        }
    }
    return vec4(acc, 0.0);
}

fn ca_smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if (e1 <= e0) { return select(0.0, 1.0, x >= e1); }
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// Channel `c` (0 red, 1 blue) at document position `s`, bilinear and premultiplied, from the
// backdrop (tex_a, straight) or the blurred planes (tex_b). x: the value, y: 1 when any tap had alpha.
fn ca_sample(s: vec2<f32>, c: i32, blurred: bool) -> vec2<f32> {
    let lo = vec2<f32>(ca_lo());
    let hi = vec2<f32>(ca_hi());
    let q = clamp(s, lo, hi);
    let q0 = floor(q);
    let t = q - q0;
    let q1 = min(q0 + vec2(1.0, 1.0), hi);
    var num = 0.0;
    var den = 0.0;
    for (var i = 0; i < 4; i++) {
        let x = select(q0.x, q1.x, (i & 1) == 1);
        let y = select(q0.y, q1.y, i >= 2);
        let k = select(1.0 - t.x, t.x, (i & 1) == 1) * select(1.0 - t.y, t.y, i >= 2);
        if (k <= 0.0) { continue; }
        let l = vec2<i32>(i32(x), i32(y)) - chunk.origin;
        if (blurred) {
            let v = textureLoad(tex_b, l, 0);
            num += k * select(v.r, v.g, c == 1);
            den += k * v.b;
        } else {
            let v = textureLoad(tex_a, l, 0);
            num += k * select(v.r, v.b, c == 1) * v.a;
            den += k * v.a;
        }
    }
    if (den > 1e-6) { return vec2(num / den, 1.0); }
    return vec2(0.0, 0.0);
}

// p0: centre x, y, centre-to-corner distance, falloff; p1: red shift, blue shift, offset x, y;
// p2: canvas; p3.x: 1 with softness (blurred planes in tex_b).
fn ca_px(p: vec2<i32>) -> vec4<f32> {
    let c = textureLoad(tex_a, p, 0);
    let d = doc_px(p);
    if (c.a <= 0.0 || d.x < i32(op.p2.x) || d.y < i32(op.p2.y) || d.x >= i32(op.p2.z) || d.y >= i32(op.p2.w)) { return c; }
    let fx = f32(d.x) - op.p0.x;
    let fy = f32(d.y) - op.p0.y;
    let dist = sqrt(fx * fx + fy * fy);
    let rho = dist / op.p0.z;
    let f = op.p0.w;
    var m = 1.0;
    if (f > 0.0) { m = ca_smoothstep(f * 0.5, f, rho); }
    if (m <= 0.0) { return c; }
    var u = vec2(0.0, 0.0);
    if (dist > 0.0) { u = vec2(fx, fy) / dist; }
    let soft = op.p3.x > 0.5;
    var out = c;
    for (var ch = 0; ch < 2; ch++) {
        let radial = select(op.p1.x, op.p1.y, ch == 1);
        let sign = select(1.0, -1.0, ch == 1);
        let r = radial * rho * m;
        let dv = u * r + sign * op.p1.zw * m;
        let s = vec2<f32>(d) - dv;
        let sharp = ca_sample(s, ch, false);
        var v = sharp;
        if (soft) {
            let k = min(sqrt(dv.x * dv.x + dv.y * dv.y), 1.0);
            let blur = ca_sample(s, ch, true);
            if (sharp.y > 0.5 && blur.y > 0.5) {
                v = vec2(sharp.x + (blur.x - sharp.x) * k, 1.0);
            } else if (blur.y > 0.5) {
                v = blur;
            }
        }
        if (v.y > 0.5) {
            if (ch == 0) { out.r = v.x; } else { out.b = v.x; }
        }
    }
    return out;
}

// ---- Blur (compose::adjust::blur) -------------------------------------------------------------
//
// Weighted pixels, [colour x weight, weight], go through the passes of `blur::kernel::passes`;
// every pixel weighs in by its alpha and, with Exclude Masked Areas, the layer's mask. Pixels
// outside the canvas (p2) or the chunk are left out. p1 of the passes that read the second mask
// (the pass's mask): 1 when it sets the strength, the focal distance, its scale, the full size.

const BLUR_PREPARE: i32 = 0;
const BLUR_FILL: i32 = 1;
const BLUR_TAPS: i32 = 2;
const BLUR_STREAK: i32 = 3;

fn blur_inside(d: vec2<i32>) -> bool {
    return d.x >= i32(op.p2.x) && d.y >= i32(op.p2.y) && d.x < i32(op.p2.z) && d.y < i32(op.p2.w);
}

// `blur::mask_weight` of the layer's mask.
fn blur_mask(d: vec2<i32>, t: f32) -> f32 {
    let m = clamp(mask_value(d), 0.0, 1.0);
    if (t <= 0.0) { return m; }
    return max(clamp((m - t) / max(1.0 - t, 1e-3), 0.0, 1.0), 1e-3 * m);
}

// The strength at a document pixel (off the canvas, its nearest pixel's).
fn blur_amount(d: vec2<i32>) -> f32 {
    if (op.p1.x < 0.5) { return 1.0; }
    let q = clamp(d, vec2<i32>(op.p2.xy), vec2<i32>(op.p2.zw) - vec2<i32>(1, 1));
    let v = min(abs(mask_value(q) - op.p1.y) * op.p1.z, 1.0);
    // p1.x 2: through the amount curve, the LUT's last row.
    if (op.p1.x > 1.5) { return lut(i32(textureDimensions(lut_tex).y) - 1, v); }
    return v;
}

fn blur_load(d: vec2<i32>) -> vec4<f32> {
    let l = d - chunk.origin;
    if (!inside(l, chunk.size)) { return vec4<f32>(0.0); }
    return textureLoad(tex_a, l, 0);
}

fn blur_tap(i: i32) -> vec3<f32> {
    let row = i / 1365;
    let x = (i - row * 1365) * 3;
    return vec3(textureLoad(lut_tex, vec2(x, row), 0).r, textureLoad(lut_tex, vec2(x + 1, row), 0).r, textureLoad(lut_tex, vec2(x + 2, row), 0).r);
}

// p0: edge threshold, highlight threshold, boost, 1 for the alpha's own run; p1: linear, transfer.
fn blur_prepare(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    if (!blur_inside(d)) { return vec4<f32>(0.0); }
    let c = textureLoad(tex_a, p, 0);
    let m = blur_mask(d, op.p0.x);
    let k = clamp(c.a, 0.0, 1.0) * m;
    if (op.p0.w > 0.5) { return vec4(k, 0.0, 0.0, m); }
    var gain = k;
    if (op.p0.z > 0.0) {
        gain = k * (1.0 + op.p0.z * clamp((gray(c.rgb) - op.p0.y) / max(1.0 - op.p0.y, 1e-3), 0.0, 1.0));
    }
    var rgb = c.rgb;
    if (op.p1.x > 0.5) { rgb = vec3(t_decode(c.r, op.p1.y), t_decode(c.g, op.p1.y), t_decode(c.b, op.p1.y)); }
    return vec4(rgb * gain, k);
}

// Fill Reach: A plus what the mask hides there, in the visible colours near it (B). C: backdrop.
fn blur_fill(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    let s = textureLoad(tex_a, p, 0);
    let f = textureLoad(tex_b, p, 0);
    if (!blur_inside(d) || f.a <= 1e-6) { return s; }
    let add = clamp(textureLoad(tex_c, p, 0).a, 0.0, 1.0) * (1.0 - blur_mask(d, op.p0.x)) * min(f.a * 20.0, 1.0);
    return s + vec4(f.rgb * (add / f.a), add);
}

// p0: how many taps, Surface's range (0: none; B is then the backdrop).
fn blur_taps(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    let k = blur_amount(d);
    if (k <= 0.0) { return textureLoad(tex_a, p, 0); }
    let range = op.p0.y;
    var own = vec3<f32>(0.0);
    if (range > 0.0 && blur_inside(d)) { own = textureLoad(tex_b, p, 0).rgb; }
    var acc = vec4<f32>(0.0);
    let n = i32(op.p0.x);
    for (var i = 0; i < n; i++) {
        let t = blur_tap(i);
        // Between pixels under a strength mask, as in `blur::gather_at`.
        let o = t.xy * k;
        let between = op.p1.x > 0.5 && range <= 0.0;
        let b = select(floor(o + 0.5), floor(o), between);
        let u = select(vec2<f32>(0.0), o - b, between);
        for (var j = 0; j < 4; j++) {
            let c = vec2<i32>(j & 1, j >> 1u);
            var g = t.z * select(1.0 - u.x, u.x, c.x == 1) * select(1.0 - u.y, u.y, c.y == 1);
            if (g <= 0.0) { continue; }
            let q = d + vec2<i32>(b) + c;
            let s = blur_load(q);
            if (s.a <= 0.0) { continue; }
            if (op.p1.x > 0.5) { g = g * min(2.0 * blur_amount(q) / k, 1.0); }
            if (range > 0.0) {
                let v = abs(s.rgb / s.a - own);
                g = g * max(1.0 - max(max(v.r, v.g), v.b) * range, 0.0);
            }
            acc += g * s;
        }
    }
    return acc;
}

// p0: 0 straight, 1 around, 2 outward; length, step, corner distance. p3: centre, direction.
fn blur_streak(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    let k = blur_amount(d);
    if (k <= 0.0) { return textureLoad(tex_a, p, 0); }
    let kind = i32(op.p0.x);
    let f = vec2<f32>(d) - op.p3.xy;
    var len = op.p0.y * k;
    if (kind > 0) { len = len * (sqrt(f.x * f.x + f.y * f.y) / op.p0.w); }
    let n = max(ceil(len / op.p0.z), 1.0);
    let turn = op.p0.y * k / op.p0.w;
    var acc = vec4<f32>(0.0);
    for (var j = 0; j <= i32(n); j++) {
        let t = f32(j) / n - 0.5;
        var o = op.p3.zw * (op.p0.y * k * t);
        if (kind == 1) {
            let a = turn * t;
            let s = sin(a);
            let h = sin(a * 0.5);
            let c = -2.0 * h * h;
            o = vec2(f.x * c - f.y * s, f.x * s + f.y * c);
        } else if (kind == 2) {
            o = f * (turn * t);
        }
        let b = floor(o);
        let u = o - b;
        for (var q = 0; q < 4; q++) {
            let c = vec2<i32>(q & 1, q >> 1u);
            var g = select(1.0 - u.x, u.x, c.x == 1) * select(1.0 - u.y, u.y, c.y == 1);
            let at = d + vec2<i32>(b) + c;
            if (op.p1.x > 0.5) { g = g * min(2.0 * blur_amount(at) / k, 1.0); }
            acc += g * blur_load(at);
        }
    }
    return acc / (n + 1.0);
}

// `blur::noise`
fn blur_noise(d: vec2<i32>, c: u32) -> f32 {
    let h = grain_hash(d.x, d.y, 101u + select(c, 0u, op.p0.z > 0.5));
    if (op.p0.y > 0.5) {
        return (f32((h & 255u) + ((h >> 8u) & 255u) + ((h >> 16u) & 255u) + (h >> 24u)) - 510.0) * (0.25 / 147.8);
    }
    return f32(h & 0xffffu) / 65536.0 - 0.5;
}

// `blur::mix_alpha`
fn mix_alpha(a: vec4<f32>, b: vec4<f32>, k: f32) -> vec4<f32> {
    let j = 1.0 - k;
    if (a.a == b.a) { return vec4(a.rgb * j + b.rgb * k, a.a); }
    let wa = a.a * j;
    let wb = b.a * k;
    if (wa + wb <= 0.0) { return vec4<f32>(0.0); }
    return vec4((a.rgb * wa + b.rgb * wb) / (wa + wb), wa + wb);
}

// The backdrop A with the blurred colours B and, with p3.z, the blurred alpha C. p0: noise,
// Gaussian, one channel, whether values can pass white; p3: linear, transfer.
fn blur_resolve(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    let c = textureLoad(tex_a, p, 0);
    let soft = op.p3.z > 0.5;
    if (!blur_inside(d) || (c.a <= 0.0 && !soft)) { return c; }
    var ease = 1.0;
    if (op.p1.x > 0.5) { ease = min(blur_amount(d) * op.p1.w, 1.0); }
    let acc = textureLoad(tex_b, p, 0);
    if (ease <= 0.0 || acc.a <= 1e-6) { return c; }
    var v = acc.rgb / acc.a;
    if (op.p3.x > 0.5) { v = vec3(t_encode(v.r, op.p3.y), t_encode(v.g, op.p3.y), t_encode(v.b, op.p3.y)); }
    if (op.p0.x > 0.0) { v = max(v + vec3(blur_noise(d, 0u), blur_noise(d, 1u), blur_noise(d, 2u)) * op.p0.x, vec3(0.0)); }
    if (op.p0.w > 0.5 && (op.flags & F_HDR) == 0u) { v = min(v, vec3(1.0)); }
    var a = c.a;
    if (soft) {
        let s = textureLoad(tex_c, p, 0);
        if (s.a > 1e-6) { a = clamp(s.r / s.a, 0.0, 1.0); }
    }
    if (ease < 1.0) { return mix_alpha(c, vec4(v, a), ease); }
    return vec4(v, a);
}

// ---- Clean Greys (compose::adjust::greys) -----------------------------------------------------
//
// The steps of `greys::steps`, in this kernel because they read around a pixel as Blur's do. Past
// the canvas (p2) or the chunk the last pixel goes on. p0.x of most: the darkest grey.

const GREYS_PREPARE: i32 = 5;
const GREYS_LINE: i32 = 6;
const GREYS_TONE: i32 = 7;
const GREYS_RIM: i32 = 8;
const GREYS_DIVIDE: i32 = 9;
const GREYS_STROKE: i32 = 11;
const GREYS_NONE: f32 = 1.0;

fn greys_px(d: vec2<i32>) -> vec2<i32> {
    let q = clamp(d, vec2<i32>(op.p2.xy), vec2<i32>(op.p2.zw) - vec2<i32>(1, 1)) - chunk.origin;
    return clamp(q, vec2<i32>(0, 0), chunk.size - vec2<i32>(1, 1));
}

fn greys_encode(c: vec3<f32>) -> vec3<f32> {
    if (op.p0.y > 0.5) { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)); }
    return c;
}

fn greys_light(d: vec2<i32>) -> f32 {
    let c = textureLoad(tex_a, greys_px(d), 0);
    let a = clamp(c.a, 0.0, 1.0);
    return clamp(clamp(gray(greys_encode(c.rgb)), 0.0, 1.0) * a + 1.0 - a, 0.0, 1.0);
}

fn greys_step(x: f32, a: f32, b: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn greys_prepare(d: vec2<i32>) -> vec4<f32> {
    return vec4(greys_light(d));
}

// p0: how far per channel, p1: -1 the least, 1 the most, 0 keep; p3: the direction.
fn greys_line(d: vec2<i32>) -> vec4<f32> {
    let own = textureLoad(tex_a, greys_px(d), 0);
    var lo = own;
    var hi = own;
    let dir = vec2<i32>(op.p3.xy);
    let most = i32(max(max(op.p0.x, op.p0.y), max(op.p0.z, op.p0.w)));
    for (var i = 1; i <= most; i++) {
        let s = textureLoad(tex_a, greys_px(d + dir * i), 0);
        let t = textureLoad(tex_a, greys_px(d - dir * i), 0);
        let on = op.p0 >= vec4<f32>(f32(i));
        lo = select(lo, min(lo, min(s, t)), on);
        hi = select(hi, max(hi, max(s, t)), on);
    }
    return select(select(own, lo, op.p1 < vec4<f32>(0.0)), hi, op.p1 > vec4<f32>(0.0));
}

// A: [grey, the closing without light specks, ink, the closing]. The flat spot is measured here.
fn greys_tone(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    let s = textureLoad(tex_a, p, 0);
    var lo = s.x;
    var hi = s.x;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = textureLoad(tex_a, greys_px(d + vec2<i32>(x, y)), 0).x;
            lo = min(lo, q);
            hi = max(hi, q);
        }
    }
    let f = op.p0.x;
    let flat_spot = (1.0 - greys_step(hi - lo, 0.03, 0.075)) * greys_step(s.x, f * 0.8, f);
    let paper = s.y + (s.w - s.y) * max(greys_step(s.y, f * 0.7, f), greys_step(s.w, 0.45, 0.6));
    let own = paper + (min(paper, s.x) - paper) * flat_spot;
    return vec4(own, GREYS_NONE + (own - GREYS_NONE) * greys_step(flat_spot, 0.35, 0.65), greys_step(paper, f * 0.7, f), s.z);
}

fn greys_rim(p: vec2<i32>) -> vec4<f32> {
    let s = textureLoad(tex_a, p, 0);
    let v = textureLoad(tex_b, p, 0).x;
    let near = min(s.x, s.y);
    let t = near + (s.x - near) * greys_step(v - s.y, 0.012, 0.03);
    return vec4(t, t, s.zw);
}

fn greys_divide(p: vec2<i32>) -> vec4<f32> {
    let s = textureLoad(tex_a, p, 0);
    let v = textureLoad(tex_b, p, 0).x;
    let f = op.p0.x;
    let up = 1.0 + (s.y - 1.0) * greys_step(s.y, f * 0.7, f);
    let paper = up + (s.x - up) * s.z;
    let ink = s.w * (1.0 - greys_step(s.w, f * 0.6, f));
    let k = clamp((v - ink) / max(paper - ink, 0.02), 0.0, 1.0);
    let out = clamp((k - 0.03) / (0.95 - 0.03), 0.0, 1.0);
    return vec4(out, out, 0.0, 0.0);
}

// The line art a stroke reads: white past the canvas with p3.y.
fn greys_art(d: vec2<i32>) -> f32 {
    if (op.p3.y > 0.5 && !blur_inside(d)) { return 1.0; }
    return textureLoad(tex_a, greys_px(d), 0).x;
}

// Complete Clean: how light the darkest stroke through the pixel is. p0, p1: the pixels of a stroke
// along each direction, p3.x: how many steps apart.
fn greys_stroke(d: vec2<i32>) -> vec4<f32> {
    var dirs = array<vec2<i32>, 8>(
        vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1), vec2<i32>(1, -1),
        vec2<i32>(2, 1), vec2<i32>(1, 2), vec2<i32>(2, -1), vec2<i32>(1, -2));
    let k = textureLoad(tex_a, greys_px(d), 0).x;
    var best = 1.0;
    var back: array<f32, 20>;
    for (var s = 0; s < 8; s++) {
        var count = op.p0[s & 3];
        if (s > 3) { count = op.p1[s & 3]; }
        let n = min(i32(count), 20);
        let dir = dirs[s] * i32(op.p3.x);
        back[0] = k;
        for (var i = 1; i < n; i++) { back[i] = max(back[i - 1], greys_art(d - dir * i)); }
        var on = k;
        best = min(best, back[n - 1]);
        for (var i = 1; i < n; i++) {
            on = max(on, greys_art(d + dir * i));
            best = min(best, max(on, back[n - 1 - i]));
        }
    }
    return vec4(k, k, best, k);
}

// The picture A and its line art B. p0: 1 to fade faint marks, plus 2 for all but strokes (p3.xy)
// and dark marks (p3.zw) as far as the mask says, linear light, where faint marks are gone and
// whole; p1: the lines' exponent, 1 to keep colours, 1 when the exponent is the darkness', how
// far a pixel's own darkness counts in a Complete Clean.
fn greys_resolve(p: vec2<i32>, d: vec2<i32>) -> vec4<f32> {
    let c = textureLoad(tex_a, p, 0);
    if (!blur_inside(d) || c.a <= 0.0) { return c; }
    let s = textureLoad(tex_b, p, 0);
    var k = s.x;
    var keep = 1.0;
    var most = 1.0;
    if (op.p0.x == 1.0 || op.p0.x == 3.0) {
        keep = greys_step(1.0 - s.y, op.p0.z, op.p0.w);
        most = greys_step(1.0 - min(s.y, s.z), op.p0.z, op.p0.w);
    }
    if (op.p0.x > 1.5) {
        var strict = max(greys_step(1.0 - s.z, op.p3.x, op.p3.y), greys_step(1.0 - s.w, op.p3.z, op.p3.w));
        if (op.p1.w > 0.0) { strict *= greys_step(1.0 - k, 0.3 * op.p1.w, 0.7 * op.p1.w); }
        keep = keep + (min(strict, most) - keep) * clamp(mask_value(d), 0.0, 1.0);
    }
    k = 1.0 - (1.0 - k) * keep;
    if (op.p1.z > 0.5 && k < 1.0) { k = 1.0 - pow(1.0 - k, op.p1.x); }
    else if (op.p1.x != 1.0 && k > 0.0 && op.p1.z < 0.5) { k = pow(k, op.p1.x); }
    let a = min(c.a, 1.0);
    var v = clamp((k - (1.0 - a)) / a, 0.0, 1.0);
    let e = greys_encode(c.rgb);
    if (op.p0.y > 0.5) { v = pow(v, 2.2); }
    var color = 0.0;
    if (op.p1.y > 0.5) { color = greys_step(max(max(e.r, e.g), e.b) - min(min(e.r, e.g), e.b), 0.06, 0.16); }
    return vec4(v * (1.0 - color) + c.rgb * color, c.a);
}

@fragment
fn fs_blur(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let d = doc_px(p);
    var out = vec4<f32>(0.0);
    if (op.kind == BLUR_PREPARE) { out = blur_prepare(p, d); }
    else if (op.kind == BLUR_FILL) { out = blur_fill(p, d); }
    else if (op.kind == BLUR_TAPS) { out = blur_taps(p, d); }
    else if (op.kind == BLUR_STREAK) { out = blur_streak(p, d); }
    else if (op.kind == GREYS_PREPARE) { out = greys_prepare(d); }
    else if (op.kind == GREYS_LINE) { out = greys_line(d); }
    else if (op.kind == GREYS_TONE) { out = greys_tone(p, d); }
    else if (op.kind == GREYS_RIM) { out = greys_rim(p); }
    else if (op.kind == GREYS_DIVIDE) { out = greys_divide(p); }
    else if (op.kind == GREYS_STROKE) { out = greys_stroke(d); }
    else if (op.kind > GREYS_DIVIDE) { out = greys_resolve(p, d); }
    else { out = blur_resolve(p, d); }
    return out;
}

@fragment
fn fs_adjust(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    if (op.kind == CA_BLUR_KIND) { return ca_blur(p); }
    if (op.kind == CA_KIND) { return ca_px(p); }
    let c = textureLoad(tex_a, p, 0);
    if (c.a <= 0.0) { return c; }
    adj_px = doc_px(p);
    return vec4(adjust(c.rgb), c.a);
}

// Mix an adjusted result B back over the original A with blend mode, opacity and mask.
// Both ordinary and clipped adjustments use this pass, retaining the original alpha.
@fragment
fn fs_adjmix(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let b = textureLoad(tex_a, p, 0);
    var k = op.opacity * mask_value(doc_px(p));
    if (k <= 0.0) { return b; }
    var a = textureLoad(tex_b, p, 0);
    if (op.kind == SHADING_KIND) {
        // Shading: opacity × mask is the shadow amount; the shaded colour goes in at full
        // strength (compose::composite_layer).
        if (b.a <= 0.0) { return b; }
        a = vec4(shading_px(b.rgb, k), b.a);
        k = 1.0;
    } else if (op.kind == LIGHTING_KIND) {
        // Lighting, likewise: opacity × mask is the light amount.
        if (b.a <= 0.0) { return b; }
        a = vec4(lighting_px(b.rgb, k), b.a);
        k = 1.0;
    } else if ((op.flags & F_AMOUNT_COVER) != 0u) {
        k = 1.0;
    }
    if ((op.flags & F_ALPHA) != 0u) {
        // compose::blend_back_alpha: Blur with Blur Transparency.
        if (op.mode == M_DISSOLVE) { k = select(0.0, 1.0, dissolve_noise(doc_px(p)) < k); }
        if (k <= 0.0) { return b; }
        return mix_alpha(b, vec4(a.rgb + (blend_rgb(op.mode, b.rgb, a.rgb) - a.rgb) * b.a, a.a), k);
    }
    if (op.mode == M_DISSOLVE) {
        return select(b, vec4(a.rgb, b.a), dissolve_noise(doc_px(p)) < k);
    }
    // Fill below 100% in one of the special eight (compose::blend_back, psblend::blend_rgb_fill):
    // the result pulled toward the mode's neutral colour; Hard Mix (cb - f(1 - cs)) / (1 - f).
    let f = clamp(op.fill, 0.0, 1.0);
    let special = f < 1.0 && fill_is_special(op.mode);
    var cs = a.rgb;
    if (special) {
        var neutral = 0.0;
        if (op.mode == 5 || op.mode == 6) { neutral = 1.0; }
        if (op.mode == 16 || op.mode == 17) { neutral = 0.5; }
        cs = vec3(neutral) + (a.rgb - vec3(neutral)) * f;
    }
    var bl = blend_rgb(op.mode, b.rgb, cs);
    if (special && op.mode == 19) { bl = clamp((b.rgb - f * (vec3(1.0) - a.rgb)) / (1.0 - f), vec3(0.0), vec3(1.0)); }
    // Keep bounded adjustment results exact at full coverage over HDR backdrops.
    return vec4(b.rgb * (1.0 - k) + bl * k, b.a);
}

// Pass-through group coverage mixes premultiplied colour, then returns straight alpha.
@fragment
fn fs_lerp(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let a = textureLoad(tex_a, p, 0);
    let b = textureLoad(tex_b, p, 0);
    if ((op.flags & F_FX_MASK) != 0u) {
        // compose::effects: the effect's coverage times its own mask. Compositing is affine in
        // the coverage, so that is the painted result mixed back towards the one before it
        // (premultiplied), or for the outside strokes' accumulators the values themselves.
        let k = mask_value(doc_px(p));
        let a0 = select(a, vec4(0.0), op.p0.y > 0.5);
        if (op.p0.x > 0.5) {
            return a0 + (b - a0) * k;
        }
        let pa = vec4(a0.rgb * a0.a, a0.a);
        let pm = pa + (vec4(b.rgb * b.a, b.a) - pa) * k;
        if (pm.a <= 0.0) { return vec4(0.0); }
        return vec4(pm.rgb / pm.a, pm.a);
    }
    if ((op.flags & F_QUANT) != 0u) {
        return floor(a * op.p0.x + 0.5) / op.p0.x;
    }
    if ((op.flags & F_CHANNELS) != 0u) {
        return a + (b - a) * op.p0;
    }
    if ((op.flags & F_ADD_DIFF) != 0u) {
        // compose: pass-through group + (with clipped − without), premultiplied.
        let c = textureLoad(tex_c, p, 0);
        var pm = vec4(a.rgb * a.a, a.a) + vec4(b.rgb * b.a, b.a) - vec4(c.rgb * c.a, c.a);
        let al = clamp(pm.a, 0.0, 1.0);
        if (al <= 0.0) { return vec4(0.0); }
        return vec4(clamp(pm.rgb / al, vec3(0.0), vec3(1.0)), al);
    }
    if ((op.flags & F_BLEND_IF) != 0u) {
        // compose::apply_blend_if: "This Layer" is C (the layer's own content with its masks, or an
        // adjustment's result before Opacity, #9542), B when p4.y is set; "Underlying Layer" is A.
        var this_px = b;
        if (op.p4.y < 0.5) {
            this_px = textureLoad(tex_c, p, 0);
        }
        let k = blend_if_weight(this_px, a);
        if (k >= 1.0) {
            return b;
        }
        let alpha = a.a + (b.a - a.a) * k;
        if (alpha <= 0.0) { return vec4(0.0); }
        return vec4(clamp((a.rgb * a.a + (b.rgb * b.a - a.rgb * a.a) * k) / alpha, vec3(0.0), vec3(1.0)), alpha);
    }
    let k = op.opacity * mask_value(doc_px(p));
    let wa = a.a * (1.0 - k);
    let wb = b.a * k;
    let alpha = wa + wb;
    if (alpha <= 0.0) { return vec4(0.0); }
    return vec4((a.rgb * wa + b.rgb * wb) / alpha, alpha);
}

// ---- Blend If (photocraft_doc::BlendRange, compose::blend_if_weight) ---------------------------

// 0 at or below `lo`, 1 at or above `hi`; a hard step at `lo` when unsplit.
fn bi_ramp(lo: f32, hi: f32, x: f32) -> f32 {
    if (hi <= lo) {
        return select(0.0, 1.0, x >= lo);
    }
    return clamp((x - lo) / (hi - lo), 0.0, 1.0);
}

// How much of value `v` (0..255) shows through range `e` (0 = Gray, then the channels) on side
// `s` (0 = this layer, 1 = underlying). The ranges are packed by `plan::blend_if_params`.
fn bi_weight(e: u32, s: u32, v: f32) -> f32 {
    var f = array<vec4<f32>, 4>(op.p0, op.p1, op.p2, op.p3);
    let i = (e * 2u + s) * 2u;
    let black = f[i / 4u][i % 4u];
    let white = f[(i + 1u) / 4u][(i + 1u) % 4u];
    let b_lo = floor(black / 256.0);
    let b_hi = black - b_lo * 256.0;
    let w_lo = floor(white / 256.0);
    let w_hi = white - w_lo * 256.0;
    return bi_ramp(b_lo, b_hi, v) * bi_ramp(255.0 - w_hi, 255.0 - w_lo, 255.0 - v);
}

// The product of every range over the layer's own colour and the colour beneath it (a side
// without content, alpha 0, doesn't count). `p4.x` marks a one-channel document.
fn blend_if_weight(this_px: vec4<f32>, under: vec4<f32>) -> f32 {
    var k = 1.0;
    for (var s = 0u; s < 2u; s = s + 1u) {
        let px = select(this_px, under, s == 1u);
        if (px.a <= 0.0) {
            continue;
        }
        // compose::blend_if_level: a value on a level's 16-bit step (Photoshop's 0..32768,
        // round(c × 32768 / 255)) is that level, as Photoshop compares Blend If (#9521); every
        // 8-bit level is on its own step, a few millionths of GPU drift included.
        let x = clamp(px.rgb, vec3(0.0), vec3(1.0));
        let raw = x * 255.0;
        let level = round(raw);
        let v = select(raw, level, round(x * 32768.0) == round(level * 32768.0 / 255.0));
        if (op.p4.x > 0.5) {
            k = k * bi_weight(0u, s, v.r) * bi_weight(1u, s, v.r);
        } else {
            // compose::blend_if_gray: (30 R + 59 G + 11 B) / 100, rounded half down on whole levels.
            let sum = 30.0 * v.r + 59.0 * v.g + 11.0 * v.b;
            let gray = select(sum / 100.0, floor((sum + 49.0) / 100.0), all(v == round(v)));
            k = k * bi_weight(0u, s, gray) * bi_weight(1u, s, v.r) * bi_weight(2u, s, v.g) * bi_weight(3u, s, v.b);
        }
        if (k <= 0.0) {
            return 0.0;
        }
    }
    return k;
}

// ---- layer effects (compose::effects::composite_with_effects) -------------------------------

const INSIDE_EPS: f32 = 0.5 / 255.0;

// Effect map value at document pixel `d` (`outside` beyond the map's region, like
// `FxMaps::crop`).
fn map_value(d: vec2<i32>, outside: f32) -> f32 {
    let q = d - op.map_origin;
    if (inside(q, op.map_size)) {
        return textureLoad(map_tex, q, 0).r;
    }
    return outside;
}

fn wrap(i: i32, n: i32) -> i32 {
    return ((i % n) + n) % n;
}

// One bilinear, wrapping, premultiplied tap at tile coordinates (u, v) (Tile::sample_premul).
fn pattern_tap(u0: f32, v0: f32) -> vec4<f32> {
    let u = u0 - 0.5;
    let v = v0 - 0.5;
    let x0 = floor(u);
    let y0 = floor(v);
    let fx = u - x0;
    let fy = v - y0;
    let tw = i32(op.p4.y);
    let th = i32(op.p4.z);
    let ix = i32(x0);
    let iy = i32(y0);
    var acc = vec4(0.0);
    let wy = array<f32, 2>(1.0 - fy, fy);
    let wx = array<f32, 2>(1.0 - fx, fx);
    for (var j = 0; j < 2; j++) {
        if (wy[j] == 0.0) { continue; }
        for (var i = 0; i < 2; i++) {
            if (wx[i] == 0.0) { continue; }
            acc += textureLoad(pat_tex, vec2(wrap(ix + i, tw), wrap(iy + j, th)), 0) * (wx[i] * wy[j]);
        }
    }
    return acc;
}

// compose::pattern::Tile::sample_area through Placement::map. p3 = (origin, cos, sin),
// p4 = (1 / scale, tile w, tile h); `pat_tex` holds premultiplied RGBA. Below 100 % a pixel
// averages n x n taps over its footprint (n = ceil(1 / scale), at most 8), like the CPU.
fn pattern_sample(d: vec2<i32>) -> vec4<f32> {
    var n = 1;
    if (op.p4.x > 1.0) { n = i32(min(ceil(op.p4.x), 8.0)); }
    let c = op.p3.z;
    let s = op.p3.w;
    var acc = vec4(0.0);
    for (var j = 0; j < n; j++) {
        for (var i = 0; i < n; i++) {
            let ox = (f32(i) + 0.5) / f32(n) - 0.5;
            let oy = (f32(j) + 0.5) / f32(n) - 0.5;
            let dx = f32(d.x) + 0.5 + ox - op.p3.x;
            let dy = f32(d.y) + 0.5 + oy - op.p3.y;
            acc += pattern_tap((dx * c - dy * s) * op.p4.x, (dx * s + dy * c) * op.p4.x);
        }
    }
    acc = acc / f32(n * n);
    if (acc.a <= 0.0) { return vec4(0.0); }
    return vec4(acc.rgb / acc.a, min(acc.a, 1.0));
}

// Effect paint colour at `d`: p2.z = 0 solid (`color`), 1 gradient (stops in `lut_tex`),
// 2 pattern (4, a glow's gradient, is resolved in `fs_fxpaint`).
fn fx_color(d: vec2<i32>) -> vec4<f32> {
    let kind = i32(op.p2.z);
    if (kind == 1) {
        let t = gradient_t(d);
        return vec4(glut(0, t), glut(1, t), glut(2, t), glut(3, t));
    }
    if (kind == 2) {
        return pattern_sample(d);
    }
    return op.color;
}

// effects::paint: blend an effect's colour `s` (alpha = colour alpha × coverage × opacity) into
// `dst` at document pixel `d`. Dissolve takes the effect fully or not at all (effects::dissolves_in).
fn fx_composite(d: vec2<i32>, dst: vec4<f32>, s: vec4<f32>) -> vec4<f32> {
    if (op.mode == M_DISSOLVE) {
        if (dissolve_noise(d) < s.a) { return composite(M_NORMAL, dst, vec4(s.rgb, 1.0), 1.0); }
        return dst;
    }
    return composite(op.mode, dst, s, 1.0);
}

// Effect chain steps (`kind`): 0 A at `opacity` × alpha; 1 an opaque copy of A (a clipping base
// for clipped layers' effects); 2 A's colour with alpha `opacity` inside B's shape (the layer
// before its interior effects); 3 A with its alpha × B's alpha (the shape's own alpha); 4 the
// vector stroke C over A, relative to the shape B, at `opacity`; 5 A's colour with alpha
// `opacity` × A's alpha relative to B's (the layer within a filled shape's outline); 6 the
// outside-stroke coverage seed (0, A's alpha); 7 A with alpha joined with the effect shape (map).
@fragment
fn fs_fxinit(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let c = textureLoad(tex_a, p, 0);
    switch op.kind {
        case 1: { return vec4(c.rgb, 1.0); }
        case 2: { return vec4(c.rgb, select(0.0, op.opacity, c.a > INSIDE_EPS)); }
        case 3: { return vec4(c.rgb, c.a * min(textureLoad(tex_b, p, 0).a, 1.0)); }
        case 4: {
            let a = textureLoad(tex_b, p, 0).a;
            let s = textureLoad(tex_c, p, 0);
            if (s.a <= 0.0 || a <= INSIDE_EPS) { return c; }
            return fx_composite(doc_px(p), c, vec4(s.rgb, op.opacity * min(s.a / a, 1.0)));
        }
        case 5: {
            let a = textureLoad(tex_b, p, 0).a;
            if (a <= INSIDE_EPS) { return vec4(c.rgb, 0.0); }
            return vec4(c.rgb, op.opacity * min(c.a / a, 1.0));
        }
        case 6: { return vec4(0.0, c.a, 0.0, 0.0); }
        case 7: { return vec4(c.rgb, max(c.a, map_value(doc_px(p), 0.0))); }
        default: { return vec4(c.rgb, c.a * op.opacity); }
    }
}

// effects::outline_share: an outside stroke's share of an edge pixel the outline covers `cov` of,
// beneath a layer of alpha `l` (disjoint areas).
fn outline_share(cov: f32, l: f32) -> f32 {
    let outside = max(1.0 - clamp(cov, 0.0, 1.0), 0.0);
    if (outside <= 1e-6) { return 0.0; }
    let rest = 1.0 - clamp(l, 0.0, 1.0);
    if (rest <= 1e-6) { return 1.0; }
    return min(outside / rest, 1.0);
}

// effects::paint: composite `colour × coverage × opacity` into A. B is the layer (its alpha `a`
// is the effect shape). Coverage `kind`: 0 the effect map, 1 full; then F_KNOCKOUT m × (1 − a k)
// (k = `p4.w`),
// F_GATE inside ? m : 0, F_REL inside ? min(m / a, 1) : 0, F_STROKE_OUT inside ? (vector ? 0 : 1)
// : m. F_REPLACE: the paint replaces A by the coverage instead of blending over it.
@fragment
fn fs_fxpaint(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let d = doc_px(p);
    let dst = textureLoad(tex_a, p, 0);
    let a = textureLoad(tex_b, p, 0).a;
    let inside_shape = a > INSIDE_EPS;
    var m = 1.0;
    if (op.kind == 0) { m = map_value(d, op.p2.w); }
    if ((op.flags & F_KNOCKOUT) != 0u) { m = m * (1.0 - a * op.p4.w); }
    if ((op.flags & F_GATE) != 0u && !inside_shape) { m = 0.0; }
    if ((op.flags & F_REL) != 0u) {
        if (inside_shape) { m = min(m / a, 1.0); } else { m = 0.0; }
    }
    if ((op.flags & F_STROKE_OUT) != 0u && inside_shape) {
        m = select(1.0, 0.0, (op.flags & F_VECTOR) != 0u);
    }
    if (i32(op.p2.z) == 4) {
        // effects::paint_glow: the gradient at 1 - strength, opaque from strength 1 / gain (p0.x).
        let k = min(m * op.p0.x, 1.0) * op.opacity;
        if (k <= 0.0) { return dst; }
        let t = 1.0 - clamp(m, 0.0, 1.0);
        return fx_composite(d, dst, vec4(glut(0, t), glut(1, t), glut(2, t), glut(3, t) * k));
    }
    let k = m * op.opacity;
    if (k <= 0.0) { return dst; }
    let c = fx_color(d);
    if ((op.flags & F_REPLACE) != 0u) {
        // effects.rs: a Normal inside stroke knocks the layer out by its coverage and adds the
        // stroke (`layer × (1 − coverage) + stroke × opacity × coverage`, premultiplied), also on
        // Lab documents (no CIELAB mix).
        let sa = c.a * k;
        if (sa <= 0.0) { return dst; }
        let kept = dst.a * (1.0 - clamp(m, 0.0, 1.0));
        let ao = kept + sa;
        return vec4((dst.rgb * kept + c.rgb * sa) / ao, min(ao, 1.0));
    }
    return fx_composite(d, dst, vec4(c.rgb, c.a * k));
}

// Outside strokes (A = the exterior result before them, B = the layer, C = coverage so far in
// `.r` and, along a filled shape's outline (F_OUTLINE), the layer's alpha in `.g`, D
// (`layer_tex`) = accumulated premultiplied colour). Each stroke takes its band × opacity not yet
// covered above it; `kind` 0 accumulates that share of the stroke blended over A at full
// coverage, `kind` 1 the coverage.
@fragment
fn fs_fxstroke(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let d = doc_px(p);
    let a = textureLoad(tex_b, p, 0).a;
    let outline = (op.flags & F_OUTLINE) != 0u;
    let first = (op.flags & F_FIRST) != 0u;
    var cover = 0.0;
    var lay_a = 0.0;
    let vector = (op.flags & F_VECTOR) != 0u;
    if (!first || outline || !vector) {
        let cv = textureLoad(tex_c, p, 0);
        cover = cv.r;
        lay_a = cv.g;
    }
    var k = map_value(d, 0.0);
    if (outline) {
        k = k * outline_share(a, lay_a);
    } else if (a > INSIDE_EPS) {
        // Pixel layers: the stroke shows beneath only through the part the shape leaves
        // (`effects.rs`): (1 - a) / (1 - layer alpha), none beneath a fully covered pixel.
        if (vector) {
            k = 0.0;
        } else {
            k = k * outline_share(a, lay_a);
        }
    }
    var cov = k * op.opacity;
    if (op.mode == M_DISSOLVE) {
        // effects.rs: a Dissolve stroke covers each pixel fully or not at all.
        cov = select(0.0, 1.0, cov > 0.0 && dissolve_noise(d) < cov);
    }
    let share = cov * (1.0 - cover);
    if (op.kind == 1) { return vec4(cover + share, lay_a, 0.0, 0.0); }
    var acc = vec4(0.0);
    if (!first) { acc = textureLoad(layer_tex, p, 0); }
    if (share > 0.0) {
        let base = textureLoad(tex_a, p, 0);
        var bl = base;
        if (i32(op.p2.z) != 3) {
            let c = fx_color(d);
            bl = composite(op.mode, base, vec4(c.rgb, c.a), 1.0);
        }
        acc += share * vec4(bl.rgb * bl.a, bl.a);
    }
    return acc;
}

// Resolve outside strokes: A = exterior result, B = accumulated colour, C = coverage.
@fragment
fn fs_fxstrokeend(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let w = textureLoad(tex_a, p, 0);
    let cover = textureLoad(tex_c, p, 0).r;
    if (cover <= 0.0) { return w; }
    let acc = textureLoad(tex_b, p, 0);
    let k = 1.0 - min(cover, 1.0);
    let alpha = w.a * k + acc.a;
    if (alpha <= 0.0) { return w; }
    return vec4((w.rgb * w.a * k + acc.rgb) / alpha, min(alpha, 1.0));
}

fn mix_premul(a: vec4<f32>, b: vec4<f32>, k: f32) -> vec4<f32> {
    let alpha = a.a + (b.a - a.a) * k;
    if (alpha <= 0.0) { return vec4(0.0); }
    return vec4((a.rgb * a.a + (b.rgb * b.a - a.rgb * a.a) * k) / alpha, alpha);
}

// The layer with its interior effects (B) over the exterior result (A) in the layer's mode, then
// layer opacity against the backdrop C. F_ATOP: C is a clipping base: effects were painted over
// it as if opaque and the base keeps its alpha.
@fragment
fn fs_fxmerge(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    var w = textureLoad(tex_a, p, 0);
    var l = textureLoad(tex_b, p, 0);
    let c = textureLoad(tex_c, p, 0);
    if ((op.flags & F_LAYER_SHAPE) != 0u) {
        // fs_fxinit INIT_INSIDE then INIT_ALPHA, on the shape in B.
        l = vec4(l.rgb, select(0.0, op.p0.x, l.a > INSIDE_EPS) * min(l.a, 1.0));
    }
    if (l.a > 0.0 && (op.flags & F_NO_LAYER) == 0u) { w = composite_g(op.mode, w, l, 1.0, (op.flags & F_TEXT_GAMMA) != 0u); }
    let atop = (op.flags & F_ATOP) != 0u;
    var before = c;
    if (atop) { before = vec4(c.rgb, 1.0); }
    var o: vec4<f32>;
    if (op.mode == M_DISSOLVE) {
        // Match the CPU effects compositor: opacity gates the completed stack, not
        // its individual colours or alpha. Use document coordinates across chunks.
        o = select(before, w, dissolve_noise(doc_px(p)) < op.opacity);
    } else {
        o = mix_premul(before, w, op.opacity);
    }
    if (atop) {
        if (c.a > 0.0) { return vec4(o.rgb, c.a); }
        return c;
    }
    return o;
}

// The cached stack above a boundary (`suffix.rs`) applied to its backdrop A. That stack is
// affine in the premultiplied backdrop x: with F0, F1 and F2 (B, C, layer_tex) the stack rendered
// over transparent, opaque black and opaque white, it gives F0 + (F1 - F0) x.a + (F2 - F1) x.rgb.
@fragment
fn fs_suffix(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let x = textureLoad(tex_a, p, 0);
    let f0 = textureLoad(tex_b, p, 0);
    let f1 = textureLoad(tex_c, p, 0);
    let f2 = textureLoad(layer_tex, p, 0);
    let c0 = f0.rgb * f0.a;
    let c1 = f1.rgb * f1.a;
    let c2 = f2.rgb * f2.a;
    let a = f0.a + (f1.a - f0.a) * x.a;
    if (a <= 0.0) { return vec4(0.0); }
    return vec4((c0 + (c1 - c0) * x.a + (c2 - c1) * (x.rgb * x.a)) / a, a);
}

// ---- effect maps (compose::effects::build_maps) ----------------------------------------------
//
// Targets cover the effect region (`chunk` = region origin and size); reads outside it return 0,
// like `Map::get`. Each kernel mirrors one step of the CPU map builders. The shape and its
// distance fields come from the CPU (`compose::layer_shape`, `compose::effects::distance_field`).

fn ra(p: vec2<i32>) -> f32 {
    if (inside(p, chunk.size)) { return textureLoad(tex_a, p, 0).r; }
    return 0.0;
}
fn mout(v: f32) -> vec4<f32> { return vec4(v, 0.0, 0.0, 1.0); }

// Map::shifted by whole pixels: p0 = (dx, dy, outside, invert (1 - a before shifting)).
@fragment
fn fs_mshift(in: VOut) -> @location(0) vec4<f32> {
    let s = local(in.pos) - vec2<i32>(i32(op.p0.x), i32(op.p0.y));
    if (!inside(s, chunk.size)) { return mout(op.p0.z); }
    var v = textureLoad(tex_a, s, 0).r;
    if (op.p0.w > 0.5) { v = 1.0 - v; }
    return mout(v);
}

// effects::dilate: inside (distance < 0) min(A + r, 1), else max(A, clamp(r + 0.5 - dist_outside));
// B = distances, p0.x = r.
@fragment
fn fs_mdilate(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let a = textureLoad(tex_a, p, 0).r;
    let d = textureLoad(tex_b, p, 0).r;
    if (d < 0.0) { return mout(min(a + op.p0.x, 1.0)); }
    return mout(max(a, clamp(op.p0.x + 0.5 - d, 0.0, 1.0)));
}

// effects::blur, one separable pass: p0 = (vertical, radius); weights in LUT row 0; zero outside
// the region.
@fragment
fn fs_mblur(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let r = i32(op.p0.y);
    var step = vec2(1, 0);
    var n = chunk.size.x;
    var c = p.x;
    if (op.p0.x > 0.5) {
        step = vec2(0, 1);
        n = chunk.size.y;
        c = p.y;
    }
    var acc = 0.0;
    for (var k = 0; k <= 2 * r; k++) {
        let i = c + k - r;
        if (i >= 0 && i < n) {
            acc += textureLoad(tex_a, p + step * (k - r), 0).r * textureLoad(lut_tex, vec2(k, 0), 0).r;
        }
    }
    return mout(acc);
}

// Precise glow from a distance map (`effects::glow_map`): p0 = (solid, soft). Coverage is 0.5 at
// the edge falling to 0 at `size + 1` px centre to centre (the field is 0.5 px short of that),
// solid within the spread / choke.
@fragment
fn fs_mglow(in: VOut) -> @location(0) vec4<f32> {
    let d = textureLoad(tex_a, local(in.pos), 0).r + 0.5;
    var m = 0.5 * clamp(1.0 - (d - op.p0.x) / op.p0.y, 0.0, 1.0);
    if (d <= op.p0.x) { m = 1.0; }
    return mout(m);
}

// Last step of a coverage map: p0 = (|A - B| (satin), 1 - v (1: before the contour, 2: after it,
// as a centre-source inner glow), contour (LUT row 0), × shape (`layer_tex`)); p1.x = Noise
// (`effects::noise`: the coverage speckled by the document-coordinate hash, before × shape).
@fragment
fn fs_mfinish(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    var v = textureLoad(tex_a, p, 0).r;
    if (op.p0.x > 0.5) { v = abs(v - textureLoad(tex_b, p, 0).r); }
    if (op.p0.y > 0.5 && op.p0.y < 1.5) { v = 1.0 - v; }
    if (op.p0.z > 0.5) { v = lut(0, v); }
    if (op.p0.y > 1.5) { v = 1.0 - v; }
    if (op.p1.x > 0.0 && v > 0.0) { v = clamp(v * (1.0 + (dissolve_noise(doc_px(p)) - 0.5) * 2.0 * op.p1.x), 0.0, 1.0); }
    if (op.p0.w > 0.5) { v = v * textureLoad(layer_tex, p, 0).r; }
    return mout(v);
}

// Chiselled bevel height from A = dist_inside, B = dist_outside (`effects::bevel_chisel_h`):
// p0 = (paint (0 outer, 1 both / emboss, 2 inner), size, Chisel Soft).
@fragment
fn fs_mbevelh(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let din = textureLoad(tex_a, p, 0).r;
    let dout = textureLoad(tex_b, p, 0).r;
    let size = op.p0.y;
    var h: f32;
    // The ramp spans size + 1 px, from half a pixel beyond the edge (`effects::bevel_chisel_h`).
    let ramp = size + 1.0;
    let soft = op.p0.z > 0.5;
    switch i32(op.p0.x) {
        case 0: {
            if (soft) {
                h = select((size + 2.0) / ramp, 1.0 - clamp((dout + 0.5) / ramp, 0.0, 1.0), dout > 0.0);
            } else {
                let top = (size + 2.0) / ramp;
                h = select(top, clamp((size + 1.5 - dout) / ramp, 0.0, top), dout > 0.0);
            }
        }
        case 1: {
            let half = size / 2.0 + 0.5;
            if (din > 0.0) {
                h = 0.5 + 0.5 * clamp(din / half, 0.0, 1.0);
            } else {
                h = 0.5 - 0.5 * clamp(dout / half, 0.0, 1.0);
            }
        }
        default: {
            if (soft) {
                h = select(0.0, clamp((din + 1.5) / ramp, 0.0, (size + 2.0) / ramp), din > 0.0);
            } else {
                h = select(0.0, clamp((din + 0.5) / ramp, 0.0, 1.0), din > 0.0);
            }
        }
    }
    return mout(h);
}

// Bevel shading of the blurred height map A over shape S (`layer_tex`): p0 = light vector,
// sin(altitude); p1 = (depth, outer, shadow (else highlight), contour (LUT row 0)).
@fragment
fn fs_mbevelshade(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let s = textureLoad(layer_tex, p, 0).r;
    // effects::bevel_maps' on_bevel: the height above BEVEL_H_EPS (emboss styles: or a
    // 4-neighbour's).
    var hmax = ra(p);
    // p3.x: an outer chisel bevel, which also reaches one pixel past its ramp.
    if (op.p1.y > 1.5 || op.p3.x > 0.5) {
        hmax = max(max(hmax, max(ra(p + vec2(1, 0)), ra(p - vec2(1, 0)))), max(ra(p + vec2(0, 1)), ra(p - vec2(0, 1))));
    }
    let outside = select(0.0, 1.0, s < 1.0 - INSIDE_EPS && hmax > 1e-5);
    // p1.y: 0 inside (× alpha), 1 under the edge and outside (outer bevel), 2 / 3 emboss / pillow
    // emboss (inside where the shape is, plus the outside half, flipped for pillow, × 1 − alpha).
    if (op.p1.y < 0.5) { return mout(bevel_part(p, op.p1.x, s)); }
    if (op.p1.y < 1.5) { return mout(bevel_part(p, op.p1.x, outside)); }
    var inner = 0.0;
    if (s > INSIDE_EPS) { inner = bevel_part(p, op.p1.x, s); }
    let od = select(op.p1.x, -op.p1.x, op.p1.y > 2.5);
    return mout(inner + bevel_part(p, od, outside) * (1.0 - min(s, 1.0)));
}

// One bevel shading value (`bevel_maps`' shade_into): highlight (p1.z = 0) or shadow amount for
// height-gradient scale `depth`, times `region`, with the shading through the gloss contour.
fn bevel_part(p: vec2<i32>, depth: f32, region: f32) -> f32 {
    let gx = (ra(p + vec2(1, 0)) - ra(p - vec2(1, 0))) * 0.5 * depth;
    let gy = (ra(p + vec2(0, 1)) - ra(p - vec2(0, 1))) * 0.5 * depth;
    let n = vec3(-gx, -gy, 1.0);
    let len = sqrt(n.x * n.x + n.y * n.y + 1.0);
    let shade = (n.x * op.p0.x + n.y * op.p0.y + n.z * op.p0.z) / len;
    let se = op.p0.w;
    var k = shade - se;
    // effects::bevel_maps: the gloss contour maps the shading, a flat face's as the neutral (#7360).
    if (op.p1.w > 0.5) { k = lut(0, shade) - lut(0, se); }
    var v = 0.0;
    if (op.p1.z > 0.5) {
        if (k <= 0.0) { v = clamp(-k / max(se, 1e-3), 0.0, 1.0) * region; }
    } else if (k > 0.0) {
        v = clamp(k / max(1.0 - se, 1e-3), 0.0, 1.0) * region;
    }
    return v;
}

// Bevel texture (`effects::bevel_height`): A + k × luminance of the pattern (× its alpha; 1 −
// that when inverted); p0 = (k, invert), placement in p3 / p4 as for pattern paints.
@fragment
fn fs_mbeveltex(in: VOut) -> @location(0) vec4<f32> {
    let p = local(in.pos);
    let c = pattern_sample(doc_px(p));
    var l = (0.299 * c.r + 0.587 * c.g + 0.114 * c.b) * c.a;
    if (op.p0.y > 0.5) { l = 1.0 - l; }
    return mout(textureLoad(tex_a, p, 0).r + op.p0.x * l);
}

// Stroke band from a distance map: clamp(width + 0.5 - d), p0.x = width.
@fragment
fn fs_mstroke(in: VOut) -> @location(0) vec4<f32> {
    let d = textureLoad(tex_a, local(in.pos), 0).r;
    return mout(clamp(op.p0.x + 0.5 - d, 0.0, 1.0));
}
