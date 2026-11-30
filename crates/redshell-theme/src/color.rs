//! Colour parsing and conversion (hex, rgb(), hsl(), oklch(), oklab(), bare
//! shadcn-v3 "H S% L%" triples).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Straight (non-premultiplied) sRGB colour, components in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_u32(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as f32 / 255.0,
            g: ((hex >> 8) & 0xff) as f32 / 255.0,
            b: (hex & 0xff) as f32 / 255.0,
            a: 1.0,
        }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Linear interpolation in sRGB space, `t` in 0..=1.
    pub fn mix(self, other: Self, t: f32) -> Self {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Self::new(l(self.r, other.r), l(self.g, other.g), l(self.b, other.b), l(self.a, other.a))
    }

    /// WCAG relative luminance.
    pub fn luminance(self) -> f32 {
        let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    pub fn is_dark(self) -> bool {
        self.luminance() < 0.4
    }

    pub fn to_hex(self) -> String {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        if (self.a - 1.0).abs() < f32::EPSILON {
            format!("#{:02x}{:02x}{:02x}", c(self.r), c(self.g), c(self.b))
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", c(self.r), c(self.g), c(self.b), c(self.a))
        }
    }

    /// Parses any supported CSS colour syntax.
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim().trim_end_matches(';').trim();
        if let Some(hex) = s.strip_prefix('#') {
            return parse_hex(hex);
        }
        if let Some((func, body)) = s.split_once('(') {
            let body = body.strip_suffix(')')?;
            let (values, alpha) = split_components(body)?;
            let alpha = alpha.unwrap_or(1.0);
            return match func.trim().to_ascii_lowercase().as_str() {
                "rgb" | "rgba" => {
                    let v = values.iter().map(|c| c.value_255()).collect::<Option<Vec<_>>>()?;
                    (v.len() == 3).then(|| Self::new(v[0], v[1], v[2], alpha))
                }
                "hsl" | "hsla" => hsl_from(&values, alpha),
                "oklch" => {
                    let [l, c, h] = three(&values)?;
                    Some(oklch_to_srgb(l.fraction(1.0), c.fraction(0.4), h.angle(), alpha))
                }
                "oklab" => {
                    let [l, a, b] = three(&values)?;
                    Some(oklab_to_srgb(l.fraction(1.0), a.fraction(0.4), b.fraction(0.4), alpha))
                }
                _ => None,
            };
        }
        // shadcn v3 bare form: "222.2 84% 4.9%"
        let (values, alpha) = split_components(s)?;
        if values.len() == 3 && values[1].percent && values[2].percent {
            return hsl_from(&values, alpha.unwrap_or(1.0));
        }
        None
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Rgba {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgba::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("invalid colour `{s}`")))
    }
}

#[derive(Debug, Clone, Copy)]
struct Component {
    value: f32,
    percent: bool,
    unit_turn: bool,
    unit_rad: bool,
}

impl Component {
    fn parse(tok: &str) -> Option<Self> {
        let tok = tok.trim();
        if tok.eq_ignore_ascii_case("none") {
            return Some(Self { value: 0.0, percent: false, unit_turn: false, unit_rad: false });
        }
        let (num, percent, turn, rad) = if let Some(n) = tok.strip_suffix('%') {
            (n, true, false, false)
        } else if let Some(n) = tok.strip_suffix("deg") {
            (n, false, false, false)
        } else if let Some(n) = tok.strip_suffix("turn") {
            (n, false, true, false)
        } else if let Some(n) = tok.strip_suffix("rad") {
            (n, false, false, true)
        } else {
            (tok, false, false, false)
        };
        Some(Self { value: num.trim().parse().ok()?, percent, unit_turn: turn, unit_rad: rad })
    }

    /// Value normalised so that 100% == `full`.
    fn fraction(self, full: f32) -> f32 {
        if self.percent { self.value / 100.0 * full } else { self.value }
    }

    fn value_255(self) -> Option<f32> {
        Some(if self.percent { self.value / 100.0 } else { self.value / 255.0 })
    }

    fn angle(self) -> f32 {
        if self.unit_turn {
            self.value * 360.0
        } else if self.unit_rad {
            self.value.to_degrees()
        } else {
            self.value
        }
    }
}

fn three(values: &[Component]) -> Option<[Component; 3]> {
    (values.len() == 3).then(|| [values[0], values[1], values[2]])
}

