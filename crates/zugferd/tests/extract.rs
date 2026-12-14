//! Hand-made PDFs: the shapes real files have, and what hostile or damaged
//! ones do.

mod common;

use std::io::Write as _;
use std::time::{Duration, Instant};

use flate2::{Compression, write::ZlibEncoder};
use zugferd::{Error, Options, create, extract};

const XML: &[u8] = b"<?xml version=\"1.0\"?><invoice/>\n";

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// Writes objects and remembers where they are.
struct Builder {
    out: Vec<u8>,
    offsets: Vec<(u32, usize)>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            out: b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(),
            offsets: Vec::new(),
        }
    }

    fn object(&mut self, num: u32, body: &str) -> &mut Self {
        self.offsets.push((num, self.out.len()));
        self.out
            .extend(format!("{num} 0 obj\n{body}\nendobj\n").bytes());
        self
    }

    fn stream(&mut self, num: u32, dict: &str, data: &[u8]) -> &mut Self {
        self.offsets.push((num, self.out.len()));
        let length = data.len();
        self.out
            .extend(format!("{num} 0 obj\n<<{dict}/Length {length}>>\nstream\n").bytes());
        self.out.extend(data);
        self.out.extend(b"\nendstream\nendobj\n");
        self
    }

    /// A classic cross-reference table and trailer.
    fn table(&self, trailer: &str) -> Vec<u8> {
        let mut out = self.out.clone();
        let start = out.len();
        out.extend(b"xref\n0 1\n0000000000 65535 f \n");
        for (num, offset) in &self.offsets {
            out.extend(format!("{num} 1\n{offset:010} 00000 n \n").bytes());
        }
        out.extend(format!("trailer\n<<{trailer}>>\nstartxref\n{start}\n%%EOF\n").bytes());
        out
    }

    /// The last bytes of a file whose cross-reference stream starts here.
    fn startxref(&self, start: usize) -> Vec<u8> {
        let mut out = self.out.clone();
        out.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
        out
    }
}

fn spec(name: &str, file: u32) -> String {
    format!("<</Type/Filespec/F({name})/UF({name})/EF<</F {file} 0 R>>/AFRelationship/Data>>")
}

/// A PDF with `files` attached as objects 10, 12, … (the specification) and
/// 11, 13, … (the data).
fn with_files(files: &[(&str, &[u8])]) -> Builder {
    let mut b = Builder::new();
    let mut names = String::new();
    for (i, (name, data)) in files.iter().enumerate() {
        let num = 10 + 2 * i as u32;
        b.object(num, &spec(name, num + 1));
        b.stream(
            num + 1,
            "/Type/EmbeddedFile/Filter/FlateDecode",
            &deflate(data),
        );
        names += &format!("({name}){num} 0 R");
    }
    b.object(2, "<</Type/Pages/Kids[]/Count 0>>");
    b.object(
        1,
        &format!("<</Type/Catalog/Pages 2 0 R/Names<</EmbeddedFiles<</Names[{names}]>>>>>>"),
    );
    b
}

fn assert_found(pdf: &[u8]) {
    let found = extract(pdf).unwrap().expect("an invoice");
    assert_eq!(found.file_name, "factur-x.xml");
    assert_eq!(found.xml, XML);
}

#[test]
fn picks_the_invoice_among_several_files() {
    let pdf = with_files(&[
        ("lieferschein.pdf", b"%PDF-1.4"),
        ("ZUGFeRD-invoice.xml", b"<old/>"),
        ("factur-x.xml", XML),
        ("daten.xml", b"<other/>"),
    ])
    .table("/Root 1 0 R");
    assert_found(&pdf);
    let found = extract(&pdf).unwrap().unwrap();
    assert_eq!(found.relationship.as_deref(), Some("Data"));
    assert_eq!(
        found.other_files,
        ["lieferschein.pdf", "ZUGFeRD-invoice.xml", "daten.xml"]
    );
}

