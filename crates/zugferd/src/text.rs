//! Text shaping with the bundled fonts.

use std::cell::RefCell;
use std::rc::Rc;

use rustybuzz::ttf_parser::{GlyphId, Tag};
use rustybuzz::{Direction, Face, Feature, Script, ShapePlan, UnicodeBuffer};

use crate::Error;

static REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
static SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

/// Millimetres per typographic point.
pub(crate) const PT: f32 = 25.4 / 72.0;

/// One of the bundled faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    Regular,
    SemiBold,
}

impl Weight {
    pub(crate) const ALL: [Weight; 2] = [Weight::Regular, Weight::SemiBold];
}

/// How a piece of text looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Style {
    pub(crate) weight: Weight,
    /// In points.
    pub(crate) size: f32,
    /// 0 is black.
    pub(crate) gray: f32,
    /// Figures of equal width, for columns of numbers.
    pub(crate) tabular: bool,
}

impl Style {
    /// The line height in millimetres.
    pub(crate) fn line(self) -> f32 {
        self.size * 1.4 * PT
    }
}

/// A positioned glyph. Lengths are in font units.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Glyph {
    pub(crate) id: u16,
    pub(crate) advance: i32,
    pub(crate) offset: i32,
    /// The characters it stands for; empty for the later glyphs of a
    /// cluster.
    pub(crate) text: String,
}

pub(crate) struct Font {
    pub(crate) data: &'static [u8],
    pub(crate) face: Face<'static>,
}

type PlanKey = (Weight, bool, Direction, Script);

pub(crate) struct Fonts {
    regular: Font,
    semibold: Font,
    features: [Feature; 3],
    /// Making a plan costs far more than using it.
    plans: RefCell<Vec<(PlanKey, Rc<ShapePlan>)>>,
}

impl Fonts {
    pub(crate) fn new() -> Result<Fonts, Error> {
        let load = |data| {
            Face::from_slice(data, 0)
                .map(|face| Font { data, face })
                .ok_or_else(|| Error::Write("the bundled font does not load".into()))
        };
        let feature = |tag, value| Feature::new(Tag::from_bytes(tag), value, ..);
        Ok(Fonts {
            regular: load(REGULAR)?,
            semibold: load(SEMIBOLD)?,
            // No contextual shapes: they would turn "->" into an arrow.
            features: [
                feature(b"calt", 0),
                feature(b"liga", 0),
                feature(b"clig", 0),
            ],
            plans: RefCell::default(),
        })
    }

    pub(crate) fn font(&self, weight: Weight) -> &Font {
        match weight {
            Weight::Regular => &self.regular,
            Weight::SemiBold => &self.semibold,
        }
    }

    /// Text as the fonts can show it: white space becomes a space, invisible
    /// characters go, and characters without a glyph become □ (PDF/A
    /// allows no missing glyphs).
    pub(crate) fn printable(&self, text: &str) -> String {
        text.chars()
            .filter(|c| {
                !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
            })
            .map(|c| {
                if c.is_whitespace() && c != '\u{a0}' || c.is_control() {
                    ' '
                } else if Weight::ALL
                    .iter()
                    .all(|w| self.font(*w).face.glyph_index(c).is_some())
                {
                    c
                } else {
                    '□'
                }
            })
            .collect()
    }

    fn plan(&self, key: PlanKey) -> Rc<ShapePlan> {
        let mut plans = self.plans.borrow_mut();
        if let Some((_, plan)) = plans.iter().find(|p| p.0 == key) {
            return plan.clone();
        }
        let (weight, tabular, direction, script) = key;
        let mut features = self.features.to_vec();
        if tabular {
            features.push(Feature::new(Tag::from_bytes(b"tnum"), 1, ..));
        }
        let face = &self.font(weight).face;
        let plan = ShapePlan::new(face, direction, Some(script), None, &features);
        let plan = Rc::new(plan);
        plans.push((key, plan.clone()));
        plan
    }

