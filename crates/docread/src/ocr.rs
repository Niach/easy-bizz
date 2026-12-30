//! Text recognition: PP-OCRv5's two small models, the one that finds text
//! and the one that reads a line of it, run on the processor.

use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};
use rten::{Model, ValueOrView, ValueView};

use crate::Error;
use crate::page::{Area, Line, Word};

static FIND: &[u8] = include_bytes!("../models/det.onnx");
static READ: &[u8] = include_bytes!("../models/rec.onnx");
/// What the reading model can say, one per line, after "nothing" and before
/// the space.
static CHARACTERS: &str = include_str!("../models/characters.txt");

/// The longest side the finding model gets. Its default of 960 loses the
/// small print of a letter-sized page.
const FIND_SIDE: u32 = 1600;
/// The height of a line for the reading model.
const LINE: u32 = 48;
/// Longer lines are squeezed.
const LINE_WIDTH: u32 = 2400;
/// Lines on a page; more is a pattern, not text.
const MAX_LINES: usize = 600;
/// Below this a line is noise.
const MIN_CONFIDENCE: f32 = 0.5;

/// The loaded models.
pub(crate) struct Ocr {
    find: Model,
    read: Model,
    characters: Vec<&'static str>,
}

/// A box in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    /// The slope of the text in it, where that can be told.
    slope: Option<f32>,
}

impl Spot {
    fn width(self) -> f32 {
        self.right - self.left
    }

    fn height(self) -> f32 {
        self.bottom - self.top
    }
}

fn model(e: impl std::fmt::Display) -> Error {
    Error::Model(e.to_string())
}

impl Ocr {
    pub(crate) fn load() -> Result<Ocr, Error> {
        Ok(Ocr {
            find: Model::load_static_slice(FIND).map_err(model)?,
            read: Model::load_static_slice(READ).map_err(model)?,
            characters: CHARACTERS.lines().collect(),
        })
    }

    /// The text in a picture of a page. The places are those in the picture
    /// turned upright, but not straightened.
    pub(crate) fn read_page(&self, picture: &RgbImage) -> Result<Found, Error> {
        if picture.width() < 32 || picture.height() < 32 {
            return Ok(Found::default());
        }
        let mut picture = std::borrow::Cow::Borrowed(picture);
        let mut found = Found::default();
        let mut spots = self.find(&picture)?;
        // Scanned sideways: the lines stand upright.
        let upright = spots.iter().filter(|s| s.height() > 1.5 * s.width());
        if spots.len() >= 4 && upright.count() * 2 > spots.len() {
            picture = std::borrow::Cow::Owned(imageops::rotate90(&*picture));
            found.quarters = 1;
            spots = self.find(&picture)?;
        }
        // Upside down: the first lines read better the other way.
        if self.upside_down(&picture, &spots)? {
            picture = std::borrow::Cow::Owned(imageops::rotate180(&*picture));
            found.quarters += 2;
            spots = self.find(&picture)?;
        }
        // Not laid straight on the glass.
        let slope = slope(&spots);
        if let Some(slope) = slope {
            picture = std::borrow::Cow::Owned(straighten(&picture, slope));
            spots = self.find(&picture)?;
        }
        let (w, h) = (picture.width() as f32, picture.height() as f32);
        // In fractions of the height per width.
        found.slope = slope.unwrap_or_default() * w / h;
        for spot in spots.into_iter().take(MAX_LINES) {
            let read = self.read(&picture, spot)?;
            if read.confidence < MIN_CONFIDENCE || read.words.is_empty() {
                found.unread += 1;
                continue;
            }
            let words = read.words.into_iter().map(|(text, from, to)| {
                let mut area = Area {
                    x: (spot.left + from * spot.width()) / w,
                    y: spot.top / h,
                    w: (to - from) * spot.width() / w,
                    h: spot.height() / h,
                };
                // Straightening moved each column up or down.
                area.y += (area.x + area.w / 2.0 - 0.5) * found.slope;
                Word { text, area }
            });
            found.lines.push(Line {
                words: words.collect(),
                confidence: read.confidence,
            });
        }
        Ok(found)
    }

