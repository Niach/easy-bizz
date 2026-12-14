//! The `ocr/model` port: text out of scans and PDFs. The local model comes
//! later; [`StubOcr`] only reads plain text.

/// Recognised text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OcrText {
    /// The text, in reading order.
    pub text: String,
    /// 0.0 to 1.0.
    pub confidence: f32,
}

/// Text recognition.
pub trait OcrModel: Send {
    /// The text of a document, or `None` if the model cannot read the media type.
    fn recognise(&self, bytes: &[u8], media_type: &str) -> Option<OcrText>;
}

/// Reads `text/*` as UTF-8, nothing else. A stand-in for the local model.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubOcr;

impl OcrModel for StubOcr {
    fn recognise(&self, bytes: &[u8], media_type: &str) -> Option<OcrText> {
        media_type.starts_with("text/").then(|| OcrText {
            text: String::from_utf8_lossy(bytes).into_owned(),
            confidence: 1.0,
        })
    }
}
