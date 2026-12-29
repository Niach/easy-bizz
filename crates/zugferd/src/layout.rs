//! The readable invoice: A4 pages in the manner of DIN 5008 form B.
//!
//! The layout shows what the model holds and computes nothing, so the page
//! cannot disagree with the XML written from the same model.
//!
//! Lengths are millimetres from the top left corner of the page.

use einvoice::Invoice;
use einvoice::model::{
    AllowanceCharge, Contact, Decimal, Identifier, InvoiceLine, LineAllowanceCharge, PostalAddress,
};

use crate::german::{self, date, money, number, percent};
use crate::text::{Fonts, Glyph, PT, Style, Weight};

pub(crate) const WIDTH: f32 = 210.0;
pub(crate) const HEIGHT: f32 = 297.0;
const LEFT: f32 = 25.0;
const RIGHT: f32 = 190.0;
/// Where the text of a continuation page starts.
const TOP: f32 = 27.0;
/// Address field of form B: 45 mm from the top, recipient below the 17.7 mm
/// zone for the return address.
const ADDRESS_TOP: f32 = 45.0;
const RECIPIENT_TOP: f32 = 62.7;
const RECIPIENT_HEIGHT: f32 = 27.3;
const ADDRESS_WIDTH: f32 = 75.0;
/// The information block beside the address field.
const INFO_LEFT: f32 = 125.0;
const INFO_TOP: f32 = 50.0;
const INFO_LABEL: f32 = 28.5;
/// Where the text starts under address field and information block.
const BODY_TOP: f32 = 98.5;
/// The box a logo is fitted into.
const LOGO_WIDTH: f32 = 60.0;
const LOGO_HEIGHT: f32 = 22.0;
const LETTERHEAD_TOP: f32 = 13.0;

const fn style(weight: Weight, size: f32, gray: f32) -> Style {
    Style {
        weight,
        size,
        gray,
        tabular: false,
    }
}
const BODY: Style = style(Weight::Regular, 9.5, 0.0);
const STRONG: Style = style(Weight::SemiBold, 9.5, 0.0);
const DETAIL: Style = style(Weight::Regular, 8.0, 0.35);
const TITLE: Style = style(Weight::SemiBold, 15.0, 0.0);
const LETTERHEAD: Style = style(Weight::SemiBold, 13.0, 0.0);
const FOOTER: Style = style(Weight::Regular, 7.0, 0.35);

