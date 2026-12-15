//! The EN 16931-1 semantic data model.
//!
//! Every field names its business term (BT-n) or business group (BG-n) from
//! EN 16931-1:2017 (+A1:2019). Amounts, prices, quantities and percentages
//! are exact decimals that keep the scale they were written with; dates are
//! calendar dates. Code values (type codes, VAT categories, units, schemes)
//! are kept as written: checking them against code lists is the validator's
//! job, not the model's.
//!
//! The model is lenient where real documents are: terms that EN 16931 makes
//! mandatory but that the ZUGFeRD/Factur-X profiles MINIMUM and BASIC WL do
//! not carry (seller and buyer address, VAT breakdown, lines, BT-106) are
//! `Option` or may be empty, so those documents still read. A missing term is
//! a business-rule finding (BR-n), not a format error.

pub use chrono::NaiveDate as Date;
pub use rust_decimal::Decimal;

use crate::extended::{Extended, LineExtended};

/// An identifier with an optional identification scheme (e.g. BT-29 with
/// BT-29-1, BT-34 with BT-34-1).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Identifier {
    /// The identifier value.
    pub value: String,
    /// The scheme identifier (ISO 6523 ICD, EAS code, UNTDID 1153, …).
    pub scheme: Option<String>,
}

impl Identifier {
    /// An identifier without a scheme.
    pub fn new(value: impl Into<String>) -> Self {
        Identifier {
            value: value.into(),
            scheme: None,
        }
    }

    /// An identifier with a scheme.
    pub fn with_scheme(value: impl Into<String>, scheme: impl Into<String>) -> Self {
        Identifier {
            value: value.into(),
            scheme: Some(scheme.into()),
        }
    }
}

/// An invoice or credit note (EN 16931 "Invoice", the root of the model).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Invoice {
    /// BT-1 Invoice number.
    pub number: String,
    /// BT-2 Invoice issue date.
    pub issue_date: Date,
    /// BT-3 Invoice type code (UNTDID 1001, e.g. `380` invoice, `381` credit
    /// note).
    pub type_code: String,
    /// BT-5 Invoice currency code (ISO 4217).
    pub currency_code: String,
    /// BT-6 VAT accounting currency code (ISO 4217).
    pub tax_currency_code: Option<String>,
    /// BT-7 Value added tax point date.
    pub tax_point_date: Option<Date>,
    /// BT-8 Value added tax point date code, in UNTDID 2005 as UBL writes it:
    /// `3` invoice date, `35` delivery date, `432` date of payment. The CII
    /// codec translates from and to UNTDID 2475 (`5`, `29`, `72`).
    pub tax_point_date_code: Option<String>,
    /// BT-9 Payment due date.
    pub due_date: Option<Date>,
    /// BT-10 Buyer reference (the Leitweg-ID in XRechnung).
    pub buyer_reference: Option<String>,
    /// BT-11 Project reference.
    pub project_reference: Option<String>,
    /// BT-12 Contract reference.
    pub contract_reference: Option<String>,
    /// BT-13 Purchase order reference.
    pub purchase_order_reference: Option<String>,
    /// BT-14 Sales order reference.
    pub sales_order_reference: Option<String>,
    /// BT-15 Receiving advice reference.
    pub receiving_advice_reference: Option<String>,
    /// BT-16 Despatch advice reference.
    pub despatch_advice_reference: Option<String>,
    /// BT-17 Tender or lot reference.
    pub tender_or_lot_reference: Option<String>,
    /// BT-18 Invoiced object identifier, with BT-18-1 scheme identifier.
    pub invoiced_object_identifier: Option<Identifier>,
    /// BT-19 Buyer accounting reference.
    pub buyer_accounting_reference: Option<String>,
    /// BT-20 Payment terms.
    pub payment_terms: Option<String>,
    /// BG-1 Invoice note (0..n).
    pub notes: Vec<Note>,
    /// BG-2 Process control.
    pub process: ProcessControl,
    /// BG-3 Preceding invoice reference (0..n).
    pub preceding_invoices: Vec<PrecedingInvoice>,
    /// BG-4 Seller.
    pub seller: Seller,
    /// BG-7 Buyer.
    pub buyer: Buyer,
    /// BG-10 Payee.
    pub payee: Option<Payee>,
    /// BG-11 Seller tax representative party.
    pub tax_representative: Option<TaxRepresentative>,
    /// BG-13 Delivery information.
    pub delivery: Option<Delivery>,
    /// BG-14 Invoicing period.
    pub invoicing_period: Option<Period>,
    /// BG-16 Payment instructions.
    pub payment_instructions: Option<PaymentInstructions>,
    /// BG-20 Document level allowances (0..n).
    pub allowances: Vec<AllowanceCharge>,
    /// BG-21 Document level charges (0..n).
    pub charges: Vec<AllowanceCharge>,
    /// BG-22 Document totals.
    pub totals: DocumentTotals,
    /// BG-23 VAT breakdown (1..n in EN 16931; empty in MINIMUM/BASIC WL).
    pub vat_breakdown: Vec<VatBreakdown>,
    /// BG-24 Additional supporting documents (0..n).
    pub additional_documents: Vec<SupportingDocument>,
    /// BG-25 Invoice line (1..n in EN 16931; empty in MINIMUM/BASIC WL).
    pub lines: Vec<InvoiceLine>,
    /// BG-DEX-09 Third party payment (0..n, XRechnung extension). Not in
    /// EN 16931.
    pub third_party_payments: Vec<ThirdPartyPayment>,
    /// Terms of ZUGFeRD EXTENDED. Not in EN 16931.
    pub extended: Extended,
}

