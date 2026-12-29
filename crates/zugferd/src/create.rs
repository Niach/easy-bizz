//! Writing an invoice as a ZUGFeRD / Factur-X PDF.

use chrono::{DateTime, Utc};
use einvoice::{Format, Invoice};
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgb, RgbImage};

use crate::text::Fonts;
use crate::{Error, layout, pdf};

/// The ZUGFeRD profile to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// EN 16931, embedded as `factur-x.xml`.
    #[default]
    En16931,
    /// XRECHNUNG (XRechnung 3.0), embedded as `xrechnung.xml`, for
    /// recipients that demand XRechnung, such as public authorities.
    XRechnung,
}

impl Profile {
    /// BT-24, the specification identifier.
    pub fn specification_identifier(self) -> &'static str {
        match self {
            Profile::En16931 => "urn:cen.eu:en16931:2017",
            Profile::XRechnung => {
                "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0"
            }
        }
    }

    /// The name the XML is embedded under.
    pub fn file_name(self) -> &'static str {
        match self {
            Profile::En16931 => "factur-x.xml",
            Profile::XRechnung => "xrechnung.xml",
        }
    }

    /// `fx:ConformanceLevel` and `fx:Version` in the XMP metadata.
    pub(crate) fn xmp(self) -> (&'static str, &'static str) {
        match self {
            Profile::En16931 => ("EN 16931", "1.0"),
            Profile::XRechnung => ("XRECHNUNG", "3.0"),
        }
    }
}

/// How [`create`] writes the PDF.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The profile, EN 16931 unless set.
    pub profile: Profile,
    /// The seller's logo, a PNG or JPEG. Without one, the letterhead is the
    /// seller's name.
    pub logo: Option<Vec<u8>>,
    /// The invoice cancels a whole other one (Stornorechnung): the page says
    /// so, and gives the bank details only for information. The first line of
    /// the payment terms (BT-20) stands out.
    pub cancellation: bool,
    /// The creation time in the metadata, now unless set. Set it to get the
    /// same bytes for the same invoice.
    pub created: Option<DateTime<Utc>>,
}

/// The process type XRechnung needs (BT-23) when the invoice has none.
const PROCESS: &str = "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0";

/// Writes `invoice` as a PDF/A-3b with a readable page and the CII XML
/// embedded.
///
/// BT-24 is set to the profile's identifier, and for XRechnung a missing
/// BT-23 to the default process. Everything else goes into the XML and onto
/// the page as it is: nothing is computed or checked, so validate the
/// invoice first. Characters the bundled fonts lack are shown as □; the
/// XML keeps them.
///
/// Neither profile allows terms outside EN 16931, so an invoice that has any
/// is an [`Error::ExtensionTerms`].
pub fn create(invoice: &Invoice, options: &Options) -> Result<Vec<u8>, Error> {
    if invoice.has_extension_terms() {
        return Err(Error::ExtensionTerms);
    }
    let mut invoice = invoice.clone();
    invoice.process.specification_identifier =
        options.profile.specification_identifier().to_owned();
    if options.profile == Profile::XRechnung {
        invoice
            .process
            .business_process_type
            .get_or_insert_with(|| PROCESS.to_owned());
    }
    let xml = einvoice::write(&invoice, Format::Cii);
    let logo = options.logo.as_deref();
    let logo = logo.map(|l| read_logo(l, LOGO_PIXELS)).transpose()?;
    let fonts = Fonts::new()?;
    let pages = layout::pages(
        &invoice,
        &fonts,
        logo.as_ref().map(RgbImage::dimensions),
        options.cancellation,
    );
    pdf::write(&pdf::Contents {
        invoice: &invoice,
        profile: options.profile,
        xml: xml.as_bytes(),
        pages: &pages,
        fonts: &fonts,
        logo: logo.as_ref(),
        created: options.created.unwrap_or_else(Utc::now),
    })
}

/// The most pixels a side of the logo needs in print.
const LOGO_PIXELS: u32 = 1200;

/// A PNG or JPEG as [`Options::logo`] is printed: a PNG on white, with at
/// most `max` pixels a side and never more than print needs. What this
/// gives, [`create`] takes.
pub fn logo(data: &[u8], max: u32) -> Result<Vec<u8>, Error> {
    let mut png = std::io::Cursor::new(Vec::new());
    read_logo(data, max.min(LOGO_PIXELS))?
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|e| Error::Logo(e.to_string()))?;
    Ok(png.into_inner())
}

/// Decodes the logo onto white, with at most `max` pixels a side.
fn read_logo(data: &[u8], max: u32) -> Result<RgbImage, Error> {
    let bad = |e: &dyn std::fmt::Display| Error::Logo(e.to_string());
    let mut reader = ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| bad(&e))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let mut image: DynamicImage = reader.decode().map_err(|e| bad(&e))?;
    if image.width() > max || image.height() > max {
        image = image.thumbnail(max, max);
    }
    let rgba = image.to_rgba8();
    Ok(RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let on_white = |c: u8| {
            let (c, a) = (u32::from(c), u32::from(a));
            ((c * a + 255 * (255 - a) + 127) / 255) as u8
        };
        Rgb([on_white(r), on_white(g), on_white(b)])
    }))
}