#[test]
fn knows_the_names_of_every_version() {
    for name in [
        "factur-x.xml",
        "ZUGFeRD-invoice.xml",
        "xrechnung.xml",
        "FACTUR-X.XML",
    ] {
        let found = extract(&with_files(&[(name, XML)]).table("/Root 1 0 R")).unwrap();
        assert_eq!(found.unwrap().file_name, name);
    }
}

#[test]
fn a_pdf_without_an_invoice_is_none() {
    for files in [&[][..], &[("order-x.xml", XML), ("notiz.txt", b"x")]] {
        let pdf = with_files(files).table("/Root 1 0 R");
        assert_eq!(extract(&pdf).unwrap(), None);
    }
}

#[test]
fn reads_files_that_are_only_associated() {
    let mut b = Builder::new();
    b.object(10, &spec("factur-x.xml", 11));
    b.stream(11, "", XML);
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    assert_found(&b.table("/Root 1 0 R"));
}

#[test]
fn walks_a_name_tree_that_loops() {
    let mut b = with_files(&[("factur-x.xml", XML)]);
    b.object(3, "<</Kids[3 0 R 4 0 R 3 0 R]>>");
    b.object(4, "<</Kids[3 0 R]/Names[(a) 10 0 R]>>");
    b.object(1, "<</Type/Catalog/Names<</EmbeddedFiles 3 0 R>>>>");
    b.offsets.retain(|(n, _)| *n != 1);
    let at = b.out.len();
    b.object(5, "null");
    b.offsets.push((1, 0));
    // The last definition of object 1 is the one that counts.
    let catalog = b.out[..at].windows(8).rposition(|w| w == b"1 0 obj\n");
    b.offsets.last_mut().unwrap().1 = catalog.unwrap();
    assert_found(&b.table("/Root 1 0 R"));
}

/// Everything but the attachment in an object stream, the index in a
/// cross-reference stream with a PNG predictor.
fn compressed() -> Vec<u8> {
    let mut b = Builder::new();
    b.stream(11, "/Filter/FlateDecode", &deflate(XML));
    let objects = [
        (1, "<</Type/Catalog/Names 3 0 R>>".to_owned()),
        (3, "<</EmbeddedFiles<</Names[(x)10 0 R]>>>>".to_owned()),
        (10, spec("factur-x.xml", 11)),
    ];
    let (mut head, mut body) = (String::new(), String::new());
    for (num, text) in &objects {
        head += &format!("{num} {} ", body.len());
        body += text;
        body.push(' ');
    }
    b.stream(
        20,
        &format!("/Type/ObjStm/N 3/First {}/Filter/FlateDecode", head.len()),
        &deflate((head + &body).as_bytes()),
    );
    let start = b.out.len();
    let rows = [
        (1, 2u8, 20, 0u8),
        (3, 2, 20, 1),
        (10, 2, 20, 2),
        (11, 1, b.offsets[0].1, 0),
        (20, 1, b.offsets[1].1, 0),
        (21, 1, start, 0),
    ];
    let mut data = Vec::new();
    let mut previous = [0u8; 4];
    let mut index = String::new();
    for (num, kind, at, i) in rows {
        let at = u16::try_from(at).unwrap().to_be_bytes();
        let row = [kind, at[0], at[1], i];
        data.push(2);
        data.extend((0..4).map(|c| row[c].wrapping_sub(previous[c])));
        previous = row;
        index += &format!("{num} 1 ");
    }
    b.stream(
        21,
        &format!(
            "/Type/XRef/W[1 2 1]/Index[{index}]/Size 22/Root 1 0 R/Filter/FlateDecode\
             /DecodeParms<</Predictor 12/Columns 4>>"
        ),
        &deflate(&data),
    );
    b.startxref(start)
}

#[test]
fn reads_object_and_cross_reference_streams() {
    let pdf = compressed();
    assert_found(&pdf);
    // Without its index the file is scanned, object streams included.
    let cut = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
    assert_found(&pdf[..cut]);
    let cut = pdf.windows(5).rposition(|w| w == b"/XRef").unwrap();
    assert_found(&pdf[..cut]);
}

