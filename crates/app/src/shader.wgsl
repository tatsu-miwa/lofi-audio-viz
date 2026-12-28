struct Uniforms {
    grid_w: u32,
    grid_h: u32,
    glyph_count: u32,
    cell_mode: u32, // 0 = glyph, 1 = pixel
    // Letterboxed/integer-scaled display rectangle in normalized window coords [0..1]
    rect_x: f32,
    rect_y: f32,
    rect_w: f32,
    rect_h: f32,
    bg_color: vec4<f32>,
    hud_len: u32,
    hud_scale: u32, // screen pixels per font pixel
}

struct Cell {
    glyph_idx: u32,
    color_rgba: u32,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read> cells: array<Cell>;
@group(0) @binding(2) var atlas_tex: texture_2d<f32>;
@group(0) @binding(3) var<storage, read> hud: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    // Fullscreen triangle covering clip space [-1..1].
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    // Top-left origin UV [0..1].
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

fn unpack_rgba8(packed: u32) -> vec4<f32> {
    let r = f32(packed & 0xFFu) / 255.0;
    let g = f32((packed >> 8u) & 0xFFu) / 255.0;
    let b = f32((packed >> 16u) & 0xFFu) / 255.0;
    let a = f32((packed >> 24u) & 0xFFu) / 255.0;
    return vec4<f32>(r, g, b, a);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Status text sits on top of the grid, at its own pixel scale so it stays
    // readable at every grid resolution.
    if (u.hud_len > 0u) {
        let s = i32(u.hud_scale);
        // Position in font pixels, relative to the first character.
        let p = vec2<i32>(floor(in.pos.xy / f32(s))) - vec2<i32>(8, 8);
        let width = i32(u.hud_len) * 8;
        if (p.x >= -3 && p.y >= -3 && p.x < width + 3 && p.y < 11) {
            if (p.x >= 0 && p.y >= 0 && p.x < width && p.y < 8) {
                let glyph = hud[p.x / 8];
                let texel = vec2<i32>(i32(glyph) * 8 + p.x % 8, p.y);
                if (textureLoad(atlas_tex, texel, 0).r > 0.5) {
                    return vec4<f32>(1.0, 1.0, 1.0, 1.0);
                }
            }
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
    }

    // Black letterbox bars outside the scaled grid rectangle.
    let local = (in.uv - vec2<f32>(u.rect_x, u.rect_y)) / vec2<f32>(u.rect_w, u.rect_h);
    if (local.x < 0.0 || local.x >= 1.0 || local.y < 0.0 || local.y >= 1.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let gx_f = local.x * f32(u.grid_w);
    let gy_f = local.y * f32(u.grid_h);
    let gx = min(u32(floor(gx_f)), u.grid_w - 1u);
    let gy = min(u32(floor(gy_f)), u.grid_h - 1u);
    let cell = cells[gy * u.grid_w + gx];
    let fg = unpack_rgba8(cell.color_rgba);

    // Solid pixel mode: fill the whole cell with the palette color.
    if (u.cell_mode == 1u) {
        return fg;
    }

    // Glyph mode: nearest-neighbor integer texel lookup into the 8x8 bitmap strip atlas.
    let cell_fx = fract(gx_f);
    let cell_fy = fract(gy_f);
    let px = min(u32(floor(cell_fx * 8.0)), 7u);
    let py = min(u32(floor(cell_fy * 8.0)), 7u);
    let glyph = min(cell.glyph_idx, u.glyph_count - 1u);
    let mask = textureLoad(atlas_tex, vec2<i32>(i32(glyph * 8u + px), i32(py)), 0).r;

    if (mask > 0.5) {
        return fg;
    }
    return u.bg_color;
}
