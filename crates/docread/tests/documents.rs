//! Whole documents, as PDFs with text and as scans. All of them are made up;
//! `files/make.py` writes them.

use docread::{Business, Kind, Known, Other, Source, Suggestion};

fn known() -> Known {
    Known {
        own: Business {
            name: "Laden am Markt".into(),
            ..Business::default()
        },
        suppliers: Vec::new(),
    }
}

fn read(name: &str) -> (docread::Document, Suggestion) {
    let path = format!("{}/tests/files/{name}.pdf", env!("CARGO_MANIFEST_DIR"));
    let document = docread::read(std::fs::read(path).unwrap()).unwrap();
    let suggestion = docread::suggest(&document, &known());
    (document, suggestion)
}

/// Every value, `?` behind the ones that are not certain, `-` for none.
fn all(s: &Suggestion) -> String {
    macro_rules! said {
        ($($field:ident)+) => {
            [$(match &s.$field {
                Some(v) => format!("{}{}", v.value, if v.sure { "" } else { "?" }),
                None => "-".into(),
            }),+].join(" | ")
        };
    }
    said!(supplier vat_id number date due_date net vat gross due iban reference)
}

const NORMAL: &str = "Nordpapier GmbH | DE123456788 | R-2841 | 2026-12-28 | 2027-01-11 | \
    180.00 | 34.20 | 214.20 | 214.20 | DE62210500001234567890 | R-2841 / 10842";
const MIXED: &str = "Kontor Kaffee KG | DE234567894 | RE-9814 | 2026-12-27 | 2027-01-10? | \
    279.00 | 29.01 | 308.01 | 308.01 | DE89370400440532013000 | -";
const PART_PAID: &str = "Büro Hansen? | - | RE-88123 | 2026-12-19 | 2027-01-02 | \
    222.10 | 42.20 | 264.30 | 200.00 | DE62210500001234567890 | RE-88123";
const TWO_PAGES: &str = "Glaswerk Alster e.K. | DE345678914 | 2026/0931 | 2026-12-05 | 2026-12-15 | \
    400.00 | 76.00 | 476.00 | 476.00 | DE22200411110123456789 | -";

#[test]
fn invoices_with_text() {
    for (name, expected) in [
        ("a_normal", NORMAL),
        ("b_gemischt", MIXED),
        ("d_skonto", PART_PAID),
        (
            "e_klein",
            "Malerbetrieb Muster | - | R-2026-017 | 2026-11-23 | 2026-12-07? | \
             2150.00 | 0 | 2150.00 | 2150.00 | DE89370400440532013000 | -",
        ),
        (
            "f_english",
            "Acme Cloud Services Ltd? | IE1234567FA | INV-2026-00042 | 2026-12-03 | 2027-01-02 | \
             1250.00 | 0.00 | 1250.00 | 1250.00 | - | -",
        ),
        ("g_zwei", TWO_PAGES),
    ] {
        let (document, s) = read(name);
        assert_eq!(all(&s), expected, "{name}");
        assert_eq!((s.kind, s.kind_sure), (Kind::Invoice, true), "{name}");
        assert!(document.pages.iter().all(|p| p.source == Source::Text));
    }
    let rates = read("b_gemischt").1.rates;
    let rates: Vec<String> = rates
        .iter()
        .map(|r| format!("{} {} {}", r.rate, r.net, r.vat))
        .collect();
    assert_eq!(rates, ["7 200.00 14.00", "19 79.00 15.01"]);
}

#[test]
fn a_credit_note_is_positive_and_says_so() {
    let (_, s) = read("c_gutschrift");
    assert_eq!((s.kind, s.kind_sure), (Kind::CreditNote, true));
    assert_eq!(
        all(&s),
        "Glaswerk Alster e.K. | DE345678914 | GS-184 | 2026-12-23 | - | \
         41.00 | 7.79 | 48.79 | 48.79 | DE22200411110123456789 | -"
    );
    assert_eq!(s.rates[0].net.to_string(), "41.00");
}

/// A value read from a scan is right, or it is not called certain.
#[test]
fn scans_say_the_same() {
    for (name, turn, expected) in [
        ("s_a_gut", 0, NORMAL),
        ("s_a_180", 2, NORMAL),
        ("s_b_schief", 0, MIXED),
        ("s_d_90", 1, PART_PAID),
        ("s_g_zwei", 0, TWO_PAGES),
    ] {
        let (document, s) = read(name);
        assert_eq!(all(&s), expected, "{name}");
        assert!(!s.hard_to_read);
        for page in &document.pages {
            assert_eq!((page.source, page.turn), (Source::Recognised, turn));
            assert!(page.aspect > 1.3, "upright: {}", page.aspect);
        }
        // Its place is on the page as it is shown upright.
        let (page, area) = s.gross.unwrap().at.unwrap();
        assert_eq!(page + 1, document.pages.len());
        assert!(area.x > 0.6 && area.y < 0.6, "{name}: {area:?}");
    }
}

#[test]
fn a_poor_scan_says_that_it_is_one() {
    let (_, s) = read("s_a_unlesbar");
    assert!(s.hard_to_read);
    assert_eq!((s.kind, s.kind_sure), (Kind::Invoice, false));
    assert_eq!(
        all(&s),
        "NORDPAPIER? | - | - | - | - | - | - | - | - | - | -"
    );
}

#[test]
fn papers_that_are_no_invoices() {
    for (name, other) in [
        ("n_agb", Other::Terms),
        ("n_angebot", Other::Offer),
        ("n_auftrag", Other::OrderConfirmation),
        ("n_datenschutz", Other::Privacy),
        ("n_lieferschein", Other::DeliveryNote),
        ("n_mahnung", Other::Reminder),
        ("n_preise", Other::PriceList),
        ("n_versand", Other::Shipping),
        ("n_werbung", Other::Advert),
        ("s_n_liefer", Other::DeliveryNote),
    ] {
        assert_eq!(read(name).1.kind, Kind::Other(other), "{name}");
    }
}

#[test]
fn a_page_is_drawn_upright() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/files/s_d_90.pdf");
    let png = docread::picture(std::fs::read(file).unwrap(), 0, 300, 1).unwrap();
    let picture = image::load_from_memory(&png).unwrap();
    assert_eq!(picture.width(), 300);
    assert!((420..430).contains(&picture.height()));
}

#[test]
fn what_is_no_pdf_says_so() {
    for bytes in [&b""[..], b"%PDF-1.7\n", b"%PDF-1.4 garbage \xff\xfe"] {
        assert_eq!(
            docread::read(bytes.to_vec()),
            Err(docread::Error::Unreadable)
        );
    }
}