impl Invoice {
    /// Every invoice line with its depth, each followed by its sub-lines.
    /// Lines of [`Invoice::lines`] have depth 0.
    pub fn all_lines(&self) -> Vec<(usize, &InvoiceLine)> {
        fn walk<'a>(
            lines: &'a [InvoiceLine],
            depth: usize,
            out: &mut Vec<(usize, &'a InvoiceLine)>,
        ) {
            for line in lines {
                out.push((depth, line));
                walk(&line.sub_lines, depth + 1, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.lines, 0, &mut out);
        out
    }

    /// Whether the invoice carries terms outside EN 16931, which only the
    /// XRechnung extension and the ZUGFeRD profile EXTENDED allow.
    pub fn has_extension_terms(&self) -> bool {
        !self.third_party_payments.is_empty()
            || self.extended != Extended::default()
            || self.notes.iter().any(|n| n.content_code.is_some())
            || self
                .vat_breakdown
                .iter()
                .any(|v| v.line_total.is_some() || v.allowance_charge_total.is_some())
            || self.lines.iter().any(|l| {
                !l.sub_lines.is_empty()
                    || l.status_reason_code.is_some()
                    || *l.extended != LineExtended::default()
                    || l.item.classifications.iter().any(|c| c.name.is_some())
            })
    }
}

/// BG-DEX-09 Third party payment: an amount collected for someone else, due
/// on top of the invoice total.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThirdPartyPayment {
    /// BT-DEX-001 Third party payment type. CII has no element for it.
    pub payment_type: Option<String>,
    /// BT-DEX-002 Third party payment amount.
    pub amount: Decimal,
    /// BT-DEX-003 Third party payment description.
    pub description: Option<String>,
}

/// BG-1 Invoice note.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Note {
    /// BT-21 Invoice note subject code (UNTDID 4451).
    pub subject_code: Option<String>,
    /// BT-22 Invoice note.
    pub text: String,
    /// BT-X-5 Coded invoice note (ZUGFeRD EXTENDED); it may stand for the
    /// text.
    pub content_code: Option<String>,
}

