//! Terms of the ZUGFeRD / Factur-X profile EXTENDED, which EN 16931 does not
//! have. Only CII carries them; the UBL codec maps the logistics charges and
//! leaves the others out.
//!
//! Sub-lines and third-party payments are in [`InvoiceLine::sub_lines`] and
//! [`Invoice::third_party_payments`], as the XRechnung extension has them too.
//!
//! [`InvoiceLine::sub_lines`]: crate::model::InvoiceLine::sub_lines
//! [`Invoice::third_party_payments`]: crate::model::Invoice::third_party_payments

use crate::model::{Date, Decimal, LineAllowanceCharge, Seller};

/// Any party of an invoice: they all have the terms of the seller. Only the
/// seller's name is mandatory; an empty name stands for none.
pub type Party = Seller;

/// EXTENDED terms of the whole invoice.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Extended {
    /// Whether the document is a test.
    pub test: Option<bool>,
    /// The document's name, such as `RECHNUNG`.
    pub document_name: Option<String>,
    /// Parties EN 16931 does not know, each role once.
    pub parties: Vec<(PartyRole, Party)>,
    /// What the deliver-to party (BG-13) has beyond EN 16931: contact,
    /// electronic address, tax and legal registration.
    pub ship_to: Party,
    /// What the payee (BG-10) has beyond EN 16931.
    pub payee: Party,
    /// Date of the sales order (BT-14).
    pub sales_order_date: Option<Date>,
    /// Date of the purchase order (BT-13).
    pub purchase_order_date: Option<Date>,
    /// Date of the contract (BT-12).
    pub contract_date: Option<Date>,
    /// Date of the despatch advice (BT-16).
    pub despatch_advice_date: Option<Date>,
    /// Date of the receiving advice (BT-15).
    pub receiving_advice_date: Option<Date>,
    /// The quotation.
    pub quotation: Option<DocumentReference>,
    /// The delivery note.
    pub delivery_note: Option<DocumentReference>,
    /// Orders of the end customer.
    pub ultimate_customer_orders: Vec<DocumentReference>,
    /// Additional references that are none of BT-17, BT-18 and BG-24.
    pub other_documents: Vec<DocumentReference>,
    /// The rate behind the VAT total in accounting currency (BT-111).
    pub tax_currency_exchange: Option<CurrencyExchange>,
    /// Shipping costs and the like. They count towards the sum of charges
    /// (BT-108). In UBL they are document level charges (BG-21).
    pub logistics_charges: Vec<LogisticsCharge>,
    /// All payment terms, if there are several or with conditions; empty
    /// otherwise. The CII writer writes these instead of BT-9 and BT-20,
    /// which hold their summary: every description, and the last due date.
    pub payment_terms: Vec<PaymentTerms>,
    /// Payments received in advance, which make up the paid amount (BT-113).
    pub advance_payments: Vec<AdvancePayment>,
}

/// EXTENDED terms of an invoice line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LineExtended {
    /// The purchase order itself; the line in it is BT-132.
    pub purchase_order: DocumentReference,
    /// The sales order.
    pub sales_order: Option<DocumentReference>,
    /// The quotation.
    pub quotation: Option<DocumentReference>,
    /// The contract.
    pub contract: Option<DocumentReference>,
    /// Additional references of the agreement, such as the position in a
    /// bill of quantities.
    pub other_documents: Vec<DocumentReference>,
    /// Orders of the end customer.
    pub ultimate_customer_orders: Vec<DocumentReference>,
    /// The allowances and charges behind the item net price, if there are
    /// several or with a reason; empty otherwise. `true` marks a charge. The
    /// CII writer writes these instead of BT-147, which holds their sum.
    pub price_adjustments: Vec<(bool, LineAllowanceCharge)>,
    /// Quantity free of charge.
    pub charge_free_quantity: Option<Quantity>,
    /// Number of packages.
    pub package_quantity: Option<Quantity>,
    /// Quantity in one package.
    pub per_package_quantity: Option<Quantity>,
    /// Where the line was delivered to.
    pub ship_to: Option<Party>,
    /// Where it finally went.
    pub ultimate_ship_to: Option<Party>,
    /// When it was delivered.
    pub delivery_date: Option<Date>,
    /// The despatch advice.
    pub despatch_advice: Option<DocumentReference>,
    /// The receiving advice.
    pub receiving_advice: Option<DocumentReference>,
    /// The delivery note.
    pub delivery_note: Option<DocumentReference>,
    /// Why the line is free of VAT.
    pub exemption_reason: Option<String>,
    /// The same as a code (VATEX).
    pub exemption_reason_code: Option<String>,
    /// Sum of the line's allowances and charges.
    pub allowance_charge_total: Option<Decimal>,
    /// Invoices the line refers to.
    pub preceding_invoices: Vec<DocumentReference>,
    /// The article number of the industry.
    pub industry_identifier: Option<String>,
    /// The model's identifier.
    pub model_identifier: Option<String>,
    /// The model's name.
    pub model_name: Option<String>,
    /// The brand.
    pub brand_name: Option<String>,
    /// Batches.
    pub batches: Vec<String>,
    /// The single pieces, by batch and serial number.
    pub pieces: Vec<Piece>,
    /// Who made it.
    pub manufacturer: Option<Party>,
    /// What a set consists of.
    pub included_products: Vec<IncludedProduct>,
}