/// Something on a page.
#[derive(Debug, Clone)]
pub(crate) enum Op {
    Text {
        x: f32,
        /// The baseline.
        y: f32,
        style: Style,
        glyphs: Vec<Glyph>,
    },
    /// A horizontal hairline.
    Rule {
        x: f32,
        y: f32,
        width: f32,
        gray: f32,
    },
    /// The logo, by its top left corner.
    Logo {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

pub(crate) type Page = Vec<Op>;

/// Lays out the invoice. `logo` is the logo's size in pixels; a
/// `cancellation` cancels a whole other invoice.
pub(crate) fn pages(
    inv: &Invoice,
    fonts: &Fonts,
    logo: Option<(u32, u32)>,
    cancellation: bool,
) -> Vec<Page> {
    let footer = Footer::new(inv, fonts);
    let mut layout = Layout {
        fonts,
        pages: vec![Page::new()],
        y: TOP,
        bottom: footer.top - 6.0,
        currency: inv.currency_code.clone(),
        cancellation,
    };
    layout.letterhead(inv, logo);
    layout.address_field(inv);
    layout.information_block(inv);
    layout.heading(inv);
    layout.positions(inv);
    layout.totals(inv);
    if cancellation {
        layout.nothing_to_pay(inv);
    } else {
        layout.payment(inv);
    }
    layout.further(inv, footer.moved_legal.as_deref());
    layout.finish(inv, &footer)
}

struct Layout<'a> {
    fonts: &'a Fonts,
    pages: Vec<Page>,
    /// The top of what comes next.
    y: f32,
    /// Where the text area ends.
    bottom: f32,
    currency: String,
    cancellation: bool,
}

impl Layout<'_> {
    fn title(&self, inv: &Invoice) -> &'static str {
        if self.cancellation {
            "Stornorechnung"
        } else {
            german::title(&inv.type_code)
        }
    }

    fn push(&mut self, op: Op) {
        if let Some(page) = self.pages.last_mut() {
            page.push(op);
        }
    }

    /// One line of text in the line box starting at `top`.
    fn text(&mut self, x: f32, top: f32, style: Style, text: &str) {
        let glyphs = self.fonts.shape(style, text);
        if glyphs.is_empty() {
            return;
        }
        self.push(Op::Text {
            x,
            y: baseline(top, style),
            style,
            glyphs,
        });
    }

    fn text_right(&mut self, right: f32, top: f32, style: Style, text: &str) {
        let style = Style {
            tabular: true,
            ..style
        };
        let width = self.fonts.width(style, text);
        self.text(right - width, top, style, text);
    }

    /// Right-aligned text that shrinks rather than exceed `width`.
    fn text_right_fit(&mut self, right: f32, top: f32, style: Style, width: f32, text: &str) {
        let style = Style {
            tabular: true,
            ..style
        };
        let needed = self.fonts.width(style, text);
        let size = if needed > width {
            style.size * width / needed
        } else {
            style.size
        };
        self.text_right(right, top, Style { size, ..style }, text);
    }

    fn rule(&mut self, x: f32, y: f32, width: f32, gray: f32) {
        self.push(Op::Rule { x, y, width, gray });
    }

    fn new_page(&mut self) {
        self.pages.push(Page::new());
        self.y = TOP;
    }

    /// Starts a new page unless `height` fits on this one.
    fn ensure(&mut self, height: f32) -> bool {
        if self.y + height <= self.bottom || self.y <= TOP {
            return false;
        }
        self.new_page();
        true
    }

    fn paragraph(&mut self, style: Style, text: &str) {
        for line in self.fonts.wrap(style, text, RIGHT - LEFT) {
            self.ensure(style.line());
            self.text(LEFT, self.y, style, &line);
            self.y += style.line();
        }
    }

    /// A headed block of labels and values. The heading never stands alone.
    fn section(&mut self, title: &str, rows: &[(String, String)]) {
        if rows.is_empty() {
            return;
        }
        let label_width = 42.0;
        let rows: Vec<_> = rows
            .iter()
            .map(|(label, value)| {
                let indent = if label.is_empty() { 0.0 } else { label_width };
                let labels = self.fonts.wrap(BODY, label, label_width - 3.0);
                let values = self.fonts.wrap(BODY, value, RIGHT - LEFT - indent);
                (indent, labels, values)
            })
            .collect();
        let lines: usize = rows.iter().map(|(_, l, v)| l.len().max(v.len())).sum();
        self.y += 5.0;
        // In one piece if a page can hold it.
        let head = STRONG.line() + 0.8;
        let height = head + lines as f32 * BODY.line();
        self.ensure(if height <= self.bottom - TOP {
            height
        } else {
            head + 2.0 * BODY.line()
        });
        self.text(LEFT, self.y, STRONG, title);
        self.y += head;
        for (indent, labels, values) in rows {
            for i in 0..labels.len().max(values.len()) {
                self.ensure(BODY.line());
                if let Some(l) = labels.get(i) {
                    self.text(LEFT, self.y, Style { gray: 0.35, ..BODY }, l);
                }
                if let Some(v) = values.get(i) {
                    self.text(LEFT + indent, self.y, BODY, v);
                }
                self.y += BODY.line();
            }
        }
    }

    fn letterhead(&mut self, inv: &Invoice, logo: Option<(u32, u32)>) {
        if let Some((w, h)) = logo {
            let (w, h) = (w.max(1) as f32, h.max(1) as f32);
            let scale = (LOGO_WIDTH / w).min(LOGO_HEIGHT / h);
            self.push(Op::Logo {
                x: LEFT,
                y: LETTERHEAD_TOP,
                width: w * scale,
                height: h * scale,
            });
            return;
        }
        let mut y = LETTERHEAD_TOP;
        let name = inv.seller.trading_name.as_ref().unwrap_or(&inv.seller.name);
        for line in self
            .fonts
            .wrap(LETTERHEAD, name, RIGHT - LEFT)
            .iter()
            .take(3)
        {
            self.text(LEFT, y, LETTERHEAD, line);
            y += LETTERHEAD.line();
        }
    }

    fn address_field(&mut self, inv: &Invoice) {
        // The return address, at the bottom of its zone.
        let seller = &inv.seller;
        let mut sender = vec![seller.name.clone()];
        if let Some(a) = &seller.address {
            sender.extend(a.line1.clone());
            sender.extend(city(a));
        }
        let small = style(Weight::Regular, 6.5, 0.35);
        let lines = self.fonts.wrap(small, &sender.join(" · "), ADDRESS_WIDTH);
        let shown = lines.len().min(4);
        let mut y = RECIPIENT_TOP - 1.5 - shown as f32 * small.line();
        y = y.max(ADDRESS_TOP);
        for line in &lines[..shown] {
            self.text(LEFT, y, small, line);
            y += small.line();
        }

        let buyer = &inv.buyer;
        let mut lines = vec![buyer.name.clone()];
        lines.extend(buyer.trading_name.clone().filter(|t| *t != buyer.name));
        if let Some(c) = &buyer.contact {
            lines.extend(c.department.clone());
            lines.extend(c.name.clone());
        }
        if let Some(a) = &buyer.address {
            lines.extend(address_lines(a, seller.address.as_ref()));
        }
        // Six lines fit at the normal size; more make the text smaller.
        let mut recipient = style(Weight::Regular, 10.0, 0.0);
        let mut wrapped;
        loop {
            wrapped = lines
                .iter()
                .flat_map(|l| self.fonts.wrap(recipient, l, ADDRESS_WIDTH))
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>();
            if wrapped.len() as f32 * line_of(recipient) <= RECIPIENT_HEIGHT || recipient.size < 6.0
            {
                break;
            }
            recipient.size -= 0.5;
        }
        let mut y = RECIPIENT_TOP;
        for line in &wrapped {
            self.text(LEFT, y, recipient, line);
            y += line_of(recipient);
        }
        self.y = BODY_TOP.max(y + 4.0);

        fn line_of(style: Style) -> f32 {
            style.size * 1.28 * PT
        }
    }

    fn information_block(&mut self, inv: &Invoice) {
        let mut rows: Vec<(&str, String)> = Vec::new();
        let mut add = |label, value: Option<String>| {
            if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
                rows.push((label, v));
            }
        };
        add("Nummer", Some(inv.number.clone()));
        add("Datum", Some(date(inv.issue_date)));
        let delivery = inv.delivery.as_ref();
        add(
            "Leistungsdatum",
            delivery.and_then(|d| d.actual_delivery_date).map(date),
        );
        add(
            "Leistungszeitraum",
            inv.invoicing_period.as_ref().and_then(german::period),
        );
        add("Steuerdatum", inv.tax_point_date.map(date));
        add(
            "Steuerzeitpunkt",
            inv.tax_point_date_code.as_deref().map(|code| match code {
                "3" => "Rechnungsdatum".to_owned(),
                "35" => "Lieferdatum".to_owned(),
                "432" => "Zahlungsdatum".to_owned(),
                other => other.to_owned(),
            }),
        );
        add("Fällig am", inv.due_date.map(date));
        for id in &inv.buyer.identifiers {
            let label = match id.scheme.as_deref() {
                Some("0088") => "Ihre GLN",
                _ => "Kundennummer",
            };
            add(label, Some(id.value.clone()));
        }
        add("Ihre Referenz", inv.buyer_reference.clone());
        add("Ihre USt-IdNr.", inv.buyer.vat_identifier.clone());
        add("Bestellung", inv.purchase_order_reference.clone());
        add("Auftrag", inv.sales_order_reference.clone());
        add("Vertrag", inv.contract_reference.clone());
        add("Projekt", inv.project_reference.clone());
        add("Lieferschein", inv.despatch_advice_reference.clone());
        add("Wareneingang", inv.receiving_advice_reference.clone());
        add("Vergabe / Los", inv.tender_or_lot_reference.clone());
        add(
            "Objekt",
            inv.invoiced_object_identifier
                .as_ref()
                .map(|i| i.value.clone()),
        );
        add("Buchungsreferenz", inv.buyer_accounting_reference.clone());

        let value = style(Weight::Regular, 8.5, 0.0);
        let label_style = Style {
            gray: 0.35,
            ..value
        };
        let mut y = INFO_TOP;
        for (label, text) in rows {
            self.text(INFO_LEFT, y, label_style, label);
            let width = RIGHT - INFO_LEFT - INFO_LABEL;
            for line in self.fonts.wrap(value, &text, width).iter().take(6) {
                self.text(INFO_LEFT + INFO_LABEL, y, value, line);
                y += value.line();
            }
        }
        self.y = self.y.max(y + 5.0);
    }

    fn heading(&mut self, inv: &Invoice) {
        let title = format!("{} {}", self.title(inv), inv.number);
        for line in self.fonts.wrap(TITLE, &title, RIGHT - LEFT) {
            self.text(LEFT, self.y, TITLE, &line);
            self.y += TITLE.line();
        }
        self.y += 1.0;
        for p in &inv.preceding_invoices {
            let on = p
                .issue_date
                .map(|d| format!(" vom {}", date(d)))
                .unwrap_or_default();
            self.paragraph(BODY, &format!("Zu Rechnung {}{on}", p.reference));
        }
        self.y += 3.0;
    }

    fn positions(&mut self, inv: &Invoice) {
        if inv.lines.is_empty() {
            return;
        }
        let table = Table::new(inv, self.fonts);
        self.ensure(TABLE_HEAD + 12.0);
        self.table_head(&table);
        for (i, line) in inv.lines.iter().enumerate() {
            self.position(&table, line, i + 1 == inv.lines.len());
        }
    }

    fn table_head(&mut self, t: &Table) {
        let head = style(Weight::SemiBold, 8.5, 0.0);
        let y = self.y;
        self.text(LEFT, y, head, "Pos.");
        self.text(t.name, y, head, "Bezeichnung");
        self.text_right(t.quantity, y, head, "Menge");
        self.text_right(t.price, y, head, "Einzelpreis");
        self.text_right(t.vat, y, head, "USt.");
        self.text_right(RIGHT, y, head, "Betrag");
        self.rule(LEFT, y + head.line() + 0.8, RIGHT - LEFT, 0.0);
        self.y += TABLE_HEAD;
    }

    fn position(&mut self, t: &Table, line: &InvoiceLine, last: bool) {
        let width = t.name_width;
        let mut cell: Vec<(Style, String)> = Vec::new();
        for l in self.fonts.wrap(BODY, &line.item.name, width) {
            cell.push((BODY, l));
        }
        for detail in line_details(line, &self.currency) {
            for l in self.fonts.wrap(DETAIL, &detail, width) {
                cell.push((DETAIL, l));
            }
        }
        let ids = self.fonts.wrap(BODY, &line.id, t.name - LEFT - 2.0);

        // A row stays in one piece if a page can hold it.
        let height: f32 = cell
            .iter()
            .map(|(s, _)| s.line())
            .sum::<f32>()
            .max(ids.len() as f32 * BODY.line());
        let page = self.bottom - TOP - TABLE_HEAD;
        if height + ROW_GAP <= page || self.y + 3.0 * BODY.line() > self.bottom {
            let needed = height.min(page);
            if self.ensure(needed + ROW_GAP) {
                self.table_head(t);
            }
        }
        let y = self.y;
        self.text_right_fit(t.quantity, y, BODY, t.quantity_width, &line_quantity(line));
        self.text_right_fit(
            t.price,
            y,
            BODY,
            t.price_width,
            &optional(line.price.net_price),
        );
        self.text_right_fit(
            t.vat,
            y,
            BODY,
            t.vat_width,
            &german::vat_short(&line.vat.category_code, line.vat.rate),
        );
        self.text_right_fit(RIGHT, y, BODY, t.amount_width, &optional(line.net_amount));
        let mut ids = ids.into_iter();
        for (style, text) in cell {
            if self.ensure(style.line()) {
                self.table_head(t);
            }
            if let Some(id) = ids.next() {
                self.text(LEFT, self.y, BODY, &id);
            }
            self.text(t.name, self.y, style, &text);
            self.y += style.line();
        }
        for id in ids {
            if self.ensure(BODY.line()) {
                self.table_head(t);
            }
            self.text(LEFT, self.y, BODY, &id);
            self.y += BODY.line();
        }
        self.y += ROW_GAP / 2.0;
        self.rule(LEFT, self.y, RIGHT - LEFT, if last { 0.0 } else { 0.85 });
        self.y += ROW_GAP / 2.0;
    }

    fn totals(&mut self, inv: &Invoice) {
        let t = &inv.totals;
        let currency = inv.currency_code.as_str();
        let mut rows: Vec<(Style, String, String)> = Vec::new();
        let mut row = |style, label: String, value: Decimal| {
            rows.push((style, label, money(value, currency)));
        };
        if let Some(sum) = t.line_net_total
            && !(inv.allowances.is_empty() && inv.charges.is_empty() && sum == t.total_without_vat)
        {
            row(BODY, "Summe der Positionen".into(), sum);
        }
        for a in &inv.allowances {
            row(BODY, allowance(a, "Nachlass", currency), -a.amount);
        }
        for c in &inv.charges {
            row(BODY, allowance(c, "Zuschlag", currency), c.amount);
        }
        row(BODY, "Nettobetrag".into(), t.total_without_vat);
        for v in &inv.vat_breakdown {
            let label = german::vat_category(&v.category_code, v.rate);
            let base = money(v.taxable_amount, currency);
            row(BODY, format!("{label} auf {base}"), v.tax_amount);
        }
        if let Some(vat) = t.vat_total
            && inv.vat_breakdown.len() != 1
        {
            row(BODY, "Umsatzsteuer gesamt".into(), vat);
        }
        let (total, due) = if self.cancellation {
            // Of the invoice it cancels; nobody is asked to pay it.
            ("Stornobetrag", "Davon war noch offen")
        } else {
            ("Gesamtbetrag", "Zahlbetrag")
        };
        row(STRONG, total.into(), t.total_with_vat);
        if let Some(paid) = t.prepaid_amount.filter(|p| !p.is_zero()) {
            row(BODY, "Bereits gezahlt".into(), -paid);
        }
        if let Some(rounding) = t.rounding_amount.filter(|r| !r.is_zero()) {
            row(BODY, "Rundung".into(), rounding);
        }
        if t.amount_due != t.total_with_vat {
            row(
                if self.cancellation { BODY } else { STRONG },
                due.into(),
                t.amount_due,
            );
        }
        if let (Some(vat), Some(code)) = (t.vat_total_in_tax_currency, &inv.tax_currency_code) {
            rows.push((BODY, format!("Umsatzsteuer in {code}"), money(vat, code)));
        }

        let amount_width = rows
            .iter()
            .map(|(_, _, v)| {
                self.fonts.width(
                    Style {
                        tabular: true,
                        ..STRONG
                    },
                    v,
                )
            })
            .fold(26.0, f32::max)
            .min(70.0);
        let left = 92.0;
        let label_width = RIGHT - left - amount_width - 4.0;
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(s, label, value)| (s, self.fonts.wrap(s, &label, label_width), value))
            .collect();
        let height: f32 = rows
            .iter()
            .map(|(s, l, _)| l.len() as f32 * s.line() + 0.8)
            .sum();
        self.y += 2.0;
        if height <= self.bottom - TOP {
            self.ensure(height);
        }
        for (style, label, value) in rows {
            self.ensure(label.len() as f32 * style.line());
            if style == STRONG {
                self.rule(left, self.y, RIGHT - left, 0.0);
                self.y += 0.8;
            }
            // The amount stands beside the last line of its label.
            let last = label.len().saturating_sub(1);
            for (i, text) in label.iter().enumerate() {
                self.text(left, self.y, style, text);
                if i == last {
                    self.text_right_fit(RIGHT, self.y, style, amount_width, &value);
                }
                self.y += style.line();
            }
            self.y += 0.8;
        }

        let mut reasons = Vec::new();
        for v in &inv.vat_breakdown {
            let reason = v
                .exemption_reason
                .as_ref()
                .or(v.exemption_reason_code.as_ref());
            if let Some(r) = reason
                && !reasons.contains(r)
            {
                reasons.push(r.clone());
            }
        }
        if !reasons.is_empty() {
            self.y += 3.0;
            for reason in reasons {
                self.paragraph(BODY, &reason);
            }
        }
    }

    /// What the cancellation means for the customer, as the terms say it,
    /// and the bank details of the invoice only for information.
    fn nothing_to_pay(&mut self, inv: &Invoice) {
        self.y += 5.0;
        self.ensure(LETTERHEAD.line() + 3.0 * BODY.line());
        let terms = inv.payment_terms.as_deref().unwrap_or_default();
        for (i, line) in terms.lines().enumerate() {
            self.paragraph(if i == 0 { LETTERHEAD } else { BODY }, line);
            self.y += 1.0;
        }
        let Some(p) = &inv.payment_instructions else {
            return;
        };
        let mut rows = Vec::new();
        for c in &p.credit_transfers {
            let holder = c.account_name.as_ref().unwrap_or(&inv.seller.name);
            let mut parts: Vec<String> = Vec::new();
            parts.extend(german::payment_means(&p.means_code).map(str::to_owned));
            parts.push(holder.clone());
            parts.push(german::account(&c.account_identifier));
            parts.extend(c.service_provider_identifier.clone());
            rows.push(parts.join(" · "));
        }
        if !rows.is_empty() {
            let reference = p.remittance_information.as_ref();
            rows.extend(reference.map(|r| format!("Referenz der Stornorechnung: {r}")));
        }
        self.section("Bankverbindung · Nur zur Information", &unlabelled(&rows));
    }

    fn payment(&mut self, inv: &Invoice) {
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut add = |label: &str, value: Option<String>| {
            if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
                rows.push((label.to_owned(), v));
            }
        };
        add("Fällig am", inv.due_date.map(date));
        add(
            "Zahlungsbedingungen",
            inv.payment_terms
                .as_deref()
                .map(|t| german::payment_terms(t, &inv.currency_code)),
        );
        if let Some(p) = &inv.payment_instructions {
            let means = german::payment_means(&p.means_code).map(str::to_owned);
            add(
                "Zahlungsart",
                match (means, &p.means_text) {
                    (Some(m), Some(t)) if *t != m => Some(format!("{m} ({t})")),
                    (m, t) => m.or_else(|| t.clone()),
                },
            );
            let payee = inv.payee.as_ref().map_or(&inv.seller.name, |p| &p.name);
            for c in &p.credit_transfers {
                add(
                    "Kontoinhaber",
                    Some(c.account_name.as_ref().unwrap_or(payee).clone()),
                );
                add("IBAN", Some(german::account(&c.account_identifier)));
                add("BIC", c.service_provider_identifier.clone());
            }
            add("Verwendungszweck", p.remittance_information.clone());
            if let Some(d) = &p.direct_debit {
                add("Mandatsreferenz", d.mandate_reference.clone());
                add("Gläubiger-ID", d.creditor_identifier.clone());
                add(
                    "Abbuchung von",
                    d.debited_account.as_deref().map(german::account),
                );
            }
            if let Some(c) = &p.card {
                add("Kartennummer", Some(c.primary_account_number.clone()));
                add("Karteninhaber", c.holder_name.clone());
            }
        }
        self.section("Zahlung", &rows);
    }

    /// The parties besides seller and buyer, notes, and attachments.
    fn further(&mut self, inv: &Invoice, legal: Option<&str>) {
        if let Some(d) = &inv.delivery {
            let mut lines: Vec<String> = d.party_name.iter().cloned().collect();
            if let Some(a) = &d.address {
                lines.extend(address_lines(a, None));
            }
            lines.extend(d.location_identifier.as_ref().map(identifier));
            self.section("Lieferadresse", &unlabelled(&lines));
        }
        if let Some(p) = &inv.payee {
            let mut lines = vec![p.name.clone()];
            lines.extend(p.identifier.as_ref().map(identifier));
            lines.extend(p.legal_registration_identifier.as_ref().map(identifier));
            self.section("Zahlungsempfänger", &unlabelled(&lines));
        }
        if let Some(t) = &inv.tax_representative {
            let mut lines = vec![t.name.clone()];
            lines.extend(address_lines(&t.address, None));
            lines.push(format!("USt-IdNr. {}", t.vat_identifier));
            self.section("Steuervertreter", &unlabelled(&lines));
        }
        let mut notes: Vec<String> = inv.notes.iter().map(|n| n.text.clone()).collect();
        notes.extend(legal.map(str::to_owned));
        self.section("Hinweise", &unlabelled(&notes));
        let documents: Vec<String> = inv
            .additional_documents
            .iter()
            .map(|d| {
                let mut parts = vec![d.reference.clone()];
                parts.extend(d.description.clone());
                parts.extend(d.attachment.as_ref().map(|a| a.filename.clone()));
                parts.extend(d.external_location.clone());
                parts.dedup();
                parts.join(" · ")
            })
            .collect();
        self.section("Anlagen", &unlabelled(&documents));
    }

    /// Footers and continuation headers, once the number of pages is known.
    fn finish(mut self, inv: &Invoice, footer: &Footer) -> Vec<Page> {
        let count = self.pages.len();
        let head = format!(
            "{} {} vom {}",
            self.title(inv),
            inv.number,
            date(inv.issue_date)
        );
        let head_style = style(Weight::Regular, 8.0, 0.35);
        let head = self
            .fonts
            .wrap(head_style, &head, RIGHT - LEFT)
            .into_iter()
            .next()
            .unwrap_or_default();
        let finished = std::mem::take(&mut self.pages);
        for (i, page) in finished.into_iter().enumerate() {
            self.pages.push(page);
            if i > 0 {
                self.text(LEFT, 15.0, head_style, &head);
            }
            self.rule(LEFT, footer.top, RIGHT - LEFT, 0.85);
            for (x, lines) in &footer.columns {
                let mut y = footer.top + 2.0;
                for line in lines {
                    self.text(*x, y, FOOTER, line);
                    y += FOOTER.line();
                }
            }
            let number = format!("Seite {} von {count}", i + 1);
            self.text_right(RIGHT, HEIGHT - FOOTER_BOTTOM, FOOTER, &number);
        }
        self.pages
    }
}