    pub(crate) fn shape(&self, style: Style, text: &str) -> Vec<Glyph> {
        let text = self.printable(text);
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(&text);
        buffer.guess_segment_properties();
        let plan = self.plan((
            style.weight,
            style.tabular,
            buffer.direction(),
            buffer.script(),
        ));
        let shaped = rustybuzz::shape_with_plan(&self.font(style.weight).face, &plan, buffer);
        let mut starts: Vec<usize> = shaped
            .glyph_infos()
            .iter()
            .map(|g| g.cluster as usize)
            .collect();
        starts.sort_unstable();
        starts.dedup();
        let mut last = None;
        shaped
            .glyph_infos()
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(info, position)| {
                let start = info.cluster as usize;
                let next = starts.partition_point(|s| *s <= start);
                let end = starts.get(next).copied().unwrap_or(text.len());
                let first = last != Some(start);
                last = Some(start);
                Glyph {
                    // The face has fewer than 65536 glyphs, as TrueType does.
                    id: info.glyph_id as u16,
                    advance: position.x_advance,
                    offset: position.x_offset,
                    text: if first {
                        text[start..end].to_owned()
                    } else {
                        String::new()
                    },
                }
            })
            .collect()
    }

    /// The width of `text` in millimetres.
    pub(crate) fn width(&self, style: Style, text: &str) -> f32 {
        let units: i32 = self.shape(style, text).iter().map(|g| g.advance).sum();
        units as f32 / self.font(style.weight).face.units_per_em() as f32 * style.size * PT
    }

    /// The glyph's own advance, in thousandths of an em.
    pub(crate) fn advance_1000(&self, weight: Weight, id: u16) -> f32 {
        let face = &self.font(weight).face;
        let advance = face.glyph_hor_advance(GlyphId(id)).unwrap_or(0);
        f32::from(advance) * 1000.0 / face.units_per_em() as f32
    }

    /// Breaks text into lines no wider than `width` millimetres. Line breaks
    /// in the text are kept; a word that is too long is cut.
    pub(crate) fn wrap(&self, style: Style, text: &str, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let space = self.width(style, " ");
        for paragraph in text.trim().lines() {
            let mut line = String::new();
            let mut used = 0.0;
            for word in paragraph.split([' ', '\t']).filter(|w| !w.is_empty()) {
                let mut word = word.to_owned();
                let mut needed = self.width(style, &word);
                if !line.is_empty() {
                    if used + space + needed <= width {
                        line.push(' ');
                        line.push_str(&word);
                        used += space + needed;
                        continue;
                    }
                    lines.push(std::mem::take(&mut line));
                }
                while needed > width {
                    let cut = self.cut(style, &word, width);
                    let rest = word.split_off(cut);
                    lines.push(std::mem::replace(&mut word, rest));
                    needed = self.width(style, &word);
                }
                used = needed;
                line = word;
            }
            lines.push(line);
        }
        // Blank lines at most one at a time.
        lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
        lines
    }

    /// Where to cut a word that does not fit: after the last hyphen, slash
    /// or the like that does, else after the last character that does.
    fn cut(&self, style: Style, word: &str, width: f32) -> usize {
        let mut used = 0.0;
        let (mut cut, mut soft) = (0, 0);
        for (i, c) in word.char_indices() {
            used += self.width(style, c.encode_utf8(&mut [0; 4]));
            if used > width && cut > 0 {
                break;
            }
            cut = i + c.len_utf8();
            if matches!(c, '-' | '/' | '_' | '.' | ',' | ';' | '&' | '?' | '=' | '@') {
                soft = cut;
            }
        }
        if soft > 0 { soft } else { cut }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: Style = Style {
        weight: Weight::Regular,
        size: 10.0,
        gray: 0.0,
        tabular: false,
    };

    #[test]
    fn digits_have_equal_width() {
        let fonts = Fonts::new().unwrap();
        for weight in Weight::ALL {
            let style = Style {
                weight,
                tabular: true,
                ..STYLE
            };
            let width = fonts.width(style, "0000");
            for text in ["1111", "4747", "9381"] {
                assert!((fonts.width(style, text) - width).abs() < 1e-4, "{text}");
            }
        }
    }

    #[test]
    fn shapes_text_faithfully() {
        let fonts = Fonts::new().unwrap();
        let text =
            |s: &str| -> String { fonts.shape(STYLE, s).into_iter().map(|g| g.text).collect() };
        assert_eq!(text("Größe -> 10x20 ß € m² ſ"), "Größe -> 10x20 ß € m² ſ");
        assert_eq!(text("a\u{200b}b\tc"), "ab c");
        assert_eq!(text("請"), "□");
        for s in ["請", "u\u{308}", "ﬁ", "\u{0}", "שלום"] {
            let glyphs = fonts.shape(STYLE, s);
            assert!(glyphs.iter().all(|g| g.id != 0), "{s:?}");
        }
    }

    #[test]
    fn wraps() {
        let fonts = Fonts::new().unwrap();
        assert_eq!(fonts.wrap(STYLE, "a b\n\n\nc", 50.0), ["a b", "", "c"]);
        let long = "Donaudampfschifffahrts-Gesellschaft ".repeat(4) + &"x".repeat(200);
        let lines = fonts.wrap(STYLE, &long, 40.0);
        assert!(lines.iter().all(|l| fonts.width(STYLE, l) <= 40.5));
        assert_eq!(lines.concat().replace(' ', ""), long.replace(' ', ""));
        assert!(!fonts.wrap(STYLE, "abc", 0.1).is_empty());
    }
}