/// The role of a party in [`Extended::parties`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartyRole {
    /// Sales agent.
    SalesAgent,
    /// Tax representative of the buyer.
    BuyerTaxRepresentative,
    /// Who uses the product in the end.
    ProductEndUser,
    /// Agent of the buyer.
    BuyerAgent,
    /// Where the goods finally went.
    UltimateShipTo,
    /// Where they came from.
    ShipFrom,
    /// Who issued the invoice, if not the seller.
    Invoicer,
    /// Who gets the invoice, if not the buyer.
    Invoicee,
    /// Who pays, if not the buyer.
    Payer,
}

/// A reference to a document, or to a line of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentReference {
    /// The document's number.
    pub id: Option<String>,
    /// Where to find it.
    pub uri: Option<String>,
    /// The line.
    pub line_id: Option<String>,
    /// Document type code (UNTDID 1001).
    pub type_code: Option<String>,
    /// The document's name.
    pub name: Option<String>,
    /// Kind of reference (UNTDID 1153).
    pub reference_type_code: Option<String>,
    /// Issue date.
    pub date: Option<Date>,
}

/// A quantity with its unit of measure (UN/ECE Rec 20/21).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Quantity {
    /// How many.
    pub value: Decimal,
    /// Of what.
    pub unit_code: Option<String>,
}

/// An exchange rate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CurrencyExchange {
    /// The invoice currency.
    pub source_currency: String,
    /// The accounting currency.
    pub target_currency: String,
    /// Units of the target currency for one of the source currency.
    pub rate: Decimal,
    /// The date of the rate.
    pub date: Option<Date>,
}

/// VAT on a logistics charge or an advance payment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IncludedVat {
    /// The VAT amount.
    pub amount: Option<Decimal>,
    /// VAT category code (UNCL 5305).
    pub category_code: String,
    /// VAT rate.
    pub rate: Option<Decimal>,
    /// Why it is free of VAT.
    pub exemption_reason: Option<String>,
    /// The same as a code (VATEX).
    pub exemption_reason_code: Option<String>,
}

/// A charge for logistics services.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LogisticsCharge {
    /// What for.
    pub description: String,
    /// The net amount.
    pub amount: Decimal,
    /// Its VAT.
    pub vat: Vec<IncludedVat>,
}

/// One of several payment terms.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaymentTerms {
    /// The terms in words.
    pub description: Option<String>,
    /// Until when.
    pub due_date: Option<Date>,
    /// The part of the invoice these terms are for.
    pub partial_amount: Option<Decimal>,
    /// The penalty for paying late.
    pub penalty: Option<PaymentCondition>,
    /// The discount for paying early.
    pub discount: Option<PaymentCondition>,
}

/// A discount or penalty of payment terms.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaymentCondition {
    /// The date the period starts.
    pub base_date: Option<Date>,
    /// The period, such as 10 `DAY`.
    pub period: Option<Quantity>,
    /// The amount the percentage is of.
    pub base_amount: Option<Decimal>,
    /// The percentage.
    pub percentage: Option<Decimal>,
    /// The discount or penalty itself.
    pub amount: Option<Decimal>,
}

/// A payment received in advance.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AdvancePayment {
    /// How much, with VAT.
    pub amount: Decimal,
    /// When.
    pub date: Option<Date>,
    /// The VAT in it.
    pub vat: Vec<IncludedVat>,
    /// The invoice it was paid on.
    pub invoice: Option<DocumentReference>,
}

/// One piece of an item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Piece {
    /// Its batch.
    pub batch: Option<String>,
    /// Its serial number.
    pub serial_number: Option<String>,
}

/// A product that is part of the item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IncludedProduct {
    /// Its name.
    pub name: String,
    /// More about it.
    pub description: Option<String>,
    /// Standard identifiers with their scheme.
    pub standard_identifiers: Vec<crate::model::Identifier>,
    /// The seller's identifier.
    pub sellers_identifier: Option<String>,
    /// The buyer's identifier.
    pub buyers_identifier: Option<String>,
    /// The article number of the industry.
    pub industry_identifier: Option<String>,
    /// How many are in one item.
    pub quantity: Option<Quantity>,
}
