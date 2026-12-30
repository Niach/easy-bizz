//! German and English for everything the app says.
//!
//! The words are written in German, in the surfaces, in the screens and in
//! the app core; `assets/en.json` has the English for each, by the German
//! text. `{}` stands for what is filled in, `{0}`, `{1}` where English wants
//! another order.
//!
//! - [`t`] and [`tr!`](crate::tr): a text of the screens;
//! - [`said`]: a sentence the core has already put together;
//! - [`surface`]: a compiled surface.
//!
//! What goes to others stays German: the invoices, the mails to customers
//! and the files for DATEV. Amounts and dates look German in both, as on the
//! invoices they are compared with.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "de")]
    German,
    #[serde(rename = "en")]
    English,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::German => "de",
            Language::English => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Language> {
        [Language::German, Language::English]
            .into_iter()
            .find(|l| l.code() == code)
    }

    /// The computer's: English where that is its language, else German.
    pub fn of_the_system() -> Language {
        Language::of_locale(&sys_locale::get_locale().unwrap_or_default())
    }

    fn of_locale(locale: &str) -> Language {
        let language = locale.split(['-', '_', '.']).next().unwrap_or("");
        if language.eq_ignore_ascii_case("en") {
            Language::English
        } else {
            Language::German
        }
    }
}

/// One language at a time, for the whole app.
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        0 => Language::German,
        _ => Language::English,
    }
}

pub fn set(language: Language) {
    CURRENT.store(language as u8, Ordering::Relaxed);
}

static ENGLISH: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/en.json")).expect("en.json is a list of texts")
});

/// The German text of a sentence with something filled in, cut at the gaps.
struct Pattern {
    parts: Vec<&'static str>,
    english: &'static str,
}

/// Those with the most words of their own first.
static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let mut all: Vec<Pattern> = ENGLISH
        .iter()
        // Whole sentences only: "{} neu" would find itself in any text.
        .filter(|(german, _)| {
            german.contains("{}")
                && (german.ends_with('.') || german.ends_with(": {}") || german.ends_with(". {}"))
        })
        .map(|(german, english)| Pattern {
            parts: german.split("{}").collect(),
            english,
        })
        .collect();
    all.sort_by_key(|p| std::cmp::Reverse((p.own(), p.parts[0])));
    all
});

impl Pattern {
    fn own(&self) -> usize {
        self.parts.iter().map(|p| p.len()).sum()
    }

    /// What fills the gaps, if `text` is this sentence.
    fn gaps<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (first, rest) = self.parts.split_first()?;
        let (last, middle) = rest.split_last()?;
        let mut left = text.strip_prefix(first)?.strip_suffix(last)?;
        let mut gaps = Vec::new();
        for part in middle {
            let (gap, after) = left.split_once(part)?;
            gaps.push(gap);
            left = after;
        }
        gaps.push(left);
        // Each line is a sentence of its own.
        (!gaps.iter().any(|g| g.contains('\n'))).then_some(gaps)
    }
}