/// BG-2 Process control.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessControl {
    /// BT-23 Business process type.
    pub business_process_type: Option<String>,
    /// BT-24 Specification identifier (selects the profile, see
    /// [`crate::Profile`]).
    pub specification_identifier: String,
}

/// BG-3 Preceding invoice reference.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrecedingInvoice {
    /// BT-25 Preceding invoice reference.
    pub reference: String,
    /// BT-26 Preceding invoice issue date.
    pub issue_date: Option<Date>,
}

/// A postal address: BG-5 (seller), BG-8 (buyer), BG-12 (tax
/// representative) or BG-15 (deliver-to). The doc comments give the seller's
/// term first, then buyer / tax representative / deliver-to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PostalAddress {
    /// BT-35 / BT-50 / BT-64 / BT-75 Address line 1.
    pub line1: Option<String>,
    /// BT-36 / BT-51 / BT-65 / BT-76 Address line 2.
    pub line2: Option<String>,
    /// BT-162 / BT-163 / BT-164 / BT-165 Address line 3.
    pub line3: Option<String>,
    /// BT-37 / BT-52 / BT-66 / BT-77 City.
    pub city: Option<String>,
    /// BT-38 / BT-53 / BT-67 / BT-78 Post code.
    pub post_code: Option<String>,
    /// BT-39 / BT-54 / BT-68 / BT-79 Country subdivision.
    pub country_subdivision: Option<String>,
    /// BT-40 / BT-55 / BT-69 / BT-80 Country code (ISO 3166-1 alpha-2).
    pub country_code: String,
}

/// A contact: BG-6 (seller) or BG-9 (buyer).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Contact {
    /// BT-41 / BT-56 Contact point.
    pub name: Option<String>,
    /// BT-41-0 / BT-56-0 Contact department (Factur-X numbering). CII has
    /// `ram:DepartmentName` next to `ram:PersonName`; XRechnung-CII uses
    /// either for the contact point. UBL has no element for it: the UBL
    /// writer uses it as the contact name when BT-41 / BT-56 is absent.
    pub department: Option<String>,
    /// BT-42 / BT-57 Contact telephone number.
    pub telephone: Option<String>,
    /// BT-43 / BT-58 Contact email address.
    pub email: Option<String>,
}

/// BG-4 Seller.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Seller {
    /// BT-27 Seller name.
    pub name: String,
    /// BT-28 Seller trading name.
    pub trading_name: Option<String>,
    /// BT-29 Seller identifier, with BT-29-1 scheme identifier (0..n).
    pub identifiers: Vec<Identifier>,
    /// BT-30 Seller legal registration identifier, with BT-30-1 scheme.
    pub legal_registration_identifier: Option<Identifier>,
    /// BT-31 Seller VAT identifier.
    pub vat_identifier: Option<String>,
    /// BT-32 Seller tax registration identifier.
    pub tax_registration_identifier: Option<String>,
    /// BT-33 Seller additional legal information.
    pub additional_legal_information: Option<String>,
    /// BT-34 Seller electronic address, with BT-34-1 scheme identifier.
    pub electronic_address: Option<Identifier>,
    /// BG-5 Seller postal address (mandatory in EN 16931).
    pub address: Option<PostalAddress>,
    /// BG-6 Seller contact.
    pub contact: Option<Contact>,
}

/// BG-7 Buyer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Buyer {
    /// BT-44 Buyer name.
    pub name: String,
    /// BT-45 Buyer trading name.
    pub trading_name: Option<String>,
    /// BT-46 Buyer identifier, with BT-46-1 scheme identifier. At most one
    /// in EN 16931, but CII documents may carry a `ram:ID` and a
    /// `ram:GlobalID`, so all are kept.
    pub identifiers: Vec<Identifier>,
    /// BT-47 Buyer legal registration identifier, with BT-47-1 scheme.
    pub legal_registration_identifier: Option<Identifier>,
    /// BT-48 Buyer VAT identifier.
    pub vat_identifier: Option<String>,
    /// BT-49 Buyer electronic address, with BT-49-1 scheme identifier.
    pub electronic_address: Option<Identifier>,
    /// BG-8 Buyer postal address (mandatory in EN 16931).
    pub address: Option<PostalAddress>,
    /// BG-9 Buyer contact.
    pub contact: Option<Contact>,
}

