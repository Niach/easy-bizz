//! Serialising the pages as PDF/A-3b with the XML attached.

use std::collections::BTreeMap;
use std::io::Write as _;

use chrono::{DateTime, Datelike, Timelike, Utc};
use einvoice::Invoice;
use flate2::{Compression, write::ZlibEncoder};
use image::RgbImage;
use pdf_writer::types::{
    AssociationKind, CidFontType, FontFlags, OutputIntentSubtype, SystemInfo, UnicodeCmap,
};
use pdf_writer::{Content, Date, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use sha2::{Digest, Sha256};
use subsetter::GlyphRemapper;

use crate::create::Profile;
use crate::layout::{HEIGHT, Op, Page, WIDTH};
use crate::text::{Fonts, PT, Weight};
use crate::{Error, german};

const PRODUCER: &str = concat!("easy-bizz zugferd ", env!("CARGO_PKG_VERSION"));
const IDENTITY: SystemInfo = SystemInfo {
    registry: Str(b"Adobe"),
    ordering: Str(b"Identity"),
    supplement: 0,
};

pub(crate) struct Contents<'a> {
    pub(crate) invoice: &'a Invoice,
    pub(crate) profile: Profile,
    pub(crate) xml: &'a [u8],
    pub(crate) pages: &'a [Page],
    pub(crate) fonts: &'a Fonts,
    pub(crate) logo: Option<&'a RgbImage>,
    pub(crate) created: DateTime<Utc>,
}

/// The glyphs of one face that are used.
#[derive(Default)]
struct Used {
    remapper: GlyphRemapper,
    /// New glyph id → (its width, the text it stands for).
    glyphs: BTreeMap<u16, (f32, String)>,
}

fn resource(weight: Weight) -> Name<'static> {
    match weight {
        Weight::Regular => Name(b"F0"),
        Weight::SemiBold => Name(b"F1"),
    }
}