const TABLE_HEAD: f32 = 7.0;
const ROW_GAP: f32 = 3.0;

/// The column positions: right edges, except for the name's left edge.
struct Table {
    name: f32,
    name_width: f32,
    quantity: f32,
    quantity_width: f32,
    price: f32,
    price_width: f32,
    vat: f32,
    vat_width: f32,
    amount_width: f32,
}

impl Table {
    fn new(inv: &Invoice, fonts: &Fonts) -> Table {
        let body = Style {
            tabular: true,
            ..BODY
        };
        let widest = |min: f32, max: f32, text: &dyn Fn(&InvoiceLine) -> String| {
            inv.lines
                .iter()
                .map(|l| fonts.width(body, &text(l)))
                .fold(min, f32::max)
                .min(max)
        };
        let gap = 4.0;
        let id = widest(8.0, 18.0, &|l| l.id.clone());
        let quantity_width = widest(12.0, 34.0, &line_quantity);
        let price_width = widest(18.0, 30.0, &|l| optional(l.price.net_price));
        let vat_width = widest(8.0, 16.0, &|l| {
            german::vat_short(&l.vat.category_code, l.vat.rate)
        });
        let amount_width = widest(16.0, 30.0, &|l| optional(l.net_amount));
        let vat = RIGHT - amount_width - gap;
        let price = vat - vat_width - gap;
        let quantity = price - price_width - gap;
        let name = LEFT + id + 2.5;
        Table {
            name,
            name_width: quantity - quantity_width - gap - name,
            quantity,
            quantity_width,
            price,
            price_width,
            vat,
            vat_width,
            amount_width,
        }
    }
}

