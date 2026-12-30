//! What stands on a page, and where.

use serde::{Deserialize, Serialize};

/// A place on a page, in fractions of its width and height, from the top
/// left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Area {
    /// The left edge.
    pub x: f32,
    /// The upper edge.
    pub y: f32,
    /// The width.
    pub w: f32,
    /// The height.
    pub h: f32,
}

impl Area {
    /// The smallest area around both.
    #[must_use]
    pub fn with(self, other: Area) -> Area {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Area {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }

    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn middle(self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// A word.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// Its letters.
    pub text: String,
    /// Where it stands.
    pub area: Area,
}

/// Words that stand next to each other: a line of a paragraph, a cell of a
/// table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// The words, left to right. Never empty.
    pub words: Vec<Word>,
    /// How sure the recognition is, 0 to 1; 1 for the PDF's own text.
    pub confidence: f32,
}

impl Line {
    /// The words with a space in between.
    #[must_use]
    pub fn text(&self) -> String {
        let words: Vec<&str> = self.words.iter().map(|w| w.text.as_str()).collect();
        words.join(" ")
    }

    /// Where it stands.
    #[must_use]
    pub fn area(&self) -> Area {
        let areas = self.words.iter().map(|w| w.area);
        areas.reduce(Area::with).unwrap_or_default()
    }
}

/// Where a page's text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The PDF's own text.
    Text,
    /// Recognised in the picture.
    Recognised,
    /// The page was not read.
    Skipped,
}

/// A page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// Height divided by width, once it is upright.
    pub aspect: f32,
    /// Quarter turns, clockwise, that put it upright. Every place on it is
    /// one on the upright page.
    pub turn: u8,
    /// How far its lines go down from the left edge to the right, as a share
    /// of the height: a scan is seldom laid straight.
    pub slope: f32,
    /// Where the text comes from.
    pub source: Source,
    /// The text, top to bottom.
    pub lines: Vec<Line>,
    /// Lines that are there, but could not be read.
    pub unread: usize,
}

/// What a document says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Document {
    /// All pages.
    pub pages: Vec<Page>,
}

impl Document {
    /// Whether too little could be read to count on it: a poor scan.
    #[must_use]
    pub fn hard_to_read(&self) -> bool {
        let scans = || self.pages.iter().filter(|p| p.source == Source::Recognised);
        if self.pages.iter().any(|p| p.source == Source::Text) || scans().next().is_none() {
            return false;
        }
        let (mut sure, mut letters, mut lines, mut unread) = (0.0, 0.0f32, 0, 0);
        for page in scans() {
            unread += page.unread;
            lines += page.lines.len();
            for line in &page.lines {
                let n = line.words.iter().map(|w| w.text.len()).sum::<usize>() as f32;
                sure += n * line.confidence;
                letters += n;
            }
        }
        letters < 60.0 || sure < 0.85 * letters || unread > lines
    }
}

/// A piece of text at a place, in points.
#[derive(Debug, Clone)]
pub(crate) struct Piece {
    pub text: String,
    /// Left, right, base line and size.
    pub left: f32,
    pub right: f32,
    pub base: f32,
    pub size: f32,
}

/// Puts letters together to words and lines. `width` and `height` are the
/// page's.
pub(crate) fn lines(mut pieces: Vec<Piece>, width: f32, height: f32) -> Vec<Line> {
    // Bold print by printing twice.
    let near = |a: f32, b: f32| (a - b).abs() < 0.8;
    pieces.sort_by(|a, b| a.base.total_cmp(&b.base).then(a.left.total_cmp(&b.left)));
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    for p in pieces {
        // A row is what stands on nearly the same base line.
        let row = rows.iter_mut().rev().take(8).find(|r| {
            let first = &r[0];
            (first.base - p.base).abs() < 0.35 * first.size.min(p.size).max(1.0)
        });
        match row {
            Some(r) => r.push(p),
            None => rows.push(vec![p]),
        }
    }
    let mut lines = Vec::new();
    for mut row in rows {
        row.sort_by(|a, b| a.left.total_cmp(&b.left));
        row.dedup_by(|b, a| a.text == b.text && near(a.left, b.left));
        let mut words: Vec<Word> = Vec::new();
        let mut last: Option<(f32, bool)> = None;
        for p in row {
            let blank = p.text.trim().is_empty();
            if blank {
                // Its own width says nothing; the next letter's place does.
                if let Some((_, space)) = &mut last {
                    *space = true;
                }
                continue;
            }
            let area = Area {
                x: p.left / width,
                y: (p.base - 0.8 * p.size) / height,
                w: (p.right - p.left).max(0.0) / width,
                h: p.size / height,
            };
            let gap = last.map_or(0.0, |(right, _)| p.left - right);
            let space = last.is_some_and(|(_, s)| s);
            if gap > 1.6 * p.size && !words.is_empty() {
                lines.push(Line {
                    words: std::mem::take(&mut words),
                    confidence: 1.0,
                });
            }
            match words.last_mut() {
                Some(w) if !space && gap < 0.18 * p.size => {
                    w.text.push_str(&p.text);
                    w.area = w.area.with(area);
                }
                _ => words.push(Word { text: p.text, area }),
            }
            last = Some((p.right, false));
        }
        if !words.is_empty() {
            lines.push(Line {
                words,
                confidence: 1.0,
            });
        }
    }
    lines
}
