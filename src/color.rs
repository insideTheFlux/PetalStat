//! Colour helpers. The original works in Processing's `colorMode(HSB, 360, 100, 100, 100)`.

/// Background colour of the original: HSB (232, 50, 7), as sRGB components `0..=1`.
pub const BACKGROUND_SRGB: [f64; 3] = hsb_to_rgb(232.0, 0.5, 0.07);

/// Converts HSB (hue in degrees, saturation and brightness `0..=1`) to RGB `0..=1`.
pub const fn hsb_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    let c = v * s;
    let m = v - c;
    let sector = h / 60.0;
    let rem = sector - 2.0 * ((sector / 2.0) as i64 as f64);
    let dist = if rem > 1.0 { rem - 1.0 } else { 1.0 - rem };
    let x = c * (1.0 - dist);
    let (r, g, b) = if sector < 1.0 {
        (c, x, 0.0)
    } else if sector < 2.0 {
        (x, c, 0.0)
    } else if sector < 3.0 {
        (0.0, c, x)
    } else if sector < 4.0 {
        (0.0, x, c)
    } else if sector < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [r + m, g + m, b + m]
}

/// Processing-style colour: hue `0..=360`, the rest `0..=100`, to RGBA bytes.
pub fn hsba(h: f64, s: f64, b: f64, a: f64) -> [u8; 4] {
    let to8 = |c: f64| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [r, g, bl] = hsb_to_rgb(h, s / 100.0, b / 100.0);
    [to8(r), to8(g), to8(bl), to8(a / 100.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_matches_hsb_232_50_7() {
        let to8 = |c: f64| (c * 255.0).round() as u8;
        assert_eq!(BACKGROUND_SRGB.map(to8), [9, 10, 18]);
    }

    #[test]
    fn hsb_primaries() {
        assert_eq!(hsb_to_rgb(0.0, 1.0, 1.0), [1.0, 0.0, 0.0]);
        assert_eq!(hsb_to_rgb(120.0, 1.0, 1.0), [0.0, 1.0, 0.0]);
        assert_eq!(hsb_to_rgb(0.0, 0.0, 0.5), [0.5, 0.5, 0.5]);
    }

    #[test]
    fn hsba_bytes() {
        assert_eq!(hsba(0.0, 0.0, 100.0, 100.0), [255, 255, 255, 255]);
        assert_eq!(hsba(0.0, 0.0, 100.0, 60.0), [255, 255, 255, 153]);
        assert_eq!(hsba(232.0, 50.0, 7.0, 100.0), [9, 10, 18, 255]);
    }
}
