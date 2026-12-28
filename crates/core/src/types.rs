use std::fmt;
use std::str::FromStr;

/// Named resolution presets mapping to 16:9 simulation grids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Quality {
    Xs,
    S,
    M,
    L,
    Xl,
}

impl Quality {
    pub const ALL: [Quality; 5] = [Quality::Xs, Quality::S, Quality::M, Quality::L, Quality::Xl];

    pub fn grid_size(self) -> GridSize {
        match self {
            Quality::Xs => GridSize::new(80, 45),
            Quality::S => GridSize::new(120, 68),
            Quality::M => GridSize::new(160, 90),
            Quality::L => GridSize::new(320, 180),
            Quality::Xl => GridSize::new(640, 360),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Quality::Xs => "xs",
            Quality::S => "s",
            Quality::M => "m",
            Quality::L => "l",
            Quality::Xl => "xl",
        }
    }

    pub fn step_down(self) -> Quality {
        match self {
            Quality::Xs => Quality::Xs,
            Quality::S => Quality::Xs,
            Quality::M => Quality::S,
            Quality::L => Quality::M,
            Quality::Xl => Quality::L,
        }
    }

    pub fn step_up(self) -> Quality {
        match self {
            Quality::Xs => Quality::S,
            Quality::S => Quality::M,
            Quality::M => Quality::L,
            Quality::L => Quality::Xl,
            Quality::Xl => Quality::Xl,
        }
    }

    /// Returns the nearest named quality tier for an arbitrary grid size.
    pub fn nearest_for(size: GridSize) -> Quality {
        let cells = size.width as i64 * size.height as i64;
        Self::ALL
            .into_iter()
            .min_by_key(|q| {
                let gs = q.grid_size();
                ((gs.width as i64 * gs.height as i64) - cells).abs()
            })
            .unwrap_or(Quality::M)
    }
}

impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

impl FromStr for Quality {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "xs" => Ok(Quality::Xs),
            "s" => Ok(Quality::S),
            "m" => Ok(Quality::M),
            "l" => Ok(Quality::L),
            "xl" => Ok(Quality::Xl),
            other => Err(format!(
                "invalid quality '{other}' (expected one of: xs, s, m, l, xl)"
            )),
        }
    }
}

/// Dimensions of the internal simulation grid in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridSize {
    pub width: u32,
    pub height: u32,
}

impl GridSize {
    pub const DEFAULT: GridSize = GridSize {
        width: 160,
        height: 90,
    };

    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub fn cell_count(self) -> usize {
        self.width as usize * self.height as usize
    }
}

impl fmt::Display for GridSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

impl FromStr for GridSize {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let lower = s.trim().to_ascii_lowercase();
        let (w_str, h_str) = lower
            .split_once('x')
            .ok_or_else(|| format!("invalid grid '{s}' (expected WxH, e.g. 160x90)"))?;
        let width: u32 = w_str
            .parse()
            .map_err(|_| format!("invalid grid width '{w_str}'"))?;
        let height: u32 = h_str
            .parse()
            .map_err(|_| format!("invalid grid height '{h_str}'"))?;
        if width < 8 || height < 8 || width > 1280 || height > 720 {
            return Err(format!(
                "grid {width}x{height} out of supported range (8x8..=1280x720)"
            ));
        }
        Ok(GridSize { width, height })
    }
}

/// Per-cell rendering mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellMode {
    Glyph,
    Pixel,
}

impl fmt::Display for CellMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CellMode::Glyph => f.write_str("glyph"),
            CellMode::Pixel => f.write_str("pixel"),
        }
    }
}

impl FromStr for CellMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "glyph" => Ok(CellMode::Glyph),
            "pixel" => Ok(CellMode::Pixel),
            other => Err(format!(
                "invalid cellmode '{other}' (expected glyph or pixel)"
            )),
        }
    }
}
