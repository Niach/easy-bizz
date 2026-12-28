//! Posting proposals from e-invoices.
//!
//! An incoming invoice (we are the buyer) is booked on the supplier's
//! Kreditor, an outgoing one (we are the seller) on the customer's Debitor,
//! one posting per VAT rate, at the gross amount (DATEV's net-of-nothing
//! style: the automatic account or the BU key splits the tax off):
//!
//! | | Konto | S/H | Gegenkonto | BU |
//! |---|---|---|---|---|
//! | incoming | Kreditor | H | Wareneingang 19 % / rule account | none on AV, else the input key |
//! | outgoing | Debitor | S | Erlöse 19 % | none on AM |
//!
//! A credit note (type code 381) swaps the side. Anything the rules are not
//! sure about returns [`Outcome::NeedsReview`].

use std::collections::BTreeMap;

use einvoice::model::Invoice;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::chart::{Chart, Roles, TaxDirection};
use crate::parties::{Party, PartyRole, PersonalAccounts};
use crate::posting::{DOCUMENT_FIELD_1_MAX, Posting, PostingId, Side, TEXT_MAX};
use crate::rules::{Outcome, PostingRules, Proposal, Review, ReviewReason, SupplierAccount};

/// Which way an invoice goes, seen from the business keeping the books.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// We are the buyer: a supplier's invoice, booked on a Kreditor.
    Incoming,
    /// We are the seller: our invoice, booked on a Debitor.
    Outgoing,
}

/// The name of this rule in [`PostingId::derive`].
const RULE: &str = "invoice";

/// One VAT rate's share of an invoice.
struct RateLine {
    rate: Decimal,
    categories: Vec<String>,
    taxable: Decimal,
    tax: Decimal,
}

/// The EU without Germany.
const EU: [&str; 26] = [
    "AT", "BE", "BG", "CY", "CZ", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE", "IT", "LT",
    "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
];

/// The automatic account for a VAT category without VAT on the invoice: a
/// draft for the review, as the case (goods, services, 7 %) is not certain.
fn special_account(
    roles: &Roles,
    category: &str,
    direction: Direction,
    invoice: &Invoice,
) -> Option<u32> {
    let seller = invoice.seller.address.as_ref();
    let country = seller.map_or("DE", |a| a.country_code.as_str());
    Some(match (category, direction) {
        ("K", Direction::Outgoing) => roles.intra_eu_supply,
        ("G", Direction::Outgoing) => roles.export,
        ("AE", Direction::Outgoing) => roles.reverse_charge_supply,
        ("K", Direction::Incoming) => roles.intra_eu_purchase,
        ("AE", Direction::Incoming) if country == "DE" => roles.reverse_charge_domestic,
        ("AE", Direction::Incoming) if EU.contains(&country) => roles.reverse_charge_eu,
        ("AE", Direction::Incoming) => roles.reverse_charge_abroad,
        _ => return None,
    })
}