/// BG-10 Payee.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Payee {
    /// BT-59 Payee name.
    pub name: String,
    /// BT-60 Payee identifier, with BT-60-1 scheme identifier.
    pub identifier: Option<Identifier>,
    /// BT-61 Payee legal registration identifier, with BT-61-1 scheme.
    pub legal_registration_identifier: Option<Identifier>,
}

/// BG-11 Seller tax representative party.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaxRepresentative {
    /// BT-62 Seller tax representative name.
    pub name: String,
    /// BT-63 Seller tax representative VAT identifier.
    pub vat_identifier: String,
    /// BG-12 Seller tax representative postal address.
    pub address: PostalAddress,
}

/// BG-13 Delivery information.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Delivery {
    /// BT-70 Deliver to party name.
    pub party_name: Option<String>,
    /// BT-71 Deliver to location identifier, with BT-71-1 scheme.
    pub location_identifier: Option<Identifier>,
    /// BT-72 Actual delivery date.
    pub actual_delivery_date: Option<Date>,
    /// BG-15 Deliver to address.
    pub address: Option<PostalAddress>,
}

/// A period: BG-14 (invoicing period) or BG-26 (invoice line period).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Period {
    /// BT-73 / BT-134 Start date.
    pub start: Option<Date>,
    /// BT-74 / BT-135 End date.
    pub end: Option<Date>,
}

/// BG-16 Payment instructions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaymentInstructions {
    /// BT-81 Payment means type code (UNTDID 4461).
    pub means_code: String,
    /// BT-82 Payment means text.
    pub means_text: Option<String>,
    /// BT-83 Remittance information.
    pub remittance_information: Option<String>,
    /// BG-17 Credit transfer (0..n).
    pub credit_transfers: Vec<CreditTransfer>,
    /// BG-18 Payment card information.
    pub card: Option<PaymentCard>,
    /// BG-19 Direct debit.
    pub direct_debit: Option<DirectDebit>,
}

/// BG-17 Credit transfer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreditTransfer {
    /// BT-84 Payment account identifier (IBAN or proprietary).
    pub account_identifier: String,
    /// BT-85 Payment account name.
    pub account_name: Option<String>,
    /// BT-86 Payment service provider identifier (BIC).
    pub service_provider_identifier: Option<String>,
}

/// BG-18 Payment card information.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaymentCard {
    /// BT-87 Payment card primary account number (at most the last digits).
    pub primary_account_number: String,
    /// BT-88 Payment card holder name.
    pub holder_name: Option<String>,
}

/// BG-19 Direct debit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DirectDebit {
    /// BT-89 Mandate reference identifier.
    pub mandate_reference: Option<String>,
    /// BT-90 Bank assigned creditor identifier.
    pub creditor_identifier: Option<String>,
    /// BT-91 Debited account identifier.
    pub debited_account: Option<String>,
}

/// A document level allowance (BG-20) or charge (BG-21). Which one is given
/// by the list it is in ([`Invoice::allowances`] or [`Invoice::charges`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AllowanceCharge {
    /// BT-92 / BT-99 Amount.
    pub amount: Decimal,
    /// BT-93 / BT-100 Base amount.
    pub base_amount: Option<Decimal>,
    /// BT-94 / BT-101 Percentage.
    pub percentage: Option<Decimal>,
    /// BT-95 / BT-102 VAT category code (UNCL 5305).
    pub vat_category_code: String,
    /// BT-96 / BT-103 VAT rate.
    pub vat_rate: Option<Decimal>,
    /// BT-97 / BT-104 Reason.
    pub reason: Option<String>,
    /// BT-98 / BT-105 Reason code (UNTDID 5189 / 7161).
    pub reason_code: Option<String>,
}