/// A text in the app's language.
pub fn t(german: &'static str) -> &'static str {
    match current() {
        Language::German => german,
        Language::English => ENGLISH.get(german).map_or(german, String::as_str),
    }
}

/// Fills the gaps of a text: `{}` in order, `{1}` by number.
pub fn fill(text: &str, values: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let (mut rest, mut next) = (text, 0);
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let Some((name, after)) = after.split_once('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        let at = name.parse().unwrap_or(next);
        next += 1;
        match values.get(at) {
            Some(value) => out.push_str(&value.to_string()),
            // Not a gap of ours, such as `{JJJJ}` of a numbering pattern.
            None => out.push_str(&format!("{{{name}}}")),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// A text with values filled in, in the app's language: like `format!`, with
/// the values after the text.
#[macro_export]
macro_rules! tr {
    ($text:literal $(, $value:expr)* $(,)?) => {
        $crate::lang::fill($crate::lang::t($text), &[$(&$value as &dyn std::fmt::Display),*])
    };
}

/// What the core says, in the app's language: a sentence it wrote in German,
/// or several after each other. What is not known stays as it is.
pub fn said(german: &str) -> String {
    match current() {
        Language::German => german.into(),
        Language::English => in_english(german),
    }
}

fn in_english(german: &str) -> String {
    if german.contains('\n') {
        let lines: Vec<String> = german.lines().map(in_english).collect();
        return lines.join("\n");
    }
    known(german)
        .or_else(|| sentences(german))
        .unwrap_or_else(|| german.into())
}

fn known(german: &str) -> Option<String> {
    if let Some(english) = ENGLISH.get(german) {
        return Some(english.clone());
    }
    PATTERNS.iter().find_map(|p| {
        let gaps = p.gaps(german)?;
        // A gap may hold a sentence of its own; a name or an amount stays.
        let gaps: Vec<String> = gaps
            .into_iter()
            .map(|gap| match gap.contains(' ') {
                true => in_english(gap),
                false => gap.into(),
            })
            .collect();
        let values: Vec<&dyn Display> = gaps.iter().map(|g| g as &dyn Display).collect();
        Some(fill(p.english, &values))
    })
}

/// The first sentences that are known together, then the rest.
fn sentences(german: &str) -> Option<String> {
    let ends: Vec<usize> = german.match_indices(". ").map(|(at, _)| at + 1).collect();
    ends.iter().rev().find_map(|end| {
        let (first, rest) = german.split_at(*end);
        let first = known(first)?;
        Some(format!("{first} {}", in_english(rest.trim_start())))
    })
}

/// The properties of a surface's components that a person reads.
const READ: [&str; 11] = [
    "text",
    "label",
    "title",
    "placeholder",
    "searchPlaceholder",
    "emptyText",
    "description",
    "alt",
    "submit",
    "content",
    "accessibility",
];

/// Puts a compiled surface into the app's language.
pub fn surface(message: &mut Value) {
    if current() == Language::German {
        return;
    }
    texts(message, &mut |text| {
        if let Some(english) = ENGLISH.get(text.as_str()) {
            text.clone_from(english);
        }
    });
}

/// Every text of a compiled surface that a person reads, also the ones a
/// condition chooses from, and the names suggested for files.
fn texts(message: &mut Value, found: &mut impl FnMut(&mut String)) {
    if let Some(components) = message
        .pointer_mut("/createSurface/components")
        .and_then(Value::as_array_mut)
    {
        components.iter_mut().for_each(|c| properties(c, found));
    }
}

fn properties(value: &mut Value, found: &mut impl FnMut(&mut String)) {
    match value {
        Value::Object(map) => {
            for (name, value) in map.iter_mut() {
                match value {
                    _ if READ.contains(&name.as_str()) => read(value, found),
                    // `Event("sichern", {name: "…"})`
                    Value::Object(event) if name == "event" => {
                        if let Some(name) = event.get_mut("context").and_then(|c| c.get_mut("name"))
                        {
                            read(name, found);
                        }
                    }
                    _ => properties(value, found),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| properties(v, found)),
        _ => {}
    }
}

/// A text, or a call that makes one: only its results are read, not what it
/// compares.
fn read(value: &mut Value, found: &mut impl FnMut(&mut String)) {
    match value {
        Value::String(text) => found(text),
        Value::Array(items) => items.iter_mut().for_each(|v| read(v, found)),
        Value::Object(call) if call.contains_key("@call") => {
            let Some(args) = call.get_mut("args").and_then(Value::as_object_mut) else {
                return;
            };
            for (name, arg) in args {
                if matches!(name.as_str(), "then" | "else" | "values") {
                    read(arg, found);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;
    use crate::screens::Screen;

    const SHELL: [&str; 2] = [
        include_str!("../surfaces/leiste.a2ui"),
        include_str!("../surfaces/hinweis.a2ui"),
    ];

    /// Words a person reads, not `$/path`, `RE-88123` or `·`.
    fn has_words(text: &str) -> bool {
        let letters = |word: &str| word.chars().filter(|c| c.is_alphabetic()).count();
        text.split_whitespace().any(|word| letters(word) >= 2)
    }

    /// The string literals of a source file up to its tests.
    fn literals(source: &str) -> Vec<(String, String)> {
        let source = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let mut found = Vec::new();
        let mut before = String::new();
        let mut rest = source;
        while let Some(c) = rest.chars().next() {
            if rest.starts_with("//") {
                rest = rest.find('\n').map_or("", |end| &rest[end..]);
                continue;
            }
            if rest.starts_with("'\"'") {
                rest = &rest[3..];
                continue;
            }
            if c != '"' {
                before.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let mut text = String::new();
            let mut chars = rest[1..].char_indices();
            let mut end = rest.len();
            while let Some((at, c)) = chars.next() {
                match c {
                    '"' => {
                        end = at + 2;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some((_, 'n')) => text.push('\n'),
                        Some((_, '\n')) => {
                            // A continued line: its indent does not count.
                            while chars.as_str().starts_with(char::is_whitespace) {
                                chars.next();
                            }
                        }
                        Some((_, 'u')) => {
                            let code: String = chars
                                .by_ref()
                                .map(|(_, c)| c)
                                .take_while(|c| *c != '}')
                                .collect();
                            let code = u32::from_str_radix(code.trim_start_matches('{'), 16);
                            text.extend(code.ok().and_then(char::from_u32));
                        }
                        Some((_, c)) => text.push(c),
                        None => {}
                    },
                    c => text.push(c),
                }
            }
            found.push((before.trim_end().to_string(), text));
            before.clear();
            rest = &rest[end..];
        }
        found
    }

    /// `{name}` and `{0}` as the plain gap they are.
    fn plain(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('{') {
            let (name, after) = after.split_once('}').unwrap_or(("", after));
            out.push_str(before);
            match name.starts_with(|c: char| c.is_uppercase()) {
                true => out.push_str(&format!("{{{name}}}")),
                false => out.push_str("{}"),
            }
            rest = after;
        }
        out + rest
    }

    fn sources(folder: &Path) -> Vec<String> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(sources(&path));
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(std::fs::read_to_string(path).unwrap());
            }
        }
        found
    }

    /// What takes a text to show.
    const CALLS: [&str; 6] = [
        "t(",
        "tr!(",
        "UserError::new(",
        ".detail(",
        "message:",
        "p.message =",
    ];

    /// Every German text the app can show.
    fn german() -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        // The surfaces.
        let mut messages: Vec<Value> = Vec::new();
        for screen in Screen::ALL {
            messages.extend(screen.messages().unwrap());
        }
        for source in SHELL {
            messages.extend(eui_core::express::compile(source, "x").unwrap());
        }
        for message in &mut messages {
            texts(message, &mut |text| {
                all.insert(text.clone());
            });
        }
        // What the screens put together, and the errors they make.
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        for source in sources(&here.join("src")) {
            for (before, text) in literals(&source) {
                let shown = CALLS.iter().any(|call| {
                    before
                        .strip_suffix(call)
                        .is_some_and(|b| !b.ends_with(char::is_alphanumeric))
                });
                if shown || is_sentence(&text) {
                    all.insert(plain(&text));
                }
            }
        }
        // What the core says.
        for source in sources(&here.join("../app/src")) {
            for (_, text) in literals(&source) {
                if is_sentence(&text) {
                    all.insert(plain(&text));
                }
            }
        }
        let core = include_str!("../../app/data/rules_de.tsv");
        all.extend(
            core.lines()
                .filter_map(|l| Some(l.split_once('\t')?.1.into())),
        );
        // The kind of an invoice, which the mail names in German.
        all.extend(["Rechnung", "Stornorechnung", "Gutschrift"].map(String::from));
        all.retain(|text| has_words(&text.replace("{}", "")) && !same_in_both(text));
        all
    }

    /// A German sentence, as opposed to code, names and English.
    fn is_sentence(text: &str) -> bool {
        text.contains(' ')
            && (text.ends_with('.') || text.ends_with("}") && plain(text).ends_with(": {}"))
            && text.starts_with(|c: char| c.is_uppercase() || c == '{')
            && !STAYS.iter().any(|start| text.starts_with(start))
    }

    /// Goes to customers or stands on the invoice.
    const STAYS: [&str; 8] = [
        "Sofort zahlbar",
        "Diese Stornorechnung hebt",
        "Bitte nicht überweisen.\n",
        "{cancels}",
        "Gemäß § 19",
        "{NOT_E_INVOICE}",
        "{HEADER}",
        // Four fields; each has its own sentence.
        "{} fehlt.",
    ];

    /// Names, units and examples.
    fn same_in_both(text: &str) -> bool {
        const SAME: [&str; 19] = [
            "Deutsch",
            "English",
            "IBAN",
            "IBAN {}",
            "Liechtenstein",
            "Logo",
            "Malta",
            "Name",
            "Portugal",
            "SKR03",
            "SKR04",
            "Set",
            "Status",
            "USA",
            "easy-bizz",
            "imap.example.org",
            "kg",
            "km",
            "smtp.example.org",
        ];
        SAME.contains(&text)
    }

    /// Both name the same gaps, so nothing that was filled in is lost.
    #[test]
    fn a_translation_has_the_gaps_of_its_text() {
        // "Beide" and "Alle" read the same in English.
        const FEWER: &str = "{} auf 0\u{a0}% setzen";
        for (german, english) in ENGLISH.iter().filter(|(g, _)| *g != FEWER) {
            let gaps = |text: &str| text.matches("{}").count();
            assert_eq!(gaps(german), gaps(english), "{german}");
        }
    }

    #[test]
    fn what_the_core_says_is_recognised() {
        let says = |german: &str, english: &str| assert_eq!(in_english(german), english);
        says("Der Tag liegt in der Zukunft.", "The day is in the future.");
        says(
            "Der Monat 11/2026 ist abgeschlossen. Bitte ein Buchungsdatum ab 01.12.2026 wählen.",
            "The month 11/2026 is closed. Please choose an entry date from 01.12.2026 on.",
        );
        // A name with a full stop is no end of a sentence.
        says(
            "Von Dr. Muster GmbH gibt es schon eine Rechnung mit der Nummer A. 1. Bitte nicht doppelt buchen.",
            "There is already an invoice from Dr. Muster GmbH with the number A. 1. Please don't record it twice.",
        );
        // Several after each other, and one inside another.
        says(
            "Die Rechnung wurde nicht ausgestellt. Der zu zahlende Betrag fehlt. Der Name des Käufers fehlt.",
            "The invoice was not issued. The amount to pay is missing. The buyer's name is missing.",
        );
        says(
            "Der Steuerbetrag ist falsch berechnet. Es geht um: steuerfreie Ausfuhr.",
            "The VAT amount is calculated wrongly. This is about: VAT-free export.",
        );
        says(
            "Der Name des Kunden fehlt.\nEtwas Fremdes",
            "The customer's name is missing.\nEtwas Fremdes",
        );
        // What the till extension leaves out.
        says(
            "Nicht übernommen: Abschluss 7 vom 02.11.2026: Er ist schon mit anderen Zahlen vorhanden. Der vorhandene bleibt unverändert.",
            "Not imported: Closing 7 of 02.11.2026: It is already here with other figures. The one that is here stays as it is.",
        );
        says(
            "Nicht übernommen: Abschluss 9 aus b.zip: Die Angaben sind unvollständig oder nicht lesbar.",
            "Not imported: Closing 9 from b.zip: The details are incomplete or cannot be read.",
        );
        says("Rechnungen & Söhne GmbH", "Rechnungen & Söhne GmbH");
    }

    #[test]
    fn values_go_where_the_text_wants_them() {
        assert_eq!(fill("{} von {}", &[&1, &"zwei"]), "1 von zwei");
        assert_eq!(fill("{1} of {0}", &[&1, &"two"]), "two of 1");
        assert_eq!(fill("{} mit {NNNN}", &[&1]), "1 mit {NNNN}");
        // What is filled in is not looked at again.
        assert_eq!(fill("{} und {}", &[&"{}", &2]), "{} und 2");
    }

    #[test]
    fn the_computer_decides_until_someone_chooses() {
        assert_eq!(Language::of_locale("en-GB"), Language::English);
        assert_eq!(Language::of_locale("en_US.UTF-8"), Language::English);
        assert_eq!(Language::of_locale("de-AT"), Language::German);
        assert_eq!(Language::of_locale("fr-FR"), Language::German);
        assert_eq!(Language::of_locale(""), Language::German);
    }

    #[test]
    fn every_text_is_there_in_english() {
        let missing: Vec<String> = german()
            .into_iter()
            .filter(|text| !ENGLISH.contains_key(text))
            .collect();
        assert!(
            missing.is_empty(),
            "{}",
            serde_json::to_string_pretty(&missing).unwrap()
        );
    }
}
