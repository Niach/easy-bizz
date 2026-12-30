//! Reads normal PDFs on this computer: the text they carry, text recognition
//! for scans, pictures of their pages.
//!
//! The files come from anywhere, so all of this belongs into a process of its
//! own ([`worker`]).

mod ocr;
mod page;
mod pdf;
mod suggest;
mod values;
pub mod worker;

pub use page::{Area, Document, Line, Page, Source, Word};
pub use suggest::{Business, Kind, Known, Other, Rate, Suggestion, Value, suggest};
pub use values::{iban_is_valid, parse_date};

/// Why a file cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error)]
pub enum Error {
    /// It needs a password.
    #[error("the PDF is protected with a password")]
    Locked,
    /// It is damaged or no PDF.
    #[error("the PDF is damaged")]
    Unreadable,
    /// The recognition failed.
    #[error("text recognition: {0}")]
    Model(String),
    /// The reader took too long or too much memory, or it crashed.
    #[error("the PDF cannot be read in reasonable time")]
    Stopped,
}

/// How wide a page is drawn for recognition: about 300 dots per inch.
const OCR_WIDTH: u32 = 2480;
/// Pages whose own text is read.
const MAX_TEXT_PAGES: usize = 40;
/// Pages recognised: the first ones and the last, where the totals are.
const MAX_OCR_PAGES: usize = 5;

/// Reads a document's text.
pub fn read(bytes: Vec<u8>) -> Result<Document, Error> {
    let reader = pdf::Reader::open(bytes)?;
    let count = reader.pages();
    let mut models = None;
    let mut document = Document::default();
    let mut recognised = 0;
    for i in 0..count {
        let last = i + 1 == count;
        let mut page = Page {
            aspect: reader.aspect(i),
            turn: 0,
            slope: 0.0,
            source: Source::Skipped,
            lines: Vec::new(),
            unread: 0,
        };
        if i < MAX_TEXT_PAGES || last {
            if let Some(lines) = reader.text(i) {
                page.source = Source::Text;
                page.lines = lines;
            } else if recognised < MAX_OCR_PAGES - 1 || last {
                recognised += 1;
                if models.is_none() {
                    models = Some(ocr::Ocr::load()?);
                }
                if let Some(ocr) = &models {
                    let found = ocr.read_page(&reader.picture(i, OCR_WIDTH, 0))?;
                    if found.quarters % 2 == 1 {
                        page.aspect = 1.0 / page.aspect;
                    }
                    page.turn = found.quarters;
                    page.slope = found.slope;
                    page.lines = found.lines;
                    page.unread = found.unread;
                }
                page.source = Source::Recognised;
            }
        }
        document.pages.push(page);
    }
    Ok(document)
}

/// A page as a PNG, and every page's height by its width.
type Drawn = (Vec<u8>, Vec<f32>);

/// [`picture`] and the shapes of all pages.
fn draw(bytes: Vec<u8>, page: usize, width: u32, turn: u8) -> Result<Drawn, Error> {
    let reader = pdf::Reader::open(bytes)?;
    if page >= reader.pages() {
        return Err(Error::Unreadable);
    }
    let picture = reader.picture(page, width.clamp(16, 4000), turn);
    let mut png = Vec::new();
    picture
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|_| Error::Unreadable)?;
    let shapes = (0..reader.pages()).map(|i| reader.aspect(i)).collect();
    Ok((png, shapes))
}

/// A page as a PNG `width` pixels wide, after `turn` quarter turns clockwise
/// ([`Page::turn`]).
pub fn picture(bytes: Vec<u8>, page: usize, width: u32, turn: u8) -> Result<Vec<u8>, Error> {
    draw(bytes, page, width, turn).map(|(png, _)| png)
}