pub(crate) fn write(c: &Contents) -> Result<Vec<u8>, Error> {
    let mut next = 0;
    let mut id = || {
        next += 1;
        Ref::new(next)
    };
    let (catalog, info, page_tree, metadata) = (id(), id(), id(), id());
    let (icc, file_spec, file) = (id(), id(), id());
    let logo = c.logo.map(|l| (id(), l));
    let mut pdf = Pdf::new();
    pdf.set_version(1, 7);
    // The header's comment line must hold four bytes above 127.
    pdf.set_binary_marker(b"\xE2\xE3\xCF\xD3");

    let mut used = [Used::default(), Used::default()];
    let mut page_refs = Vec::new();
    let mut contents = Vec::new();
    for page in c.pages {
        page_refs.push(id());
        contents.push((id(), content(page, c.fonts, &mut used)));
    }
    let faces: Vec<(Weight, Used, [Ref; 5])> = Weight::ALL
        .into_iter()
        .zip(used)
        .filter(|(_, used)| !used.glyphs.is_empty())
        .map(|(weight, used)| (weight, used, [id(), id(), id(), id(), id()]))
        .collect();

    pdf.pages(page_tree)
        .count(i32::try_from(c.pages.len()).unwrap_or(i32::MAX))
        .kids(page_refs.iter().copied());
    for (page_ref, (content_ref, data)) in page_refs.iter().zip(&contents) {
        let mut page = pdf.page(*page_ref);
        page.parent(page_tree)
            .media_box(Rect::new(0.0, 0.0, WIDTH / PT, HEIGHT / PT))
            .contents(*content_ref);
        let mut resources = page.resources();
        let mut fonts = resources.fonts();
        for (weight, _, refs) in &faces {
            fonts.pair(resource(*weight), refs[0]);
        }
        fonts.finish();
        if let Some((logo, _)) = logo {
            resources.x_objects().pair(Name(b"Logo"), logo);
        }
        resources.finish();
        page.finish();
        pdf.stream(*content_ref, &deflate(data))
            .filter(Filter::FlateDecode);
    }
    for (weight, used, refs) in &faces {
        write_font(&mut pdf, c.fonts, *weight, used, *refs)?;
    }
    if let Some((id, image)) = logo {
        let data = deflate(image.as_raw());
        let dimension = |d| i32::try_from(d).unwrap_or(i32::MAX);
        let mut x = pdf.image_xobject(id, &data);
        x.filter(Filter::FlateDecode);
        x.width(dimension(image.width()))
            .height(dimension(image.height()))
            .bits_per_component(8);
        x.color_space().device_rgb();
    }

    let created = pdf_date(c.created);
    let file_name = c.profile.file_name();
    let data = deflate(c.xml);
    let mut embedded = pdf.embedded_file(file, &data);
    embedded.filter(Filter::FlateDecode);
    embedded.subtype(Name(b"text/xml"));
    embedded
        .params()
        .size(i32::try_from(c.xml.len()).map_err(|_| Error::Write("the XML is too large".into()))?)
        .modification_date(created);
    embedded.finish();
    let mut spec = pdf.file_spec(file_spec);
    spec.path(Str(file_name.as_bytes()))
        .unic_file(TextStr(file_name))
        .description(TextStr("Rechnungsdaten im XML-Format"))
        .association_kind(AssociationKind::Alternative)
        .embedded_file_with_unicode(file);
    spec.finish();

    let data = deflate(&srgb_profile());
    pdf.icc_profile(icc, &data).n(3).filter(Filter::FlateDecode);

    let title = format!(
        "{} {}",
        german::title(&c.invoice.type_code),
        c.invoice.number
    );
    let title = printable(&title);
    let author = printable(&c.invoice.seller.name);
    // XMP stays uncompressed, so that tools can find it in the raw file.
    let xmp = xmp(c, &title, &author);
    pdf.metadata(metadata, xmp.as_bytes());
    pdf.document_info(info)
        .title(TextStr(&title))
        .author(TextStr(&author))
        .producer(TextStr(PRODUCER))
        .creation_date(created)
        .modified_date(created);

    let mut root = pdf.catalog(catalog);
    root.pages(page_tree)
        .metadata(metadata)
        .lang(TextStr("de-DE"));
    root.viewer_preferences().display_doc_title(true);
    root.names()
        .embedded_files()
        .names()
        .insert(Str(file_name.as_bytes()), file_spec);
    root.insert(Name(b"AF")).array().item(file_spec);
    root.output_intents()
        .push()
        .subtype(OutputIntentSubtype::PDFA)
        .output_condition_identifier(TextStr("sRGB"))
        .info(TextStr("sRGB IEC61966-2.1"))
        .dest_output_profile(icc);
    root.finish();

    let mut hash = Sha256::new();
    hash.update(c.xml);
    hash.update(xmp.as_bytes());
    for (_, data) in &contents {
        hash.update(data);
    }
    let file_id = hash.finalize()[..16].to_vec();
    pdf.set_file_id((file_id.clone(), file_id));
    Ok(pdf.finish())
}