/// Proposes the postings for `invoice`, read from the vault document
/// `source_document`. Assigns the party a personal account in `parties` if
/// it has none yet.
pub fn propose(
    chart: &Chart,
    rules: &PostingRules,
    parties: &mut PersonalAccounts,
    invoice: &Invoice,
    direction: Direction,
    source_document: Uuid,
) -> Outcome {
    let mut reasons = Vec::new();

    if invoice.currency_code != "EUR" {
        reasons.push(ReviewReason::ForeignCurrency {
            currency: invoice.currency_code.clone(),
        });
        return review(source_document, reasons, Vec::new(), None);
    }

    let credit_note = match invoice.type_code.as_str() {
        "380" => false,
        "381" => true,
        other => {
            reasons.push(ReviewReason::InvoiceType {
                type_code: other.to_owned(),
            });
            false
        }
    };

    if invoice.vat_breakdown.is_empty() {
        reasons.push(ReviewReason::NoVatBreakdown);
        return review(source_document, reasons, Vec::new(), None);
    }

    // The party and its personal account.
    let (party, role) = match direction {
        Direction::Incoming => (Party::from_seller(&invoice.seller), PartyRole::Kreditor),
        Direction::Outgoing => (Party::from_buyer(&invoice.buyer), PartyRole::Debitor),
    };
    let (personal, new_account) = match parties.assign(role, &party) {
        Ok((number, true)) => (number, parties.lookup(role, &party).cloned()),
        Ok((number, false)) => (number, None),
        Err(_) => {
            reasons.push(ReviewReason::PersonalAccounts);
            return review(source_document, reasons, Vec::new(), None);
        }
    };

    // Supplier rule (incoming only).
    let supplier_rule = match direction {
        Direction::Incoming => {
            let key = party.key();
            match rules.supplier(&key) {
                Some(rule) => Some(rule),
                None => {
                    reasons.push(ReviewReason::UnknownSupplier {
                        supplier: key,
                        name: party.name.clone(),
                    });
                    Some(SupplierAccount::Goods)
                }
            }
        }
        Direction::Outgoing => None,
    };

    // One line per VAT rate.
    let mut by_rate: BTreeMap<Decimal, RateLine> = BTreeMap::new();
    for vb in &invoice.vat_breakdown {
        let rate = vb.rate.unwrap_or(Decimal::ZERO).normalize();
        let category = vb.category_code.as_str();
        match category {
            "S" if !rate.is_zero() => {}
            "Z" | "E" if rate.is_zero() => {
                // Tax-free: only sure when a rule names the account.
                let sure = match direction {
                    Direction::Incoming => {
                        matches!(supplier_rule, Some(SupplierAccount::Account(_)))
                    }
                    Direction::Outgoing => {
                        category == "E" && rules.small_business_revenue.is_some()
                    }
                };
                if !sure {
                    reasons.push(ReviewReason::TaxFree {
                        category: category.to_owned(),
                        reason: vb.exemption_reason.clone(),
                    });
                }
            }
            _ => reasons.push(ReviewReason::VatCategory {
                category: category.to_owned(),
            }),
        }
        let line = by_rate.entry(rate).or_insert_with(|| RateLine {
            rate,
            categories: Vec::new(),
            taxable: Decimal::ZERO,
            tax: Decimal::ZERO,
        });
        line.categories.push(category.to_owned());
        line.taxable += vb.taxable_amount;
        line.tax += vb.tax_amount;
    }

    // Totals.
    let breakdown: Decimal = by_rate.values().map(|l| l.taxable + l.tax).sum();
    let total = invoice.totals.total_with_vat;
    if breakdown != total {
        reasons.push(ReviewReason::Totals { breakdown, total });
    }
    if let Some(prepaid) = invoice.totals.prepaid_amount
        && !prepaid.is_zero()
    {
        reasons.push(ReviewReason::Prepaid { amount: prepaid });
    }

    // Belegfeld 1 and text.
    let mut document_field_1 = invoice.number.clone();
    if document_field_1.chars().count() > DOCUMENT_FIELD_1_MAX {
        reasons.push(ReviewReason::DocumentNumber {
            number: invoice.number.clone(),
        });
        document_field_1 = document_field_1
            .chars()
            .take(DOCUMENT_FIELD_1_MAX)
            .collect();
    }
    let text: String = format!("{} {}", party.name, invoice.number)
        .chars()
        .take(TEXT_MAX)
        .collect();

    let (tax_direction, base_side) = match direction {
        Direction::Incoming => (TaxDirection::Input, Side::Haben),
        Direction::Outgoing => (TaxDirection::Output, Side::Soll),
    };

    let mut postings = Vec::new();
    for (i, line) in by_rate.values().enumerate() {
        let gross = line.taxable + line.tax;
        if gross.is_zero() {
            continue;
        }
        let rounded = gross.round_dp(2);
        if rounded != gross {
            reasons.push(ReviewReason::Precision { amount: gross });
        }
        let special = match line.categories.as_slice() {
            [c] => special_account(&chart.roles, c, direction, invoice),
            _ => None,
        };
        let contra = match (direction, supplier_rule) {
            _ if special.is_some() => special,
            (Direction::Incoming, Some(SupplierAccount::Account(n))) => Some(n),
            (Direction::Incoming, _) => chart.goods_account(line.rate),
            (Direction::Outgoing, _) => rules
                .small_business_revenue
                .filter(|_| line.categories.iter().all(|c| c == "E"))
                .or_else(|| chart.revenue_account(line.rate)),
        };
        let Some(contra) = contra else {
            reasons.push(ReviewReason::VatRate { rate: line.rate });
            continue;
        };
        let bu_key = match chart.bu_key_for(contra, tax_direction, line.rate) {
            Ok(key) => key,
            Err(e) => {
                reasons.push(ReviewReason::Tax(e.to_string()));
                None
            }
        };
        if !line.rate.is_zero() && line.categories.iter().all(|c| c == "S") {
            let computed = (rounded * line.rate / (Decimal::ONE_HUNDRED + line.rate)).round_dp(2);
            if computed != line.tax {
                reasons.push(ReviewReason::TaxRounding {
                    rate: line.rate,
                    invoice: line.tax,
                    computed,
                });
            }
        }
        let mut side = if credit_note {
            base_side.flip()
        } else {
            base_side
        };
        if rounded < Decimal::ZERO {
            side = side.flip();
        }
        let mut amount = rounded.abs();
        amount.rescale(2);
        postings.push(Posting {
            id: PostingId::derive(source_document, RULE, i),
            date: invoice.issue_date,
            amount,
            side,
            account: personal,
            contra_account: contra,
            bu_key,
            document_field_1: document_field_1.clone(),
            text: text.clone(),
            source_document,
            reverses: None,
        });
    }

    if reasons.is_empty() {
        Outcome::Proposal(Proposal {
            source_document,
            postings,
            new_personal_account: new_account,
        })
    } else {
        review(source_document, reasons, postings, new_account)
    }
}

fn review(
    source_document: Uuid,
    reasons: Vec<ReviewReason>,
    draft: Vec<Posting>,
    new_personal_account: Option<crate::parties::PersonalAccount>,
) -> Outcome {
    Outcome::NeedsReview(Review {
        source_document,
        reasons,
        draft,
        new_personal_account,
    })
}