const FOOTER_BOTTOM: f32 = 12.0;

/// The seller's details at the foot of every page.
struct Footer {
    top: f32,
    columns: Vec<(f32, Vec<String>)>,
    /// BT-33 if it is too long for the footer.
    moved_legal: Option<String>,
}

impl Footer {
    fn new(inv: &Invoice, fonts: &Fonts) -> Footer {
        let s = &inv.seller;
        let mut first = vec![s.name.clone()];
        first.extend(s.trading_name.clone().filter(|t| *t != s.name));
        if let Some(a) = &s.address {
            first.extend(address_lines(a, None));
        }
        let mut second = Vec::new();
        if let Some(Contact {
            name,
            department,
            telephone,
            email,
        }) = &s.contact
        {
            second.extend(department.clone());
            second.extend(name.clone());
            second.extend(telephone.as_ref().map(|t| format!("Telefon {t}")));
            second.extend(email.clone());
        }
        let mut third = Vec::new();
        third.extend(s.vat_identifier.as_ref().map(|v| format!("USt-IdNr. {v}")));
        third.extend(
            s.tax_registration_identifier
                .as_ref()
                .map(|v| format!("Steuernummer {v}")),
        );
        third.extend(
            s.legal_registration_identifier
                .as_ref()
                .map(|v| format!("Register {}", identifier(v))),
        );
        for id in &s.identifiers {
            third.push(match id.scheme.as_deref() {
                Some("0088") => format!("GLN {}", id.value),
                // Only there for the direct debit, which shows it.
                Some("SEPA") => continue,
                _ => format!("Lieferantennummer {}", id.value),
            });
        }
        let width = 52.0;
        let wrap = |lines: &[String]| -> Vec<String> {
            lines
                .iter()
                .flat_map(|l| fonts.wrap(FOOTER, l, width))
                .filter(|l| !l.is_empty())
                .collect()
        };
        let (first, mut second, third) = (wrap(&first), wrap(&second), wrap(&third));
        let mut moved_legal = None;
        if let Some(legal) = &s.additional_legal_information {
            let lines = wrap(std::slice::from_ref(legal));
            if second.len() + lines.len() <= 8 {
                second.extend(lines);
            } else {
                moved_legal = Some(legal.clone());
            }
        }
        let rows = first.len().max(second.len()).max(third.len());
        Footer {
            top: HEIGHT - FOOTER_BOTTOM - 3.0 - rows as f32 * FOOTER.line(),
            columns: vec![(LEFT, first), (LEFT + 56.5, second), (LEFT + 113.0, third)],
            moved_legal,
        }
    }
}