/// The content stream of a page.
fn content(page: &Page, fonts: &Fonts, used: &mut [Used; 2]) -> Vec<u8> {
    let mut out = Content::new();
    for op in page {
        match op {
            Op::Text {
                x,
                y,
                style,
                glyphs,
            } => {
                let used = &mut used[usize::from(style.weight == Weight::SemiBold)];
                let per_em = 1000.0 / fonts.font(style.weight).face.units_per_em() as f32;
                let tone = style.gray;
                out.begin_text()
                    .set_font(resource(style.weight), style.size)
                    .set_fill_rgb(tone, tone, tone)
                    .next_line(x / PT, (HEIGHT - y) / PT);
                let mut show = out.show_positioned();
                let mut items = show.items();
                let mut run: Vec<u8> = Vec::new();
                // The shaped position minus where the glyph widths lead, in
                // thousandths of an em.
                let mut lag = 0.0f32;
                for glyph in glyphs {
                    let width = fonts.advance_1000(style.weight, glyph.id);
                    let shift = lag + glyph.offset as f32 * per_em;
                    if shift.abs() > 0.1 {
                        if !run.is_empty() {
                            items.show(Str(&run));
                            run.clear();
                        }
                        items.adjust(-shift);
                        lag -= shift;
                    }
                    let id = used.remapper.remap(glyph.id);
                    let entry = used
                        .glyphs
                        .entry(id)
                        .or_insert_with(|| (width, glyph.text.clone()));
                    if entry.1.is_empty() {
                        entry.1.clone_from(&glyph.text);
                    }
                    run.extend(id.to_be_bytes());
                    lag += glyph.advance as f32 * per_em - width;
                }
                if !run.is_empty() {
                    items.show(Str(&run));
                }
                items.finish();
                show.finish();
                out.end_text();
            }
            Op::Rule { x, y, width, gray } => {
                let height = 0.15;
                out.set_fill_rgb(*gray, *gray, *gray)
                    .rect(x / PT, (HEIGHT - y - height) / PT, width / PT, height / PT)
                    .fill_nonzero();
            }
            Op::Logo {
                x,
                y,
                width,
                height,
            } => {
                out.save_state()
                    .transform([
                        width / PT,
                        0.0,
                        0.0,
                        height / PT,
                        x / PT,
                        (HEIGHT - y - height) / PT,
                    ])
                    .x_object(Name(b"Logo"))
                    .restore_state();
            }
        }
    }
    out.finish().to_vec()
}

fn write_font(
    pdf: &mut Pdf,
    fonts: &Fonts,
    weight: Weight,
    used: &Used,
    [font, cid, descriptor, cmap, data]: [Ref; 5],
) -> Result<(), Error> {
    let source = fonts.font(weight);
    let subset = subsetter::subset(source.data, 0, &used.remapper)
        .map_err(|e| Error::Write(format!("font subset: {e:?}")))?;
    // A subset is named by six letters that depend on its contents.
    let tag: String = Sha256::digest(&subset)[..6]
        .iter()
        .map(|b| char::from(b'A' + b % 26))
        .collect();
    let name = match weight {
        Weight::Regular => format!("{tag}+Inter-Regular"),
        Weight::SemiBold => format!("{tag}+Inter-SemiBold"),
    };
    let name = Name(name.as_bytes());

    pdf.type0_font(font)
        .base_font(name)
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid)
        .to_unicode(cmap);

    let mut cid_font = pdf.cid_font(cid);
    cid_font
        .subtype(CidFontType::Type2)
        .base_font(name)
        .system_info(IDENTITY)
        .font_descriptor(descriptor)
        .default_width(0.0)
        .cid_to_gid_map_predefined(Name(b"Identity"));
    let mut widths = cid_font.widths();
    for (id, (width, _)) in &used.glyphs {
        widths.consecutive(*id, [*width]);
    }
    widths.finish();
    cid_font.finish();

    let face = &source.face;
    let scale = |v: i16| f32::from(v) * 1000.0 / face.units_per_em() as f32;
    let bbox = face.global_bounding_box();
    pdf.font_descriptor(descriptor)
        .name(name)
        .flags(FontFlags::NON_SYMBOLIC)
        .bbox(Rect::new(
            scale(bbox.x_min),
            scale(bbox.y_min),
            scale(bbox.x_max),
            scale(bbox.y_max),
        ))
        .italic_angle(0.0)
        .ascent(scale(face.ascender()))
        .descent(scale(face.descender()))
        .cap_height(scale(face.capital_height().unwrap_or(face.ascender())))
        .stem_v(if weight == Weight::Regular {
            80.0
        } else {
            120.0
        })
        .font_file2(data);

    let mut to_unicode = UnicodeCmap::new(Name(b"Custom"), IDENTITY);
    for (id, (_, text)) in &used.glyphs {
        if !text.is_empty() {
            to_unicode.pair_with_multiple(*id, text.chars());
        }
    }
    pdf.cmap(cmap, &deflate(&to_unicode.finish()))
        .filter(Filter::FlateDecode);
    pdf.stream(data, &deflate(&subset))
        .filter(Filter::FlateDecode)
        .pair(
            Name(b"Length1"),
            i32::try_from(subset.len()).unwrap_or(i32::MAX),
        );
    Ok(())
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    // Writing to a Vec does not fail.
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

