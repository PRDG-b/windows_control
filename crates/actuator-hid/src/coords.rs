#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinateType {
    Pixel,
    Normalized,
    Relative,
}

impl CoordinateType {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pixel" => Ok(Self::Pixel),
            "normalized" => Ok(Self::Normalized),
            "relative" => Ok(Self::Relative),
            other => Err(format!("Unsupported coordinate_type: {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pixel => "pixel",
            Self::Normalized => "normalized",
            Self::Relative => "relative",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointTarget {
    Pixel { x: u16, y: u16 },
    Normalized { x: f64, y: f64 },
    Relative { dx: i32, dy: i32 },
}

impl PointTarget {
    pub fn resolve(
        self,
        width: u16,
        height: u16,
        cursor: (u16, u16),
    ) -> Result<(u16, u16), String> {
        if width == 0 || height == 0 {
            return Err("Screen resolution is unknown (0x0)".into());
        }
        match self {
            Self::Pixel { x, y } => {
                if x >= width || y >= height {
                    return Err(format!("Coordinates ({x}, {y}) outside {width}x{height}"));
                }
                Ok((x, y))
            }
            Self::Normalized { x, y } => {
                if !x.is_finite()
                    || !y.is_finite()
                    || !(0.0..=1.0).contains(&x)
                    || !(0.0..=1.0).contains(&y)
                {
                    return Err(format!(
                        "Normalized coordinates ({x}, {y}) must be finite and within 0.0..=1.0"
                    ));
                }
                let px = (x * f64::from(width - 1)).round() as u16;
                let py = (y * f64::from(height - 1)).round() as u16;
                Ok((px.min(width - 1), py.min(height - 1)))
            }
            Self::Relative { dx, dy } => {
                let nx = i64::from(cursor.0) + i64::from(dx);
                let ny = i64::from(cursor.1) + i64::from(dy);
                if nx < 0 || ny < 0 || nx >= i64::from(width) || ny >= i64::from(height) {
                    return Err(format!(
                        "Relative offset ({dx}, {dy}) from ({}, {}) exceeds {width}x{height}",
                        cursor.0, cursor.1
                    ));
                }
                Ok((nx as u16, ny as u16))
            }
        }
    }

    pub fn canonical_tag(&self) -> String {
        match *self {
            Self::Pixel { x, y } => format!("px:{x}:{y}"),
            Self::Normalized { x, y } => {
                let nx = if x == 0.0 { 0.0 } else { x };
                let ny = if y == 0.0 { 0.0 } else { y };
                format!("norm:{:016x}:{:016x}", nx.to_bits(), ny.to_bits())
            }
            Self::Relative { dx, dy } => format!("rel:{dx}:{dy}"),
        }
    }
}

pub fn pixel_to_usb_abs(x: u16, y: u16, width: u16, height: u16) -> Result<(u16, u16), String> {
    if width == 0 || height == 0 || x >= width || y >= height {
        return Err("Mouse coordinates outside screen".into());
    }
    let abs_x = ((u32::from(x) * 32767) / u32::from(width)) as u16;
    let abs_y = ((u32::from(y) * 32767) / u32::from(height)) as u16;
    Ok((abs_x, abs_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_boundaries_and_validation() {
        assert_eq!(
            PointTarget::Normalized { x: 0.0, y: 0.0 }
                .resolve(1920, 1080, (0, 0))
                .unwrap(),
            (0, 0)
        );
        assert_eq!(
            PointTarget::Normalized { x: 1.0, y: 1.0 }
                .resolve(1920, 1080, (0, 0))
                .unwrap(),
            (1919, 1079)
        );
        assert_eq!(
            PointTarget::Normalized { x: 0.5, y: 0.5 }
                .resolve(1920, 1080, (0, 0))
                .unwrap(),
            (960, 540)
        );
        assert!(
            PointTarget::Normalized { x: -0.01, y: 0.5 }
                .resolve(1920, 1080, (0, 0))
                .is_err()
        );
        assert!(
            PointTarget::Normalized { x: 0.5, y: 1.01 }
                .resolve(1920, 1080, (0, 0))
                .is_err()
        );
        assert!(
            PointTarget::Normalized {
                x: f64::NAN,
                y: 0.5
            }
            .resolve(1920, 1080, (0, 0))
            .is_err()
        );
    }

    #[test]
    fn relative_offsets_and_bounds() {
        assert_eq!(
            PointTarget::Relative { dx: 120, dy: -60 }
                .resolve(1920, 1080, (960, 540))
                .unwrap(),
            (1080, 480)
        );
        assert!(
            PointTarget::Relative { dx: -1, dy: 0 }
                .resolve(1920, 1080, (0, 0))
                .is_err()
        );
        assert!(
            PointTarget::Relative { dx: 1000, dy: 0 }
                .resolve(1920, 1080, (1000, 0))
                .is_err()
        );
        assert!(
            PointTarget::Pixel { x: 0, y: 0 }
                .resolve(0, 0, (0, 0))
                .is_err()
        );
    }
}
