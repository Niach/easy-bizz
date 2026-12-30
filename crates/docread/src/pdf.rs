//! Text and pictures of PDF pages.

use std::sync::Arc;

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::{Affine, BezPath, Point, Rect, Shape};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::{RgbImage, imageops};

use crate::Error;
use crate::page::{Line, Piece, lines};

/// More letters than any page of an invoice.
const MAX_PIECES: usize = 60_000;
/// The longest side of a rendered page, in pixels.
const MAX_SIDE: f32 = 6000.0;

/// An opened PDF.
pub(crate) struct Reader {
    pdf: Pdf,
}

impl Reader {
    pub(crate) fn open(bytes: Vec<u8>) -> Result<Reader, Error> {
        let pdf = Pdf::new(Arc::new(bytes)).map_err(|e| match e {
            LoadPdfError::Decryption(_) => Error::Locked,
            LoadPdfError::Invalid => Error::Unreadable,
        })?;
        if pdf.pages().is_empty() {
            return Err(Error::Unreadable);
        }
        Ok(Reader { pdf })
    }

    pub(crate) fn pages(&self) -> usize {
        self.pdf.pages().len()
    }

    /// Height divided by width.
    pub(crate) fn aspect(&self, page: usize) -> f32 {
        let (w, h) = self.pdf.pages()[page].render_dimensions();
        (h / w).clamp(0.05, 20.0)
    }

    /// The page's own text; `None` if it has none that can be used.
    pub(crate) fn text(&self, page: usize) -> Option<Vec<Line>> {
        let page = &self.pdf.pages()[page];
        let (width, height) = page.render_dimensions();
        let cache = InterpreterCache::new();
        let mut context = Context::new(
            page.initial_transform(true).to_kurbo(),
            Rect::new(0.0, 0.0, width.into(), height.into()),
            &cache,
            page.xref(),
            InterpreterSettings::default(),
        );
        let mut found = Letters::default();
        interpret_page(page, &mut context, &mut found);
        let on_page =
            |p: &Piece| p.base > 0.0 && p.base < height * 1.02 && p.right > 0.0 && p.left < width;
        found.pieces.retain(on_page);
        let lines = lines(found.pieces, width, height);
        let letters = || {
            lines
                .iter()
                .flat_map(|l| &l.words)
                .flat_map(|w| w.text.chars())
        };
        let usable = letters().filter(|c| c.is_alphanumeric()).count();
        // A page of glyphs without letters is as good as a picture.
        let odd = found.unknown + letters().filter(|c| is_odd(*c)).count();
        (usable >= 24 && odd * 5 < usable).then_some(lines)
    }

    /// The page as a picture `width` pixels wide after `turn` quarter turns.
    pub(crate) fn picture(&self, page: usize, width: u32, turn: u8) -> RgbImage {
        let page = &self.pdf.pages()[page];
        let (w, h) = page.render_dimensions();
        let across = if turn % 2 == 1 { h } else { w };
        let scale = (width as f32 / across).min(MAX_SIDE / w).min(MAX_SIDE / h);
        let pixels = hayro::render(
            page,
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        let (w, h) = (u32::from(pixels.width()), u32::from(pixels.height()));
        // Opaque on white, so premultiplied or not is the same.
        let rgb = pixels
            .data_as_u8_slice()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|[r, g, b, _]| [*r, *g, *b])
            .collect();
        let picture = RgbImage::from_raw(w, h, rgb).unwrap_or_default();
        match turn % 4 {
            1 => imageops::rotate90(&picture),
            2 => imageops::rotate180(&picture),
            3 => imageops::rotate270(&picture),
            _ => picture,
        }
    }
}

fn is_odd(c: char) -> bool {
    matches!(c, '\u{fffd}' | '\u{e000}'..='\u{f8ff}') || c.is_control()
}

#[derive(Default)]
struct Letters {
    pieces: Vec<Piece>,
    /// Glyphs that do not say which letter they are.
    unknown: usize,
}

impl Device<'_> for Letters {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        for glyph in run.glyphs() {
            if self.pieces.len() >= MAX_PIECES {
                return;
            }
            let text = match glyph.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => {
                    self.unknown += 1;
                    continue;
                }
            };
            let place = props.transform * glyph.transform();
            let [a, b, c, d, _, _] = place.as_coeffs();
            // Text up the margin is not part of a line.
            if b.abs() > a.abs() || !place.is_finite() {
                continue;
            }
            let origin = place * Point::ZERO;
            // Outlines are in thousandths of the font size.
            let size = (1000.0 * c.hypot(d)) as f32;
            if !(1.0..=400.0).contains(&size) {
                continue;
            }
            let (ink, width) = match &**glyph {
                Glyph::Outline(g) => (ink(place, &g.outline()), g.advance_width()),
                Glyph::Type3(_) => (None, None),
            };
            // From where the letter starts to where the next one would.
            let left = origin.x as f32;
            let end = place * Point::new(width.unwrap_or(300.0).into(), 0.0);
            let right = (end.x as f32).max(ink.map_or(left, |(_, right)| right));
            self.pieces.push(Piece {
                text,
                left,
                right,
                base: origin.y as f32,
                size,
            });
        }
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// From where to where a glyph has ink.
fn ink(place: Affine, outline: &BezPath) -> Option<(f32, f32)> {
    if outline.elements().is_empty() {
        return None;
    }
    let area = place.transform_rect_bbox(outline.bounding_box());
    area.is_finite().then_some((area.x0 as f32, area.x1 as f32))
}
