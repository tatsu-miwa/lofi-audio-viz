use font8x8::{BASIC_FONTS, UnicodeFonts};

pub const GLYPH_WIDTH: usize = 8;
pub const GLYPH_HEIGHT: usize = 8;

/// Ordered glyph set baked into the atlas texture (1D horizontal strip of 8x8 tiles).
/// Combines ASCII density ramp ` .:-=+*#%@` and CP437 block shades `░▒▓█`.
pub const ATLAS_CHARS: &[char] = &[
    ' ', '.', ':', '-', '=', '+', '*', '#', '%', '@', '░', '▒', '▓', '█',
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphRamp {
    /// Classic ASCII density ramp: ` .:-=+*#%@`
    Ascii,
    /// CP437 block shading ramp: ` ░▒▓█`
    Blocks,
    /// Hybrid ramp blending fine ASCII punctuation with chunky blocks.
    Hybrid,
}

impl GlyphRamp {
    pub fn indices(self) -> &'static [u32] {
        match self {
            // Indices into ATLAS_CHARS:
            // 0:' ', 1:'.', 2:':', 3:'-', 4:'=', 5:'+', 6:'*', 7:'#', 8:'%', 9:'@',
            // 10:'░', 11:'▒', 12:'▓', 13:'█'
            GlyphRamp::Ascii => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
            GlyphRamp::Blocks => &[0, 10, 11, 12, 13],
            GlyphRamp::Hybrid => &[0, 1, 2, 10, 5, 11, 7, 12, 9, 13],
        }
    }

    /// Maps normalized cell intensity `[0.0, 1.0]` to an atlas glyph index.
    #[inline]
    pub fn map_intensity(self, intensity: f32) -> u32 {
        let ramp = self.indices();
        let clamped = intensity.clamp(0.0, 1.0);
        let pos = (clamped * (ramp.len() - 1) as f32).round() as usize;
        ramp[pos.min(ramp.len() - 1)]
    }
}

/// Printable ASCII is appended after `ATLAS_CHARS` for on-screen text.
const TEXT_BASE: u32 = ATLAS_CHARS.len() as u32;
const TEXT_FIRST: u32 = ' ' as u32;
const TEXT_LAST: u32 = '~' as u32;

/// Atlas index of a text character. Non-ASCII falls back to a plain equivalent.
pub fn text_glyph(ch: char) -> u32 {
    let code = match ch {
        ' '..='~' => ch as u32,
        'é' => 'e' as u32,
        _ => '?' as u32,
    };
    TEXT_BASE + code - TEXT_FIRST
}

/// Generated 8-bit monochrome glyph atlas (`R8Unorm`).
pub struct GlyphAtlas {
    pub width: u32,
    pub height: u32,
    pub glyph_count: u32,
    pub pixels: Vec<u8>,
}

/// CP437-style 8x8 dithered shade bitmaps for reliable block rendering.
/// Each byte is one row, LSB = leftmost pixel (matching `font8x8` convention).
const BLOCK_LIGHT: [u8; 8] = [0x11, 0x44, 0x11, 0x44, 0x11, 0x44, 0x11, 0x44]; // ░
const BLOCK_MED: [u8; 8] = [0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA]; // ▒
const BLOCK_DARK: [u8; 8] = [0xEE, 0xBB, 0xEE, 0xBB, 0xEE, 0xBB, 0xEE, 0xBB]; // ▓
const BLOCK_FULL: [u8; 8] = [0xFF; 8]; // █

fn glyph_bitmap(ch: char) -> [u8; 8] {
    match ch {
        '░' => BLOCK_LIGHT,
        '▒' => BLOCK_MED,
        '▓' => BLOCK_DARK,
        '█' => BLOCK_FULL,
        _ => BASIC_FONTS.get(ch).unwrap_or([0; 8]),
    }
}

/// Builds a horizontal strip glyph atlas from `font8x8` + CP437 block shades.
pub fn build_atlas() -> GlyphAtlas {
    let glyph_count = TEXT_BASE + TEXT_LAST - TEXT_FIRST + 1;
    let width = glyph_count * GLYPH_WIDTH as u32;
    let height = GLYPH_HEIGHT as u32;
    let mut pixels = vec![0u8; (width * height) as usize];

    let text = (TEXT_FIRST..=TEXT_LAST).filter_map(char::from_u32);
    for (i, ch) in ATLAS_CHARS.iter().copied().chain(text).enumerate() {
        let rows = glyph_bitmap(ch);
        let x_off = i * GLYPH_WIDTH;
        for (y, row) in rows.iter().enumerate() {
            for x in 0..GLYPH_WIDTH {
                let on = (row >> x) & 1 == 1;
                if on {
                    pixels[y * width as usize + x_off + x] = 255;
                }
            }
        }
    }

    GlyphAtlas {
        width,
        height,
        glyph_count,
        pixels,
    }
}