fn baseline(top: f32, style: Style) -> f32 {
    top + style.size * PT * 1.05
}

fn unlabelled(lines: &[String]) -> Vec<(String, String)> {
    lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| (String::new(), l.clone()))
        .collect()
}

fn identifier(id: &Identifier) -> String {
    match id.scheme.as_deref() {
        Some("0088") => format!("GLN {}", id.value),
        _ => id.value.clone(),
    }
}

fn city(a: &PostalAddress) -> Option<String> {
    let parts: Vec<&str> = [&a.post_code, &a.city]
        .into_iter()
        .filter_map(|p| p.as_deref())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The lines of an address. The country is in capitals as the last line, as
/// DIN 5008 has it; it is left out for an address in `home`'s country, or in
/// Germany if there is no `home`.
fn address_lines(a: &PostalAddress, home: Option<&PostalAddress>) -> Vec<String> {
    let mut lines: Vec<String> = [&a.line1, &a.line2, &a.line3]
        .into_iter()
        .filter_map(Clone::clone)
        .collect();
    lines.extend(city(a));
    lines.extend(a.country_subdivision.clone());
    let home = home.map_or("DE", |h| h.country_code.as_str());
    if a.country_code != home && !a.country_code.is_empty() {
        lines.push(german::country(&a.country_code).to_uppercase());
    }
    lines
}

fn line_quantity(line: &InvoiceLine) -> String {
    line.quantity
        .map_or_else(String::new, |q| quantity(q, &line.unit_code))
}

/// An amount in a table column, empty if the invoice has none.
fn optional(value: Option<Decimal>) -> String {
    value.map_or_else(String::new, |v| number(v, 2))
}

fn quantity(value: Decimal, unit: &str) -> String {
    format!("{} {}", number(value, 0), german::unit(unit))
        .trim_end()
        .to_owned()
}

/// `Nachlass: Treuerabatt (10 % auf 500,00 €)`.
fn allowance(a: &AllowanceCharge, kind: &str, currency: &str) -> String {
    label(
        kind,
        a.reason.as_deref(),
        a.percentage,
        a.base_amount,
        currency,
    )
}

fn label(
    kind: &str,
    reason: Option<&str>,
    rate: Option<Decimal>,
    base: Option<Decimal>,
    currency: &str,
) -> String {
    let mut out = reason.unwrap_or(kind).to_owned();
    let basis = match (rate, base) {
        (Some(r), Some(b)) => Some(format!("{} auf {}", percent(r), money(b, currency))),
        (Some(r), None) => Some(percent(r)),
        (None, Some(b)) => Some(format!("auf {}", money(b, currency))),
        (None, None) => None,
    };
    if let Some(b) = basis {
        out.push_str(&format!(" ({b})"));
    }
    out
}

/// What stands under the name of a position.
fn line_details(line: &InvoiceLine, currency: &str) -> Vec<String> {
    let item = &line.item;
    let mut out = Vec::new();
    out.extend(item.description.clone().filter(|d| *d != item.name));
    let mut ids = Vec::new();
    ids.extend(
        item.sellers_identifier
            .as_ref()
            .map(|i| format!("Art.-Nr. {i}")),
    );
    ids.extend(
        item.buyers_identifier
            .as_ref()
            .map(|i| format!("Ihre Art.-Nr. {i}")),
    );
    ids.extend(
        item.standard_identifier
            .as_ref()
            .map(|i| match i.scheme.as_deref() {
                Some("0160" | "0088") => format!("GTIN {}", i.value),
                _ => format!("Artikelkennung {}", i.value),
            }),
    );
    ids.extend(
        item.classifications
            .iter()
            .map(|c| format!("Warengruppe {}", c.value)),
    );
    ids.extend(
        item.origin_country
            .as_ref()
            .map(|c| format!("Ursprung {}", german::country(c))),
    );
    if !ids.is_empty() {
        out.push(ids.join(" · "));
    }
    if !item.attributes.is_empty() {
        out.push(
            item.attributes
                .iter()
                .map(|a| format!("{}: {}", a.name, a.value))
                .collect::<Vec<_>>()
                .join(" · "),
        );
    }
    out.extend(
        line.period
            .as_ref()
            .and_then(german::period)
            .map(|p| format!("Leistungszeitraum {p}")),
    );
    let mut refs = Vec::new();
    refs.extend(
        line.order_line_reference
            .as_ref()
            .map(|r| format!("Bestellposition {r}")),
    );
    refs.extend(
        line.object_identifier
            .as_ref()
            .map(|r| format!("Objekt {}", r.value)),
    );
    refs.extend(
        line.buyer_accounting_reference
            .as_ref()
            .map(|r| format!("Buchungsreferenz {r}")),
    );
    if !refs.is_empty() {
        out.push(refs.join(" · "));
    }
    let price = &line.price;
    if let Some(base) = price.base_quantity.filter(|b| *b != Decimal::ONE) {
        let unit = price
            .base_quantity_unit_code
            .as_ref()
            .unwrap_or(&line.unit_code);
        out.push(format!("Einzelpreis je {}", quantity(base, unit)));
    }
    if let Some(gross) = price.gross_price.filter(|g| Some(*g) != price.net_price) {
        let less = price
            .discount
            .map(|d| format!(" abzüglich {}", money(d, currency)))
            .unwrap_or_default();
        out.push(format!("Listenpreis {}{less}", money(gross, currency)));
    }
    let mut line_label = |a: &LineAllowanceCharge, kind, amount| {
        out.push(format!(
            "{}: {}",
            label(
                kind,
                a.reason.as_deref(),
                a.percentage,
                a.base_amount,
                currency
            ),
            money(amount, currency)
        ));
    };
    for a in &line.allowances {
        line_label(a, "Nachlass", -a.amount);
    }
    for c in &line.charges {
        line_label(c, "Zuschlag", c.amount);
    }
    out.extend(line.note.clone());
    out
}

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::common::{dec, demo, fixtures, long_demo};
    use super::*;

    fn text(glyphs: &[Glyph]) -> String {
        glyphs.iter().map(|g| g.text.as_str()).collect()
    }

    /// Every piece of text, page by page.
    fn texts(pages: &[Page]) -> Vec<Vec<String>> {
        pages
            .iter()
            .map(|page| {
                page.iter()
                    .filter_map(|op| match op {
                        Op::Text { glyphs, .. } => Some(text(glyphs)),
                        _ => None,
                    })
                    .collect()
            })
            .collect()
    }

    /// The numbers in German notation in a text, read back.
    fn numbers(text: &str) -> impl Iterator<Item = Decimal> + '_ {
        text.split(|c: char| c.is_whitespace() || "():".contains(c))
            .filter_map(|t| {
                t.replace('.', "")
                    .replace('−', "-")
                    .replace(',', ".")
                    .parse()
                    .ok()
            })
            .map(|d: Decimal| d.abs())
    }

    /// The figures a reader checks, taken from the XML that gets embedded.
    fn figures(inv: &Invoice) -> Vec<(&'static str, Decimal)> {
        let inv = einvoice::read(einvoice::write(inv, einvoice::Format::Cii).as_bytes())
            .unwrap()
            .invoice;
        let t = &inv.totals;
        let mut out = vec![
            ("BT-109", t.total_without_vat),
            ("BT-112", t.total_with_vat),
            ("BT-115", t.amount_due),
        ];
        out.extend(t.prepaid_amount.map(|v| ("BT-113", v)));
        for v in &inv.vat_breakdown {
            out.extend([("BT-116", v.taxable_amount), ("BT-117", v.tax_amount)]);
        }
        for a in inv.allowances.iter().chain(&inv.charges) {
            out.push(("BT-92/99", a.amount));
        }
        for l in &inv.lines {
            out.extend(l.quantity.map(|v| ("BT-129", v)));
            out.extend(l.net_amount.map(|v| ("BT-131", v)));
            out.extend(l.price.net_price.map(|v| ("BT-146", v)));
            for a in l.allowances.iter().chain(&l.charges) {
                out.push(("BT-136/141", a.amount));
            }
        }
        out
    }

    #[test]
    fn the_page_shows_the_figures_of_the_xml() {
        let fonts = Fonts::new().unwrap();
        for (name, inv) in fixtures() {
            let shown: BTreeSet<Decimal> = texts(&pages(&inv, &fonts, None, false))
                .iter()
                .flatten()
                .flat_map(|t| numbers(t))
                .collect();
            for (term, value) in figures(&inv) {
                let hidden = term == "BT-113" && value.is_zero();
                assert!(
                    hidden || shown.contains(&value.abs()),
                    "{name}: {term} {value} is not on the page"
                );
            }
        }
    }

    #[test]
    fn the_page_shows_no_amount_of_its_own() {
        let inv = demo();
        let mut known: BTreeSet<Decimal> = figures(&inv).into_iter().map(|f| f.1).collect();
        known.extend([
            inv.totals.vat_total.unwrap(),
            inv.totals.line_net_total.unwrap(),
            dec("1376.78"),
        ]);
        let pages = texts(&pages(&inv, &Fonts::new().unwrap(), None, false));
        let mut amounts = 0;
        for text in pages.iter().flatten().filter(|t| t.contains('€')) {
            for part in text.split_inclusive('€').filter(|p| p.ends_with('€')) {
                let amount = numbers(part).last().unwrap();
                assert!(known.contains(&amount), "{text}");
                amounts += 1;
            }
        }
        assert!(amounts > 8);
    }

    #[test]
    fn a_cancellation_asks_for_no_money() {
        let mut inv = demo();
        inv.type_code = "381".into();
        inv.due_date = None;
        inv.payment_terms = Some("Bitte nicht überweisen.\nHebt die Rechnung 1 auf.".into());
        let fonts = Fonts::new().unwrap();
        let shown = |cancellation| {
            let pages = texts(&pages(&inv, &fonts, None, cancellation));
            pages.concat().join("\n")
        };
        let storno = shown(true);
        for there in [
            "Stornorechnung ",
            "Stornobetrag",
            "\nBitte nicht überweisen.\nHebt die Rechnung 1 auf.\n",
            "Bankverbindung · Nur zur Information",
        ] {
            assert!(storno.contains(there), "{there}: {storno}");
        }
        for asking in [
            "Fällig am",
            "Verwendungszweck",
            "Zahlbetrag",
            "Gesamtbetrag",
        ] {
            assert!(!storno.contains(asking), "{asking}: {storno}");
        }
        // Another credit note may be a part of it, or a refund.
        let other = shown(false);
        assert!(other.contains("Rechnungskorrektur ") && !other.contains("Storno"));
    }

    #[test]
    fn nothing_leaves_the_page() {
        let fonts = Fonts::new().unwrap();
        let mut invoices = fixtures();
        invoices.push(("long".into(), long_demo(100)));
        let mut wide = demo();
        wide.seller.name = "Sehr lange Firmierung ".repeat(20);
        wide.buyer.name = "W".repeat(400);
        wide.number = "9".repeat(300);
        wide.currency_code = "X".repeat(50);
        wide.totals.amount_due = Decimal::MAX;
        wide.lines[0].net_amount = Some(Decimal::MIN);
        wide.lines[0].quantity = Some(Decimal::MAX);
        wide.lines[1].item.description = Some("Ein Absatz ohne Ende. ".repeat(1500));
        wide.lines[2].id = "1.2.3.4.5.".repeat(30);
        invoices.push(("wide".into(), wide));
        for (name, inv) in invoices {
            for page in pages(&inv, &fonts, Some((3000, 10)), false) {
                for op in page {
                    let (x, y, width, what) = match op {
                        Op::Text {
                            x,
                            y,
                            style,
                            glyphs,
                        } => {
                            let what = text(&glyphs);
                            (x, y, fonts.width(style, &what), what)
                        }
                        Op::Rule { x, y, width, .. } => (x, y, width, "rule".into()),
                        Op::Logo { x, y, width, .. } => (x, y, width, "logo".into()),
                    };
                    assert!(
                        x > LEFT - 0.6 && x + width < RIGHT + 0.6 && y > 10.0 && y < HEIGHT - 8.0,
                        "{name}: {what:?} at {x}, {y}, {width} wide"
                    );
                }
            }
        }
    }

    #[test]
    fn long_invoices_repeat_the_table_head_and_count_pages() {
        let pages = texts(&pages(&long_demo(60), &Fonts::new().unwrap(), None, false));
        let count = pages.len();
        assert!(count > 3);
        for (i, page) in pages.iter().enumerate() {
            assert!(page.contains(&format!("Seite {} von {count}", i + 1)));
            assert_eq!(
                page.contains(&"Rechnung 2026-0417 vom 01.12.2026".to_owned()),
                i > 0
            );
            let rows = page.iter().any(|t| t.starts_with("Musterplatte"));
            assert!(!rows || page.contains(&"Bezeichnung".to_owned()));
        }
        for i in 1..=60 {
            let name = format!("Musterplatte Nr. {i}");
            assert_eq!(pages.iter().flatten().filter(|t| **t == name).count(), 1);
        }
    }
}
