//! Written PDFs read back, and carry exactly the XML of the invoice.

mod common;

use chrono::{DateTime, Utc};
use einvoice::Format;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use zugferd::{Error, Options, Profile, create, extract};

fn options(profile: Profile) -> Options {
    Options {
        profile,
        created: DateTime::<Utc>::from_timestamp(1_800_000_000, 0),
        ..Options::default()
    }
}

/// A flat two-tone mark on a transparent ground.
fn logo() -> Vec<u8> {
    let image = RgbaImage::from_fn(300, 100, |x, y| match (x / 100, y) {
        (0, _) if x + y > 100 => Rgba([60, 90, 80, 255]),
        (1, 30..70) => Rgba([150, 110, 70, 255]),
        _ => Rgba([0, 0, 0, 0]),
    });
    let mut out = std::io::Cursor::new(Vec::new());
    DynamicImage::from(image)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[test]
fn embeds_the_xml_of_every_fixture() {
    for (i, (name, invoice)) in common::fixtures().into_iter().enumerate() {
        // Unoptimised this takes a while, so XRECHNUNG gets a sample.
        let profiles = [Profile::En16931, Profile::XRechnung];
        for profile in &profiles[..if i % 5 == 0 { 2 } else { 1 }] {
            let profile = *profile;
            if invoice.has_extension_terms() {
                let refused = create(&invoice, &options(profile));
                assert_eq!(refused, Err(Error::ExtensionTerms), "{name}");
                continue;
            }
            let pdf = create(&invoice, &options(profile)).unwrap();
            let embedded = extract(&pdf).unwrap().expect("embedded XML");
            assert_eq!(embedded.file_name, profile.file_name(), "{name}");
            assert_eq!(embedded.relationship.as_deref(), Some("Alternative"));
            assert!(embedded.other_files.is_empty());

            let mut expected = invoice.clone();
            expected.process.specification_identifier = profile.specification_identifier().into();
            if profile == Profile::XRechnung {
                expected
                    .process
                    .business_process_type
                    .get_or_insert("urn:fdc:peppol.eu:2017:poacc:billing:01:1.0".into());
            }
            let xml = String::from_utf8(embedded.xml).unwrap();
            assert_eq!(xml, einvoice::write(&expected, Format::Cii), "{name}");
        }
    }
}

#[test]
fn the_same_invoice_gives_the_same_bytes() {
    let options = options(Profile::En16931);
    let one = create(&common::demo(), &options).unwrap();
    assert_eq!(one, create(&common::demo(), &options).unwrap());
    assert!(one.starts_with(b"%PDF-1.7\n%"));
}

#[test]
fn takes_png_and_jpeg_logos_only() {
    let with = |logo: Vec<u8>| {
        create(
            &common::demo(),
            &Options {
                logo: Some(logo),
                ..Options::default()
            },
        )
    };
    with(logo()).unwrap();
    let mut jpeg = std::io::Cursor::new(Vec::new());
    DynamicImage::new_rgb8(40, 300)
        .write_to(&mut jpeg, ImageFormat::Jpeg)
        .unwrap();
    with(jpeg.into_inner()).unwrap();
    for bad in [b"".to_vec(), b"<svg/>".to_vec(), logo()[..60].to_vec()] {
        assert!(matches!(with(bad), Err(Error::Logo(_))));
    }
}

/// Writes PDFs for veraPDF and Mustang, see README.md.
#[test]
#[ignore = "needs EASY_BIZZ_ZUGFERD_OUT, the directory to write to"]
fn write_for_external_validators() {
    let dir = std::env::var("EASY_BIZZ_ZUGFERD_OUT").expect("EASY_BIZZ_ZUGFERD_OUT");
    let dir = std::path::Path::new(&dir);
    for (folder, profile) in [
        ("en16931", Profile::En16931),
        ("xrechnung", Profile::XRechnung),
    ] {
        let dir = dir.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let mut invoices = common::fixtures();
        invoices.push(("demo".into(), common::demo()));
        invoices.push(("demo-long".into(), common::long_demo(60)));
        for (name, invoice) in invoices {
            let pdf = create(&invoice, &options(profile)).unwrap();
            std::fs::write(dir.join(format!("{name}.pdf")), pdf).unwrap();
        }
        let with_logo = Options {
            logo: Some(logo()),
            ..options(profile)
        };
        let pdf = create(&common::demo(), &with_logo).unwrap();
        std::fs::write(dir.join("demo-logo.pdf"), pdf).unwrap();
    }
}