/// Splits "a b c / d" or "a, b, c, d" into components + alpha.
fn split_components(body: &str) -> Option<(Vec<Component>, Option<f32>)> {
    let (main, alpha) = match body.split_once('/') {
        Some((m, a)) => (m, Some(Component::parse(a)?.fraction(1.0))),
        None => (body, None),
    };
    let mut values: Vec<Component> = main
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(Component::parse)
        .collect::<Option<_>>()?;
    let mut alpha = alpha;
    if values.len() == 4 && alpha.is_none() {
        alpha = values.pop().map(|c| c.fraction(1.0));
    }
    Some((values, alpha))
}

fn hsl_from(values: &[Component], alpha: f32) -> Option<Rgba> {
    let [h, s, l] = three(values)?;
    let (h, s, l) = (h.angle().rem_euclid(360.0) / 360.0, s.fraction(1.0), l.fraction(1.0));
    let hue = |p: f32, q: f32, mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    if s == 0.0 {
        return Some(Rgba::new(l, l, l, alpha));
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    Some(Rgba::new(hue(p, q, h + 1.0 / 3.0), hue(p, q, h), hue(p, q, h - 1.0 / 3.0), alpha))
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    // Byte-slicing below assumes ASCII; `#€` must not panic.
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let expand: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex.to_owned(),
        _ => return None,
    };
    let byte = |i: usize| u8::from_str_radix(&expand[i..i + 2], 16).ok().map(|v| v as f32 / 255.0);
    let a = if expand.len() == 8 { byte(6)? } else { 1.0 };
    Some(Rgba::new(byte(0)?, byte(2)?, byte(4)?, a))
}

fn oklch_to_srgb(l: f32, c: f32, h_deg: f32, alpha: f32) -> Rgba {
    let h = h_deg.to_radians();
    oklab_to_srgb(l, c * h.cos(), c * h.sin(), alpha)
}

fn oklab_to_srgb(l: f32, a: f32, b: f32, alpha: f32) -> Rgba {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    let gamma = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
    };
    Rgba::new(gamma(r), gamma(g), gamma(bl), alpha)
}

#[cfg(feature = "gpui")]
impl From<Rgba> for gpui::Hsla {
    fn from(c: Rgba) -> Self {
        gpui::Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into()
    }
}

#[cfg(feature = "gpui")]
impl From<Rgba> for gpui::Fill {
    fn from(c: Rgba) -> Self {
        gpui::Hsla::from(c).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rgba, hex: &str) {
        let b = Rgba::parse(hex).unwrap();
        let d = (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs();
        assert!(d < 0.03, "{a} vs {hex}");
    }

    #[test]
    fn hex_forms() {
        assert_eq!(Rgba::parse("#fff").unwrap().to_hex(), "#ffffff");
        assert_eq!(Rgba::parse("#11223380").unwrap().to_hex(), "#11223380");
    }

    #[test]
    fn malformed_input_is_rejected_without_panicking() {
        for bad in ["#€", "#aé", "#ééé", "#12345", "#gggggg", "rgb(", "rgb(1 2)", "hsl()", "oklch(a b c)", "", "#"]
        {
            assert_eq!(Rgba::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn oklch_white_black() {
        close(Rgba::parse("oklch(1 0 0)").unwrap(), "#ffffff");
        close(Rgba::parse("oklch(0 0 0)").unwrap(), "#000000");
        // tailwind red-500
        close(Rgba::parse("oklch(0.637 0.237 25.331)").unwrap(), "#fb2c36");
    }

    #[test]
    fn oklch_alpha_and_percent() {
        let c = Rgba::parse("oklch(100% 0 0 / 10%)").unwrap();
        assert!((c.a - 0.1).abs() < 1e-4);
    }

    #[test]
    fn hsl_variants() {
        close(Rgba::parse("hsl(0 100% 50%)").unwrap(), "#ff0000");
        close(Rgba::parse("hsl(120, 100%, 25%)").unwrap(), "#008000");
        close(Rgba::parse("222.2 84% 4.9%").unwrap(), "#020817");
    }

    #[test]
    fn rgb_variants() {
        close(Rgba::parse("rgb(255 0 0)").unwrap(), "#ff0000");
        close(Rgba::parse("rgba(0, 0, 255, 0.5)").unwrap(), "#0000ff");
    }
}