    /// Where text stands, top to bottom.
    fn find(&self, picture: &RgbImage) -> Result<Vec<Spot>, Error> {
        let (w, h) = (picture.width() as f32, picture.height() as f32);
        let scale = (FIND_SIDE as f32 / w.max(h)).min(1.0);
        // The model halves the picture five times.
        let side = |n: f32| ((n * scale / 32.0).round().max(1.0) * 32.0) as u32;
        let (sw, sh) = (side(w), side(h));
        let small = imageops::resize(picture, sw, sh, FilterType::Triangle);
        let input = planes(&small, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        let shape = [1, 3, sh as usize, sw as usize];
        let output = self
            .find
            .run_one(
                ValueOrView::View(ValueView::from_shape(shape, &input).map_err(model)?),
                None,
            )
            .map_err(model)?;
        let (_, map) = output.into_shape_vec::<f32, 4>().map_err(model)?;
        let mut spots = spots(&map, sw as usize, sh as usize);
        for s in &mut spots {
            let (fx, fy) = (w / sw as f32, h / sh as f32);
            s.left *= fx;
            s.right *= fx;
            s.top *= fy;
            s.bottom *= fy;
        }
        Ok(spots)
    }

    fn read(&self, picture: &RgbImage, spot: Spot) -> Result<Read, Error> {
        let (left, top) = (spot.left.max(0.0) as u32, spot.top.max(0.0) as u32);
        let right = (spot.right.ceil() as u32).min(picture.width());
        let bottom = (spot.bottom.ceil() as u32).min(picture.height());
        if right <= left + 2 || bottom <= top + 2 {
            return Ok(Read::default());
        }
        let cut = imageops::crop_imm(picture, left, top, right - left, bottom - top).to_image();
        let ideal = cut.width() as f32 * LINE as f32 / cut.height() as f32;
        let width = (ideal.ceil() as u32).clamp(16, LINE_WIDTH);
        let cut = imageops::resize(&cut, width, LINE, FilterType::Triangle);
        // Room on the right, as in training.
        let padded = width.max(160).next_multiple_of(8);
        let mut input = RgbImage::from_pixel(padded, LINE, Rgb([128; 3]));
        imageops::replace(&mut input, &cut, 0, 0);
        let input = planes(&input, [0.5; 3], [0.5; 3]);
        let shape = [1, 3, LINE as usize, padded as usize];
        let output = self
            .read
            .run_one(
                ValueOrView::View(ValueView::from_shape(shape, &input).map_err(model)?),
                None,
            )
            .map_err(model)?;
        let ([_, steps, classes], scores) = output.into_shape_vec::<f32, 3>().map_err(model)?;
        if classes != self.characters.len() + 2 {
            return Err(model("the character list does not fit the model"));
        }
        let share = padded as f32 / width as f32;
        Ok(self.decode(&scores, steps, classes, share))
    }

    /// The best character at each step; repeats and "nothing" fall away.
    fn decode(&self, scores: &[f32], steps: usize, classes: usize, share: f32) -> Read {
        let mut read = Read::default();
        let (mut sum, mut count) = (0.0, 0.0f32);
        let mut last = 0;
        let mut open = false;
        for (step, row) in scores.chunks_exact(classes).enumerate() {
            let (best, score) =
                row.iter().enumerate().fold(
                    (0, f32::MIN),
                    |m, (i, s)| if *s > m.1 { (i, *s) } else { m },
                );
            let again = best == last;
            last = best;
            if best == 0 || again {
                continue;
            }
            sum += score;
            count += 1.0;
            let from = (step as f32 / steps as f32 * share).min(1.0);
            let to = ((step + 1) as f32 / steps as f32 * share).min(1.0);
            match self.characters.get(best - 1) {
                Some(c) => match read.words.last_mut() {
                    Some((text, _, end)) if open => {
                        text.push_str(c);
                        *end = to;
                    }
                    _ => {
                        read.words.push(((*c).to_string(), from, to));
                        open = true;
                    }
                },
                // The space.
                None => open = false,
            }
        }
        read.confidence = if count > 0.0 { sum / count } else { 0.0 };
        read
    }

    fn upside_down(&self, picture: &RgbImage, spots: &[Spot]) -> Result<bool, Error> {
        let mut long: Vec<Spot> = spots
            .iter()
            .copied()
            .filter(|s| s.width() > 5.0 * s.height())
            .collect();
        long.sort_by(|a, b| b.height().total_cmp(&a.height()));
        let turned = imageops::rotate180(picture);
        let (w, h) = (picture.width() as f32, picture.height() as f32);
        let (mut up, mut down) = (0.0, 0.0);
        for s in long.into_iter().take(5) {
            up += self.read(picture, s)?.confidence;
            let other = Spot {
                left: w - s.right,
                right: w - s.left,
                top: h - s.bottom,
                bottom: h - s.top,
                slope: None,
            };
            down += self.read(&turned, other)?.confidence;
        }
        Ok(down > up + 0.3)
    }
}

/// What a line says: words with where they start and end in it, 0 to 1.
#[derive(Debug, Default)]
struct Read {
    words: Vec<(String, f32, f32)>,
    confidence: f32,
}

/// What a picture says.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub lines: Vec<Line>,
    /// Quarter turns, clockwise, that put the picture upright.
    pub quarters: u8,
    /// How far lines go down from the left edge to the right, as a share of
    /// the height.
    pub slope: f32,
    /// Lines that are there, but cannot be read.
    pub unread: usize,
}