fn pdf_date(t: DateTime<Utc>) -> Date {
    // All but the year fit their types by definition.
    Date::new(u16::try_from(t.year()).unwrap_or(0))
        .month(t.month() as u8)
        .day(t.day() as u8)
        .hour(t.hour() as u8)
        .minute(t.minute() as u8)
        .second(t.second() as u8)
        .utc_offset_hour(0)
        .utc_offset_minute(0)
}

/// Text without control characters, which XMP cannot hold.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .collect()
}

/// The XMP packet: PDF/A identification, the Factur-X fields, and the
/// schema description PDF/A demands for them.
fn xmp(c: &Contents, title: &str, author: &str) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let (title, author) = (escape(title), escape(author));
    let date = c.created.format("%Y-%m-%dT%H:%M:%S+00:00");
    let file_name = c.profile.file_name();
    let (level, version) = c.profile.xmp();
    let property = |name: &str, description: &str| {
        format!(
            "<rdf:li rdf:parseType=\"Resource\">\
             <pdfaProperty:name>{name}</pdfaProperty:name>\
             <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
             <pdfaProperty:category>external</pdfaProperty:category>\
             <pdfaProperty:description>{description}</pdfaProperty:description>\
             </rdf:li>\n"
        )
    };
    let properties = [
        property("DocumentFileName", "The name of the embedded XML document"),
        property(
            "DocumentType",
            "The type of the hybrid document in capital letters, e.g. INVOICE or ORDER",
        ),
        property(
            "Version",
            "The actual version of the standard applying to the embedded XML document",
        ),
        property(
            "ConformanceLevel",
            "The conformance level of the embedded XML document",
        ),
    ]
    .concat();
    format!(
        r##"<?xpacket begin="{bom}" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/">
<pdfaid:part>3</pdfaid:part>
<pdfaid:conformance>B</pdfaid:conformance>
</rdf:Description>
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:format>application/pdf</dc:format>
<dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title}</rdf:li></rdf:Alt></dc:title>
<dc:creator><rdf:Seq><rdf:li>{author}</rdf:li></rdf:Seq></dc:creator>
<dc:language><rdf:Bag><rdf:li>de-DE</rdf:li></rdf:Bag></dc:language>
</rdf:Description>
<rdf:Description rdf:about="" xmlns:pdf="http://ns.adobe.com/pdf/1.3/">
<pdf:Producer>{PRODUCER}</pdf:Producer>
</rdf:Description>
<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/">
<xmp:CreateDate>{date}</xmp:CreateDate>
<xmp:ModifyDate>{date}</xmp:ModifyDate>
</rdf:Description>
<rdf:Description rdf:about="" xmlns:pdfaExtension="http://www.aiim.org/pdfa/ns/extension/" xmlns:pdfaSchema="http://www.aiim.org/pdfa/ns/schema#" xmlns:pdfaProperty="http://www.aiim.org/pdfa/ns/property#">
<pdfaExtension:schemas><rdf:Bag><rdf:li rdf:parseType="Resource">
<pdfaSchema:schema>Factur-X PDFA Extension Schema</pdfaSchema:schema>
<pdfaSchema:namespaceURI>urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#</pdfaSchema:namespaceURI>
<pdfaSchema:prefix>fx</pdfaSchema:prefix>
<pdfaSchema:property><rdf:Seq>
{properties}</rdf:Seq></pdfaSchema:property>
</rdf:li></rdf:Bag></pdfaExtension:schemas>
</rdf:Description>
<rdf:Description rdf:about="" xmlns:fx="urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#">
<fx:DocumentType>INVOICE</fx:DocumentType>
<fx:DocumentFileName>{file_name}</fx:DocumentFileName>
<fx:Version>{version}</fx:Version>
<fx:ConformanceLevel>{level}</fx:ConformanceLevel>
</rdf:Description>
</rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"##,
        bom = '\u{feff}'
    )
}