/// BG-22 Document totals.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentTotals {
    /// BT-106 Sum of Invoice line net amount (mandatory in EN 16931).
    pub line_net_total: Option<Decimal>,
    /// BT-107 Sum of allowances on document level.
    pub allowance_total: Option<Decimal>,
    /// BT-108 Sum of charges on document level.
    pub charge_total: Option<Decimal>,
    /// BT-109 Invoice total amount without VAT.
    pub total_without_vat: Decimal,
    /// BT-110 Invoice total VAT amount (in the invoice currency, BT-5).
    pub vat_total: Option<Decimal>,
    /// BT-111 Invoice total VAT amount in accounting currency (BT-6).
    pub vat_total_in_tax_currency: Option<Decimal>,
    /// BT-112 Invoice total amount with VAT.
    pub total_with_vat: Decimal,
    /// BT-113 Paid amount.
    pub prepaid_amount: Option<Decimal>,
    /// BT-114 Rounding amount.
    pub rounding_amount: Option<Decimal>,
    /// BT-115 Amount due for payment.
    pub amount_due: Decimal,
}

/// BG-23 VAT breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VatBreakdown {
    /// BT-116 VAT category taxable amount.
    pub taxable_amount: Decimal,
    /// BT-117 VAT category tax amount.
    pub tax_amount: Decimal,
    /// BT-118 VAT category code (UNCL 5305).
    pub category_code: String,
    /// BT-119 VAT category rate.
    pub rate: Option<Decimal>,
    /// BT-120 VAT exemption reason text.
    pub exemption_reason: Option<String>,
    /// BT-121 VAT exemption reason code (VATEX).
    pub exemption_reason_code: Option<String>,
    /// Sum of the line net amounts in the taxable amount (ZUGFeRD EXTENDED).
    pub line_total: Option<Decimal>,
    /// Document level allowances and charges in it (ZUGFeRD EXTENDED).
    pub allowance_charge_total: Option<Decimal>,
}

/// BG-24 Additional supporting document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SupportingDocument {
    /// BT-122 Supporting document reference.
    pub reference: String,
    /// BT-123 Supporting document description.
    pub description: Option<String>,
    /// BT-124 External document location (URL).
    pub external_location: Option<String>,
    /// BT-125 Attached document, with BT-125-1 MIME code and BT-125-2 file
    /// name.
    pub attachment: Option<Attachment>,
}

/// BT-125 Attached document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attachment {
    /// BT-125 Attached document (the decoded bytes).
    pub content: Vec<u8>,
    /// BT-125-1 Attached document MIME code.
    pub mime_code: String,
    /// BT-125-2 Attached document filename.
    pub filename: String,
}