#[test]
fn repairs_wrong_offsets() {
    let mut b = with_files(&[("factur-x.xml", XML)]);
    for (_, offset) in &mut b.offsets {
        *offset += 3;
    }
    assert_found(&b.table("/Root 1 0 R"));

    // Junk before the header moves everything.
    let pdf = with_files(&[("factur-x.xml", XML)]).table("/Root 1 0 R");
    assert_found(&[b"HTTP/1.1 200 OK\r\n\r\n", &pdf[..]].concat());

    // Line endings converted on the way.
    let mut b = Builder::new();
    b.object(10, &spec("factur-x.xml", 11));
    b.stream(11, "", XML);
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    let text = b.table("/Root 1 0 R");
    let converted: Vec<u8> = text
        .iter()
        .flat_map(|c| {
            if *c == b'\n' {
                vec![b'\r', b'\n']
            } else {
                vec![*c]
            }
        })
        .collect();
    let found = extract(&converted).unwrap().unwrap();
    assert!(found.xml.starts_with(b"<?xml"));
}

#[test]
fn finds_the_end_of_a_stream_with_a_wrong_length() {
    for length in ["5", "99999", "7 0 R", "-1", "11 0 R"] {
        let mut b = Builder::new();
        b.object(10, &spec("factur-x.xml", 11));
        b.object(
            11,
            &format!(
                "<</Length {length}>>\nstream\n{}\nendstream",
                std::str::from_utf8(XML).unwrap()
            ),
        );
        b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
        assert_found(&b.table("/Root 1 0 R"));
    }
}

#[test]
fn the_newest_version_of_a_file_wins() {
    let old = with_files(&[("factur-x.xml", b"<old/>")]).table("/Root 1 0 R");
    let before = old.windows(4).position(|w| w == b"xref").unwrap();
    let mut b = Builder {
        out: old,
        offsets: Vec::new(),
    };
    b.stream(11, "", XML);
    let pdf = b.table(&format!("/Root 1 0 R/Prev {before}"));
    assert_found(&pdf);
    // The same without any index.
    let damaged = String::from_utf8_lossy(&pdf).replace("startxref", "startxxxx");
    assert!(extract(damaged.as_bytes()).is_ok());
}

#[test]
fn says_when_a_pdf_is_encrypted() {
    let mut b = with_files(&[("factur-x.xml", XML)]);
    b.object(8, "<</Filter/Standard/V 2/R 3/P -44/O()/U()>>");
    let pdf = b.table("/Root 1 0 R/Encrypt 8 0 R");
    assert_eq!(extract(&pdf), Err(Error::Encrypted));
    let pdf = [&pdf[..pdf.len() - 20], b"%%EOF"].concat();
    assert_eq!(extract(&pdf), Err(Error::Encrypted));
}

#[test]
fn damaged_files_are_errors() {
    assert_eq!(extract(b""), Err(Error::NotAPdf));
    assert_eq!(extract(b"<?xml version='1.0'?><a/>"), Err(Error::NotAPdf));
    assert!(matches!(extract(b"%PDF-1.7\n"), Err(Error::Broken(_))));

    // The invoice itself is cut off.
    let data = deflate(&XML.repeat(50));
    let mut b = Builder::new();
    b.object(10, &spec("factur-x.xml", 11));
    b.stream(11, "/Filter/FlateDecode", &data[..data.len() / 2]);
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    assert!(matches!(
        extract(&b.table("/Root 1 0 R")),
        Err(Error::Broken(_))
    ));
    // Its specification points nowhere.
    let mut b = Builder::new();
    b.object(10, &spec("factur-x.xml", 11));
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    assert!(matches!(
        extract(&b.table("/Root 1 0 R")),
        Err(Error::Broken(_))
    ));
    // Or it is stored in a way no invoice is.
    let mut b = Builder::new();
    b.object(10, &spec("factur-x.xml", 11));
    b.stream(11, "/Filter/JPXDecode", XML);
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    assert_eq!(
        extract(&b.table("/Root 1 0 R")),
        Err(Error::UnsupportedFilter("JPXDecode".into()))
    );
}