/// Colour planes for a model, blue first, as both were trained.
fn planes(picture: &RgbImage, mean: [f32; 3], deviation: [f32; 3]) -> Vec<f32> {
    let mut planes = Vec::with_capacity(picture.as_raw().len());
    for (plane, channel) in [2, 1, 0].into_iter().enumerate() {
        let table: Vec<f32> = (0..256)
            .map(|v| (v as f32 / 255.0 - mean[plane]) / deviation[plane])
            .collect();
        planes.extend(picture.pixels().map(|p| table[usize::from(p.0[channel])]));
    }
    planes
}

/// The connected spots in the finding model's map, grown back to the size of
/// the text (the model shrinks them to keep neighbours apart).
fn spots(map: &[f32], width: usize, height: usize) -> Vec<Spot> {
    const TEXT: f32 = 0.3;
    const SURE: f32 = 0.6;
    let mut seen = vec![false; map.len()];
    let mut found = Vec::new();
    let mut stack = Vec::new();
    for start in 0..map.len() {
        if seen[start] || map[start] <= TEXT {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        let (mut n, mut sum) = (0.0f64, 0.0f64);
        let (mut sx, mut sy, mut sxx, mut sxy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % width, i / width);
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
            let (fx, fy) = (x as f64, y as f64);
            n += 1.0;
            sum += f64::from(map[i]);
            sx += fx;
            sy += fy;
            sxx += fx * fx;
            sxy += fx * fy;
            let mut visit = |j: usize| {
                if !seen[j] && map[j] > TEXT {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < width {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - width);
            }
            if y + 1 < height {
                visit(i + width);
            }
        }
        let (w, h) = ((right - left + 1) as f32, (bottom - top + 1) as f32);
        if sum / n < f64::from(SURE) || w < 3.0 || h < 3.0 {
            continue;
        }
        let spread = sxx - sx * sx / n;
        let slope = (w > 6.0 * h.min(40.0) || w > 200.0).then(|| (sxy - sx * sy / n) / spread);
        let grow = 0.75 * w * h / (w + h);
        found.push(Spot {
            left: left as f32 - grow,
            top: top as f32 - grow,
            right: right as f32 + 1.0 + grow,
            bottom: bottom as f32 + 1.0 + grow,
            slope: slope.map(|s| s as f32),
        });
    }
    found.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));
    found
}

/// The slope most long lines share, if it is worth straightening.
fn slope(spots: &[Spot]) -> Option<f32> {
    let mut slopes: Vec<f32> = spots.iter().filter_map(|s| s.slope).collect();
    if slopes.len() < 3 {
        return None;
    }
    slopes.sort_by(f32::total_cmp);
    let middle = slopes[slopes.len() / 2];
    (0.006..0.35).contains(&middle.abs()).then_some(middle)
}

/// Shifts the columns so that lines of this slope lie flat.
fn straighten(picture: &RgbImage, slope: f32) -> RgbImage {
    let (w, h) = picture.dimensions();
    let mut flat = RgbImage::from_pixel(w, h, Rgb([255; 3]));
    for x in 0..w {
        let shift = (x as f32 - w as f32 / 2.0) * slope;
        let (whole, part) = (shift.floor(), shift - shift.floor());
        for y in 0..h {
            let from = i64::from(y) + whole as i64;
            if from < 0 || from + 1 >= i64::from(h) {
                continue;
            }
            let (a, b) = (
                picture.get_pixel(x, from as u32).0,
                picture.get_pixel(x, from as u32 + 1).0,
            );
            let mix = |i: usize| (f32::from(a[i]) * (1.0 - part) + f32::from(b[i]) * part) as u8;
            flat.put_pixel(x, y, Rgb([mix(0), mix(1), mix(2)]));
        }
    }
    flat
}