/// BG-25 Invoice line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InvoiceLine {
    /// BT-126 Invoice line identifier.
    pub id: String,
    /// BT-127 Invoice line note.
    pub note: Option<String>,
    /// BT-128 Invoice line object identifier, with BT-128-1 scheme.
    pub object_identifier: Option<Identifier>,
    /// BT-129 Invoiced quantity (mandatory in EN 16931; a line that only
    /// groups sub-lines may lack it).
    pub quantity: Option<Decimal>,
    /// BT-130 Invoiced quantity unit of measure code (UN/ECE Rec 20/21).
    pub unit_code: String,
    /// BT-131 Invoice line net amount (mandatory in EN 16931; a line that
    /// only groups sub-lines may lack it).
    pub net_amount: Option<Decimal>,
    /// BT-132 Referenced purchase order line reference.
    pub order_line_reference: Option<String>,
    /// BT-133 Invoice line Buyer accounting reference.
    pub buyer_accounting_reference: Option<String>,
    /// BG-26 Invoice line period.
    pub period: Option<Period>,
    /// BG-27 Invoice line allowances (0..n).
    pub allowances: Vec<LineAllowanceCharge>,
    /// BG-28 Invoice line charges (0..n).
    pub charges: Vec<LineAllowanceCharge>,
    /// BG-29 Price details.
    pub price: PriceDetails,
    /// BG-30 Line VAT information.
    pub vat: LineVat,
    /// BG-31 Item information.
    pub item: Item,
    /// BG-DEX-01 Sub invoice line (0..n): the lines this one is made up of,
    /// to any depth. XRechnung extension (UBL) and ZUGFeRD EXTENDED
    /// (BT-X-304, the parent line's identifier); not in EN 16931. In the
    /// XRechnung extension the net amount of a line is the sum of its
    /// sub-lines.
    pub sub_lines: Vec<InvoiceLine>,
    /// BT-X-8 Subtype of the invoice line in ZUGFeRD EXTENDED: `DETAIL` (a
    /// regular line), `GROUP` (a subtotal) or `INFORMATION`. Only `DETAIL`
    /// lines count towards the invoice total. UBL has no element for it.
    pub status_reason_code: Option<String>,
    /// Terms of ZUGFeRD EXTENDED. Not in EN 16931.
    pub extended: Box<LineExtended>,
}

/// An invoice line allowance (BG-27) or charge (BG-28).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineAllowanceCharge {
    /// BT-136 / BT-141 Amount.
    pub amount: Decimal,
    /// BT-137 / BT-142 Base amount.
    pub base_amount: Option<Decimal>,
    /// BT-138 / BT-143 Percentage.
    pub percentage: Option<Decimal>,
    /// BT-139 / BT-144 Reason.
    pub reason: Option<String>,
    /// BT-140 / BT-145 Reason code.
    pub reason_code: Option<String>,
}

/// BG-29 Price details.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PriceDetails {
    /// BT-146 Item net price (mandatory in EN 16931; a line that only groups
    /// sub-lines may lack it).
    pub net_price: Option<Decimal>,
    /// BT-147 Item price discount.
    pub discount: Option<Decimal>,
    /// BT-148 Item gross price.
    pub gross_price: Option<Decimal>,
    /// BT-149 Item price base quantity.
    pub base_quantity: Option<Decimal>,
    /// BT-150 Item price base quantity unit of measure code.
    pub base_quantity_unit_code: Option<String>,
}

/// BG-30 Line VAT information.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineVat {
    /// BT-151 Invoiced item VAT category code (UNCL 5305).
    pub category_code: String,
    /// BT-152 Invoiced item VAT rate.
    pub rate: Option<Decimal>,
}

/// BG-31 Item information.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    /// BT-153 Item name.
    pub name: String,
    /// BT-154 Item description.
    pub description: Option<String>,
    /// BT-155 Item Seller's identifier.
    pub sellers_identifier: Option<String>,
    /// BT-156 Item Buyer's identifier.
    pub buyers_identifier: Option<String>,
    /// BT-157 Item standard identifier, with BT-157-1 scheme identifier.
    pub standard_identifier: Option<Identifier>,
    /// BT-158 Item classification identifier (0..n).
    pub classifications: Vec<Classification>,
    /// BT-159 Item country of origin (ISO 3166-1 alpha-2).
    pub origin_country: Option<String>,
    /// BG-32 Item attributes (0..n).
    pub attributes: Vec<ItemAttribute>,
}

/// BT-158 Item classification identifier.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Classification {
    /// BT-158 Item classification identifier.
    pub value: String,
    /// BT-158-1 Scheme identifier (UNTDID 7143).
    pub scheme: Option<String>,
    /// BT-158-2 Scheme version identifier.
    pub scheme_version: Option<String>,
    /// The class in words (ZUGFeRD EXTENDED).
    pub name: Option<String>,
}

/// BG-32 Item attribute.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemAttribute {
    /// BT-160 Item attribute name.
    pub name: String,
    /// BT-161 Item attribute value.
    pub value: String,
}