/// An ICC v2 display profile of sRGB, built from the numbers of IEC
/// 61966-2-1 (primaries adapted to D50).
fn srgb_profile() -> Vec<u8> {
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let xyz = |v: [f64; 3]| {
        let mut tag = b"XYZ \0\0\0\0".to_vec();
        v.iter().for_each(|v| tag.extend(fixed(*v)));
        tag
    };
    let name = b"sRGB IEC61966-2.1\0";
    let mut description = b"desc\0\0\0\0".to_vec();
    description.extend((name.len() as u32).to_be_bytes());
    description.extend(name);
    // No Unicode and no Macintosh description.
    description.extend([0; 4 + 4 + 2 + 1 + 67]);
    let copyright = b"text\0\0\0\0No copyright, use freely\0".to_vec();
    const POINTS: u32 = 1024;
    let mut curve = b"curv\0\0\0\0".to_vec();
    curve.extend(POINTS.to_be_bytes());
    for i in 0..POINTS {
        let v = f64::from(i) / f64::from(POINTS - 1);
        let linear = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        curve.extend(((linear * 65535.0).round() as u16).to_be_bytes());
    }
    let tags: [(&[&[u8; 4]], Vec<u8>); 7] = [
        (&[b"desc"], description),
        (&[b"cprt"], copyright),
        (&[b"wtpt"], xyz([0.950_45, 1.0, 1.089_05])),
        (&[b"rXYZ"], xyz([0.436_074_7, 0.222_504_5, 0.013_932_2])),
        (&[b"gXYZ"], xyz([0.385_064_9, 0.716_878_6, 0.097_104_5])),
        (&[b"bXYZ"], xyz([0.143_080_4, 0.060_616_9, 0.714_173_3])),
        (&[b"rTRC", b"gTRC", b"bTRC"], curve),
    ];
    let count: usize = tags.iter().map(|(names, _)| names.len()).sum();
    let start = 128 + 4 + count * 12;
    let mut table = (count as u32).to_be_bytes().to_vec();
    let mut data: Vec<u8> = Vec::new();
    for (names, tag) in &tags {
        for name in *names {
            table.extend(*name);
            table.extend(((start + data.len()) as u32).to_be_bytes());
            table.extend((tag.len() as u32).to_be_bytes());
        }
        data.extend(tag);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    let mut out = Vec::new();
    out.extend(((start + data.len()) as u32).to_be_bytes());
    out.extend([0; 4]);
    out.extend([2, 0x10, 0, 0]);
    out.extend(b"mntrRGB XYZ ");
    // 1 January 2000, 00:00.
    for v in [2000u16, 1, 1, 0, 0, 0] {
        out.extend(v.to_be_bytes());
    }
    out.extend(b"acsp");
    out.extend([0; 28]);
    [0.9642, 1.0, 0.8249]
        .iter()
        .for_each(|v| out.extend(fixed(*v)));
    out.resize(128, 0);
    out.extend(table);
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colour_profile_is_well_formed() {
        let p = srgb_profile();
        let word = |at: usize| u32::from_be_bytes(p[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(word(0), p.len());
        assert_eq!(&p[36..40], b"acsp");
        for i in 0..word(128) {
            let (offset, size) = (word(136 + i * 12), word(140 + i * 12));
            assert!(offset % 4 == 0 && offset + size <= p.len());
        }
    }
}