#[test]
fn hostile_files_end() {
    let start = Instant::now();
    let ends = |pdf: &[u8]| {
        let result = extract(pdf);
        assert!(!matches!(result, Ok(Some(_))), "{result:?}");
    };

    // A decompression bomb, twice deflated.
    let mut bomb = vec![0u8; 400 << 20];
    bomb = deflate(&bomb);
    bomb = deflate(&bomb);
    let mut b = Builder::new();
    b.object(10, &spec("factur-x.xml", 11));
    b.stream(11, "/Filter[/FlateDecode/FlateDecode]", &bomb);
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    assert_eq!(extract(&b.table("/Root 1 0 R")), Err(Error::LimitExceeded));

    // Many attachments share one expensive object stream of rubbish.
    let mut b = Builder::new();
    b.stream(
        9,
        "/Type/ObjStm/N 1/First 4/Filter/FlateDecode",
        &deflate(&vec![b'['; 20 << 20]),
    );
    b.object(1, "<</Type/Catalog/AF[10 0 R]>>");
    ends(&b.table("/Root 1 0 R"));

    // References in circles.
    let mut b = Builder::new();
    b.object(1, "2 0 R").object(2, "1 0 R");
    ends(&b.table("/Root 1 0 R"));
    let mut b = Builder::new();
    b.object(10, "<</EF<</F 11 0 R>>/F(factur-x.xml)>>");
    b.object(11, "<</Length 11 0 R>>stream\n");
    b.object(1, "<</AF[10 0 R]>>");
    ends(&b.table("/Root 1 0 R"));

    // A cross-reference section that is its own predecessor, and huge counts.
    ends(b"%PDF-1.7\nxref\n0 0\ntrailer\n<</Prev 9>>\nstartxref\n9\n%%EOF");
    ends(b"%PDF-1.7\nxref\n0 99999999999\ntrailer\n<<>>\nstartxref\n9\n%%EOF");

    // Deep nesting, and tokens that invite repeated scans.
    for filler in [
        "[",
        "<<",
        "<</A",
        "(",
        "<",
        "1 0 obj ",
        "trailer<<",
        "1 0 obj<<>>stream ",
        "xref 0 1 ",
    ] {
        let pdf = [b"%PDF-1.7\n", filler.repeat(300_000).as_bytes()].concat();
        ends(&pdf);
        let pdf = [b"%PDF-1.7\n1 0 obj", filler.repeat(300_000).as_bytes()].concat();
        ends(&pdf);
    }
    // Generous: this runs unoptimised, on shared machines.
    assert!(start.elapsed() < Duration::from_secs(120));
}

/// Mutated files must give a result, whatever it is.
#[test]
fn survives_mutations() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    let tokens: [&[u8]; 12] = [
        b"<<",
        b">>",
        b"[",
        b"]",
        b"(",
        b" 0 R",
        b"obj",
        b"stream",
        b"/Length 9",
        b"-1",
        b"99999999999999999999",
        b"\0",
    ];
    let sources = [
        compressed(),
        with_files(&[("factur-x.xml", XML), ("a.pdf", b"x")]).table("/Root 1 0 R"),
        create(&common::demo(), &Options::default()).unwrap(),
    ];
    for (source, rounds) in sources.iter().zip([4000, 4000, 300]) {
        for _ in 0..rounds {
            let mut pdf = source.clone();
            for _ in 0..=random(6) {
                let at = random(pdf.len());
                match random(5) {
                    0 => pdf[at] = random(256) as u8,
                    1 => pdf.truncate(at.max(20)),
                    2 => {
                        let end = (at + random(40)).min(pdf.len());
                        pdf.drain(at..end);
                        pdf.push(b' ');
                    }
                    3 => {
                        let token = tokens[random(tokens.len())];
                        pdf.splice(at..at, token.iter().copied());
                    }
                    _ => {
                        let end = (at + random(200)).min(pdf.len());
                        let piece = pdf[at..end].to_vec();
                        let to = random(pdf.len());
                        pdf.splice(to..to, piece);
                    }
                }
            }
            let _ = extract(&pdf);
        }
    }
}
