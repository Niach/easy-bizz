//! OASIS UBL 2.1 Invoice and CreditNote codec, as used by XRechnung-UBL and
//! Peppol BIS Billing 3.0.
//!
//! The mapping follows EN 16931-3-2 (syntax binding for UBL 2.1). It is a
//! pure model ↔ XML mapping: nothing is checked beyond what the model's
//! types need, and nothing computed but two amounts the schema demands: the
//! price discount (BT-147) of a gross price without one, and the VAT total
//! (BT-110) of a VAT breakdown without one.
//!
//! Of the terms outside EN 16931 it maps those of the XRechnung extension:
//! sub-invoice lines (BG-DEX-01) and third-party payments (BG-DEX-09); a
//! UBL CreditNote has no place for the latter. Others are skipped on read.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::FormatError;
use crate::cii::decode_base64;
use crate::codec::{
    date_iso, non_default, parse_bool, parse_date_iso, parse_decimal, payment_terms,
};
use crate::detect::{Format, format_of};
use crate::model::*;
use crate::xml::{self, Element, Writer};

/// Namespace of the UBL 2.1 `Invoice` root.
pub const INVOICE_NS: &str = "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2";
/// Namespace of the UBL 2.1 `CreditNote` root.
pub const CREDIT_NOTE_NS: &str = "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2";
/// `cac:` common aggregate components.
pub const CAC: &str = "urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2";
/// `cbc:` common basic components.
pub const CBC: &str = "urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2";

/// The UBL document type to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Root {
    /// `Invoice`.
    Invoice,
    /// `CreditNote`.
    CreditNote,
}

impl Root {
    /// The conventional root for an invoice type code (BT-3): `CreditNote`
    /// for the UNTDID 1001 credit note codes Peppol BIS lists for it
    /// (81, 83, 261, 262, 296, 308, 381, 396, 420, 458, 532), `Invoice`
    /// otherwise.
    pub fn for_type_code(type_code: &str) -> Root {
        match type_code.trim() {
            "81" | "83" | "261" | "262" | "296" | "308" | "381" | "396" | "420" | "458" | "532" => {
                Root::CreditNote
            }
            _ => Root::Invoice,
        }
    }
}

/// Reads a UBL Invoice or CreditNote.
pub fn read(xml: &[u8]) -> Result<Invoice, FormatError> {
    read_root(&xml::parse(xml)?)
}

/// BT-24 from a UBL root.
pub(crate) fn specification_identifier(root: &Element) -> Result<String, FormatError> {
    root.req_text("cbc:CustomizationID")
}

/// The UBL note convention for BT-21: `#CODE#text`.
fn split_note(raw: &str) -> Note {
    if let Some(rest) = raw.strip_prefix('#')
        && let Some((code, text)) = rest.split_once('#')
        && (1..=3).contains(&code.len())
        && code.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Note {
            subject_code: Some(code.to_owned()),
            text: text.to_owned(),
            content_code: None,
        };
    }
    Note {
        subject_code: None,
        text: raw.to_owned(),
        content_code: None,
    }
}

pub(crate) fn read_root(root: &Element) -> Result<Invoice, FormatError> {
    let credit_note = match format_of(root)? {
        Format::UblInvoice => false,
        Format::UblCreditNote => true,
        Format::Cii => {
            return Err(FormatError::WrongSyntax {
                expected: "UBL",
                found: "CII",
            });
        }
    };
    let type_path = if credit_note {
        "cbc:CreditNoteTypeCode"
    } else {
        "cbc:InvoiceTypeCode"
    };
    let currency_code = root.req_text("cbc:DocumentCurrencyCode")?;
    let tax_currency_code = root.text_at("cbc:TaxCurrencyCode");
    let period = root.get("cac:InvoicePeriod");
    let order = root.get("cac:OrderReference");
    let sales_order_reference = order.and_then(|o| o.text_at("cbc:SalesOrderID"));
    let purchase_order_reference = order
        .and_then(|o| o.text_at("cbc:ID"))
        // `NA` stands in for the mandatory cbc:ID when only BT-14 is known.
        .filter(|id| !(id == "NA" && sales_order_reference.is_some()));
    let means = root.all("cac:PaymentMeans");

    let mut inv = Invoice {
        number: root.req_text("cbc:ID")?,
        issue_date: req_date(root, "cbc:IssueDate")?,
        type_code: root.req_text(type_path)?,
        currency_code,
        tax_currency_code,
        tax_point_date: opt_date(root, "cbc:TaxPointDate")?,
        tax_point_date_code: period.and_then(|p| p.text_at("cbc:DescriptionCode")),
        due_date: match opt_date(root, "cbc:DueDate")? {
            Some(d) => Some(d),
            None => means
                .iter()
                .find_map(|m| m.get("cbc:PaymentDueDate").map(|_| *m))
                .map(|m| req_date(m, "cbc:PaymentDueDate"))
                .transpose()?,
        },
        buyer_reference: root.text_at("cbc:BuyerReference"),
        project_reference: root.text_at("cac:ProjectReference/cbc:ID"),
        contract_reference: root.text_at("cac:ContractDocumentReference/cbc:ID"),
        purchase_order_reference,
        sales_order_reference,
        receiving_advice_reference: root.text_at("cac:ReceiptDocumentReference/cbc:ID"),
        despatch_advice_reference: root.text_at("cac:DespatchDocumentReference/cbc:ID"),
        tender_or_lot_reference: root.text_at("cac:OriginatorDocumentReference/cbc:ID"),
        buyer_accounting_reference: root.text_at("cbc:AccountingCost"),
        payment_terms: root.text_at("cac:PaymentTerms/cbc:Note"),
        notes: root
            .all("cbc:Note")
            .into_iter()
            .map(|n| split_note(&n.value()))
            .collect(),
        process: ProcessControl {
            business_process_type: root.text_at("cbc:ProfileID"),
            specification_identifier: specification_identifier(root)?,
        },
        invoicing_period: match period {
            Some(p) if p.get("cbc:StartDate").is_some() || p.get("cbc:EndDate").is_some() => {
                Some(read_period(p)?)
            }
            _ => None,
        },
        ..Invoice::default()
    };

    for r in root.all("cac:BillingReference/cac:InvoiceDocumentReference") {
        inv.preceding_invoices.push(PrecedingInvoice {
            reference: r.text_at("cbc:ID").unwrap_or_default(),
            issue_date: opt_date(r, "cbc:IssueDate")?,
        });
    }
    for d in root.all("cac:AdditionalDocumentReference") {
        match d.text_at("cbc:DocumentTypeCode").as_deref() {
            Some("130") => inv.invoiced_object_identifier = d.ident_at("cbc:ID", "schemeID"),
            Some("50") if credit_note => inv.project_reference = d.text_at("cbc:ID"),
            _ => inv.additional_documents.push(supporting_document(d)?),
        }
    }

    let mut creditor_identifier = None;
    let supplier = root.req("cac:AccountingSupplierParty/cac:Party")?;
    inv.seller = seller(supplier, &mut creditor_identifier)?;
    inv.buyer = buyer(root.req("cac:AccountingCustomerParty/cac:Party")?)?;
    if let Some(p) = root.get("cac:PayeeParty") {
        inv.payee = Some(payee(p, &mut creditor_identifier));
    }
    inv.tax_representative = root
        .get("cac:TaxRepresentativeParty")
        .map(|p| TaxRepresentative {
            name: p.text_at("cac:PartyName/cbc:Name").unwrap_or_default(),
            vat_identifier: p
                .text_at("cac:PartyTaxScheme/cbc:CompanyID")
                .unwrap_or_default(),
            address: p.get("cac:PostalAddress").map(address).unwrap_or_default(),
        });
    if let Some(d) = root.get("cac:Delivery") {
        inv.delivery = non_default(Delivery {
            party_name: d.text_at("cac:DeliveryParty/cac:PartyName/cbc:Name"),
            location_identifier: d.ident_at("cac:DeliveryLocation/cbc:ID", "schemeID"),
            actual_delivery_date: opt_date(d, "cbc:ActualDeliveryDate")?,
            address: d.get("cac:DeliveryLocation/cac:Address").map(address),
        });
    }

    let mut transfers = Vec::new();
    for m in &means {
        if let Some(acc) = m.get("cac:PayeeFinancialAccount") {
            transfers.push(CreditTransfer {
                account_identifier: acc.text_at("cbc:ID").unwrap_or_default(),
                account_name: acc.text_at("cbc:Name"),
                service_provider_identifier: acc.text_at("cac:FinancialInstitutionBranch/cbc:ID"),
            });
        }
    }
    let first = |path: &str| means.iter().find_map(|m| m.text_at(path));
    let mandate = means.iter().find_map(|m| m.get("cac:PaymentMandate"));
    inv.payment_instructions = non_default(PaymentInstructions {
        means_code: first("cbc:PaymentMeansCode").unwrap_or_default(),
        means_text: means
            .iter()
            .find_map(|m| m.get("cbc:PaymentMeansCode")?.attr("name"))
            .map(|s| s.trim().to_owned()),
        remittance_information: first("cbc:PaymentID"),
        credit_transfers: transfers,
        card: means
            .iter()
            .find_map(|m| m.get("cac:CardAccount"))
            .map(|c| PaymentCard {
                primary_account_number: c.text_at("cbc:PrimaryAccountNumberID").unwrap_or_default(),
                holder_name: c.text_at("cbc:HolderName"),
            }),
        direct_debit: non_default(DirectDebit {
            mandate_reference: mandate.and_then(|m| m.text_at("cbc:ID")),
            creditor_identifier,
            debited_account: mandate.and_then(|m| m.text_at("cac:PayerFinancialAccount/cbc:ID")),
        }),
    });

    for ac in root.all("cac:AllowanceCharge") {
        let item = AllowanceCharge {
            amount: ac.req_dec("cbc:Amount")?,
            base_amount: ac.dec_at("cbc:BaseAmount")?,
            percentage: ac.dec_at("cbc:MultiplierFactorNumeric")?,
            vat_category_code: ac.text_at("cac:TaxCategory/cbc:ID").unwrap_or_default(),
            vat_rate: ac.dec_at("cac:TaxCategory/cbc:Percent")?,
            reason: ac.text_at("cbc:AllowanceChargeReason"),
            reason_code: ac.text_at("cbc:AllowanceChargeReasonCode"),
        };
        if indicator(ac)? {
            inv.charges.push(item);
        } else {
            inv.allowances.push(item);
        }
    }

    let mut vat_total = None;
    let mut vat_total_tax = None;
    for t in root.all("cac:TaxTotal") {
        if let Some(amount_el) = t.get("cbc:TaxAmount") {
            let amount = parse_decimal(&amount_el.text, &t.path_of("cbc:TaxAmount"))?;
            let currency = amount_el.attr("currencyID").map(str::trim);
            let in_tax_currency = inv.tax_currency_code.is_some()
                && currency == inv.tax_currency_code.as_deref()
                && currency != Some(inv.currency_code.as_str());
            if in_tax_currency {
                vat_total_tax = Some(amount);
            } else {
                vat_total = Some(amount);
            }
        }
        for s in t.all("cac:TaxSubtotal") {
            let cat = s.req("cac:TaxCategory")?;
            inv.vat_breakdown.push(VatBreakdown {
                taxable_amount: s.req_dec("cbc:TaxableAmount")?,
                tax_amount: s.req_dec("cbc:TaxAmount")?,
                category_code: cat.req_text("cbc:ID")?,
                rate: cat.dec_at("cbc:Percent")?,
                exemption_reason: cat.text_at("cbc:TaxExemptionReason"),
                exemption_reason_code: cat.text_at("cbc:TaxExemptionReasonCode"),
                ..VatBreakdown::default()
            });
        }
    }

    let sum = root.req("cac:LegalMonetaryTotal")?;
    inv.totals = DocumentTotals {
        line_net_total: sum.dec_at("cbc:LineExtensionAmount")?,
        allowance_total: sum.dec_at("cbc:AllowanceTotalAmount")?,
        charge_total: sum.dec_at("cbc:ChargeTotalAmount")?,
        total_without_vat: sum.req_dec("cbc:TaxExclusiveAmount")?,
        vat_total,
        vat_total_in_tax_currency: vat_total_tax,
        total_with_vat: sum.req_dec("cbc:TaxInclusiveAmount")?,
        prepaid_amount: sum.dec_at("cbc:PrepaidAmount")?,
        rounding_amount: sum.dec_at("cbc:PayableRoundingAmount")?,
        amount_due: sum.req_dec("cbc:PayableAmount")?,
    };

    for p in root.all("cac:PrepaidPayment") {
        inv.third_party_payments.push(ThirdPartyPayment {
            payment_type: p.text_at("cbc:ID"),
            amount: p.req_dec("cbc:PaidAmount")?,
            description: p.text_at("cbc:InstructionID"),
        });
    }

    let line_path = if credit_note {
        "cac:CreditNoteLine"
    } else {
        "cac:InvoiceLine"
    };
    for l in root.all(line_path) {
        inv.lines.push(read_line(l)?);
    }
    Ok(inv)
}

fn read_line(l: &Element) -> Result<InvoiceLine, FormatError> {
    let quantity = if l.get("cbc:CreditedQuantity").is_some() {
        "cbc:CreditedQuantity"
    } else {
        "cbc:InvoicedQuantity"
    };
    let item = l.req("cac:Item")?;
    // A line that only groups others may lack it.
    let none = Element::default();
    let price = l.get("cac:Price").unwrap_or(&none);
    let base = price.get("cbc:BaseQuantity");
    // BT-147 is a price discount; a price surcharge (indicator `true`) is
    // not an EN 16931 term.
    let price_ac = price
        .all("cac:AllowanceCharge")
        .into_iter()
        .find(|a| a.text_at("cbc:ChargeIndicator").as_deref() == Some("false"));
    let notes = l.all("cbc:Note");
    let mut line = InvoiceLine {
        id: l.req_text("cbc:ID")?,
        note: (!notes.is_empty()).then(|| {
            notes
                .iter()
                .map(|n| n.value())
                .collect::<Vec<_>>()
                .join("\n")
        }),
        object_identifier: l
            .all("cac:DocumentReference")
            .into_iter()
            .find(|d| d.text_at("cbc:DocumentTypeCode").as_deref() == Some("130"))
            .and_then(|d| d.ident_at("cbc:ID", "schemeID")),
        quantity: l.dec_at(quantity)?,
        unit_code: l.attr_at(quantity, "unitCode"),
        net_amount: l.dec_at("cbc:LineExtensionAmount")?,
        order_line_reference: l.text_at("cac:OrderLineReference/cbc:LineID"),
        buyer_accounting_reference: l.text_at("cbc:AccountingCost"),
        period: l.get("cac:InvoicePeriod").map(read_period).transpose()?,
        price: PriceDetails {
            net_price: price.dec_at("cbc:PriceAmount")?,
            discount: match price_ac {
                Some(a) => a.dec_at("cbc:Amount")?,
                None => None,
            },
            gross_price: match price_ac {
                Some(a) => a.dec_at("cbc:BaseAmount")?,
                None => None,
            },
            base_quantity: base
                .map(|b| parse_decimal(&b.text, &price.path_of("cbc:BaseQuantity")))
                .transpose()?,
            base_quantity_unit_code: base
                .and_then(|b| b.attr("unitCode"))
                .map(|u| u.trim().to_owned()),
        },
        vat: LineVat {
            category_code: item
                .text_at("cac:ClassifiedTaxCategory/cbc:ID")
                .unwrap_or_default(),
            rate: item.dec_at("cac:ClassifiedTaxCategory/cbc:Percent")?,
        },
        item: Item {
            name: item.req_text("cbc:Name")?,
            description: item.text_at("cbc:Description"),
            sellers_identifier: item.text_at("cac:SellersItemIdentification/cbc:ID"),
            buyers_identifier: item.text_at("cac:BuyersItemIdentification/cbc:ID"),
            standard_identifier: item.ident_at("cac:StandardItemIdentification/cbc:ID", "schemeID"),
            classifications: item
                .all("cac:CommodityClassification/cbc:ItemClassificationCode")
                .into_iter()
                .map(|c| Classification {
                    value: c.value(),
                    scheme: c.attr("listID").map(|s| s.trim().to_owned()),
                    scheme_version: c.attr("listVersionID").map(|s| s.trim().to_owned()),
                    name: None,
                })
                .collect(),
            origin_country: item.text_at("cac:OriginCountry/cbc:IdentificationCode"),
            attributes: item
                .all("cac:AdditionalItemProperty")
                .into_iter()
                .map(|p| ItemAttribute {
                    name: p.text_at("cbc:Name").unwrap_or_default(),
                    value: p.text_at("cbc:Value").unwrap_or_default(),
                })
                .collect(),
        },
        ..InvoiceLine::default()
    };
    for ac in l.all("cac:AllowanceCharge") {
        let item = LineAllowanceCharge {
            amount: ac.req_dec("cbc:Amount")?,
            base_amount: ac.dec_at("cbc:BaseAmount")?,
            percentage: ac.dec_at("cbc:MultiplierFactorNumeric")?,
            reason: ac.text_at("cbc:AllowanceChargeReason"),
            reason_code: ac.text_at("cbc:AllowanceChargeReasonCode"),
        };
        if indicator(ac)? {
            line.charges.push(item);
        } else {
            line.allowances.push(item);
        }
    }
    for path in ["cac:SubInvoiceLine", "cac:SubCreditNoteLine"] {
        for sub in l.all(path) {
            line.sub_lines.push(read_line(sub)?);
        }
    }
    Ok(line)
}

fn indicator(ac: &Element) -> Result<bool, FormatError> {
    let el = ac.req("cbc:ChargeIndicator")?;
    parse_bool(&el.text, &ac.path_of("cbc:ChargeIndicator"))
}

fn supporting_document(d: &Element) -> Result<SupportingDocument, FormatError> {
    let attachment = match d.get("cac:Attachment/cbc:EmbeddedDocumentBinaryObject") {
        Some(a) => Some(Attachment {
            content: decode_base64(
                &a.text,
                &d.path_of("cac:Attachment/cbc:EmbeddedDocumentBinaryObject"),
            )?,
            mime_code: a.attr("mimeCode").unwrap_or_default().trim().to_owned(),
            filename: a.attr("filename").unwrap_or_default().trim().to_owned(),
        }),
        None => None,
    };
    Ok(SupportingDocument {
        reference: d.text_at("cbc:ID").unwrap_or_default(),
        description: d.text_at("cbc:DocumentDescription"),
        external_location: d.text_at("cac:Attachment/cac:ExternalReference/cbc:URI"),
        attachment,
    })
}

/// Party identifiers, with `schemeID="SEPA"` split off as BT-90.
fn party_identifiers(p: &Element, creditor: &mut Option<String>) -> Vec<Identifier> {
    let mut ids = Vec::new();
    for e in p.all("cac:PartyIdentification/cbc:ID") {
        let id = e.ident("schemeID");
        if id.scheme.as_deref() == Some("SEPA") {
            if creditor.is_none() {
                *creditor = Some(id.value);
            }
        } else {
            ids.push(id);
        }
    }
    ids
}

fn tax_scheme_id(p: &Element, vat: bool) -> Option<String> {
    p.all("cac:PartyTaxScheme")
        .into_iter()
        .find(|s| (s.text_at("cac:TaxScheme/cbc:ID").as_deref() == Some("VAT")) == vat)
        .and_then(|s| s.text_at("cbc:CompanyID"))
}

fn seller(p: &Element, creditor: &mut Option<String>) -> Result<Seller, FormatError> {
    Ok(Seller {
        name: p.req_text("cac:PartyLegalEntity/cbc:RegistrationName")?,
        trading_name: p.text_at("cac:PartyName/cbc:Name"),
        identifiers: party_identifiers(p, creditor),
        legal_registration_identifier: p.ident_at("cac:PartyLegalEntity/cbc:CompanyID", "schemeID"),
        vat_identifier: tax_scheme_id(p, true),
        tax_registration_identifier: tax_scheme_id(p, false),
        additional_legal_information: p.text_at("cac:PartyLegalEntity/cbc:CompanyLegalForm"),
        electronic_address: p.ident_at("cbc:EndpointID", "schemeID"),
        address: p.get("cac:PostalAddress").map(address),
        contact: p.get("cac:Contact").map(contact),
    })
}

fn buyer(p: &Element) -> Result<Buyer, FormatError> {
    Ok(Buyer {
        name: p.req_text("cac:PartyLegalEntity/cbc:RegistrationName")?,
        trading_name: p.text_at("cac:PartyName/cbc:Name"),
        identifiers: p
            .all("cac:PartyIdentification/cbc:ID")
            .into_iter()
            .map(|e| e.ident("schemeID"))
            .collect(),
        legal_registration_identifier: p.ident_at("cac:PartyLegalEntity/cbc:CompanyID", "schemeID"),
        vat_identifier: tax_scheme_id(p, true),
        electronic_address: p.ident_at("cbc:EndpointID", "schemeID"),
        address: p.get("cac:PostalAddress").map(address),
        contact: p.get("cac:Contact").map(contact),
    })
}

fn payee(p: &Element, creditor: &mut Option<String>) -> Payee {
    // The payee's SEPA identifier takes precedence over the seller's.
    let mut own = None;
    let ids = party_identifiers(p, &mut own);
    if own.is_some() {
        *creditor = own;
    }
    Payee {
        name: p.text_at("cac:PartyName/cbc:Name").unwrap_or_default(),
        identifier: ids.into_iter().next(),
        legal_registration_identifier: p.ident_at("cac:PartyLegalEntity/cbc:CompanyID", "schemeID"),
    }
}

fn address(a: &Element) -> PostalAddress {
    PostalAddress {
        line1: a.text_at("cbc:StreetName"),
        line2: a.text_at("cbc:AdditionalStreetName"),
        line3: a.text_at("cac:AddressLine/cbc:Line"),
        city: a.text_at("cbc:CityName"),
        post_code: a.text_at("cbc:PostalZone"),
        country_subdivision: a.text_at("cbc:CountrySubentity"),
        country_code: a
            .text_at("cac:Country/cbc:IdentificationCode")
            .unwrap_or_default(),
    }
}

fn contact(c: &Element) -> Contact {
    Contact {
        name: c.text_at("cbc:Name"),
        department: None,
        telephone: c.text_at("cbc:Telephone"),
        email: c.text_at("cbc:ElectronicMail"),
    }
}

fn read_period(p: &Element) -> Result<Period, FormatError> {
    Ok(Period {
        start: opt_date(p, "cbc:StartDate")?,
        end: opt_date(p, "cbc:EndDate")?,
    })
}

fn opt_date(el: &Element, path: &str) -> Result<Option<Date>, FormatError> {
    el.get(path)
        .map(|d| parse_date_iso(&d.text, &el.path_of(path)))
        .transpose()
}

fn req_date(el: &Element, path: &str) -> Result<Date, FormatError> {
    opt_date(el, path)?.ok_or_else(|| el.missing(path))
}

// ---------------------------------------------------------------------------
// Writing

/// Writes an invoice as a UBL 2.1 `Invoice` or `CreditNote`. Elements appear
/// in schema order; terms that are `None` are left out.
pub fn write(inv: &Invoice, root: Root) -> String {
    let mut w = UblWriter {
        w: Writer::new(),
        currency: &inv.currency_code,
    };
    w.write(inv, root);
    w.w.finish()
}

struct UblWriter<'a> {
    w: Writer,
    currency: &'a str,
}

impl UblWriter<'_> {
    fn amount(&mut self, name: &str, v: &Decimal) {
        self.w
            .leaf(name, &[("currencyID", self.currency)], &v.to_string());
    }

    fn opt_amount(&mut self, name: &str, v: Option<&Decimal>) {
        if let Some(v) = v {
            self.amount(name, v);
        }
    }

    fn opt(&mut self, name: &str, v: Option<&str>) {
        self.w.opt(name, v);
    }

    fn leaf(&mut self, name: &str, v: &str) {
        self.w.leaf(name, &[], v);
    }

    fn start(&mut self, name: &str) {
        self.w.start(name, &[]);
    }

    fn end(&mut self) {
        self.w.end();
    }

    fn date(&mut self, name: &str, d: Option<Date>) {
        if let Some(d) = d {
            self.leaf(name, &date_iso(d));
        }
    }

    fn ident(&mut self, name: &str, id: &Identifier) {
        match &id.scheme {
            Some(s) => self.w.leaf(name, &[("schemeID", s)], &id.value),
            None => self.leaf(name, &id.value),
        }
    }

    /// `<outer><cbc:ID>…</cbc:ID></outer>` when the value is present.
    fn id_ref(&mut self, outer: &str, id: Option<&str>) {
        if let Some(id) = id {
            self.start(outer);
            self.leaf("cbc:ID", id);
            self.end();
        }
    }

    fn write(&mut self, inv: &Invoice, root: Root) {
        let credit_note = root == Root::CreditNote;
        let (root_name, root_ns) = if credit_note {
            ("CreditNote", CREDIT_NOTE_NS)
        } else {
            ("Invoice", INVOICE_NS)
        };
        self.w.start(
            root_name,
            &[("xmlns", root_ns), ("xmlns:cac", CAC), ("xmlns:cbc", CBC)],
        );
        self.leaf("cbc:CustomizationID", &inv.process.specification_identifier);
        self.opt(
            "cbc:ProfileID",
            inv.process.business_process_type.as_deref(),
        );
        self.leaf("cbc:ID", &inv.number);
        self.date("cbc:IssueDate", Some(inv.issue_date));
        if credit_note {
            self.date("cbc:TaxPointDate", inv.tax_point_date);
            self.leaf("cbc:CreditNoteTypeCode", &inv.type_code);
        } else {
            self.date("cbc:DueDate", inv.due_date);
            self.leaf("cbc:InvoiceTypeCode", &inv.type_code);
        }
        for n in &inv.notes {
            let text = match &n.subject_code {
                Some(code) => format!("#{code}#{}", n.text),
                None => n.text.clone(),
            };
            self.leaf("cbc:Note", &text);
        }
        if !credit_note {
            self.date("cbc:TaxPointDate", inv.tax_point_date);
        }
        self.leaf("cbc:DocumentCurrencyCode", &inv.currency_code);
        self.opt("cbc:TaxCurrencyCode", inv.tax_currency_code.as_deref());
        self.opt(
            "cbc:AccountingCost",
            inv.buyer_accounting_reference.as_deref(),
        );
        self.opt("cbc:BuyerReference", inv.buyer_reference.as_deref());
        if inv.invoicing_period.is_some() || inv.tax_point_date_code.is_some() {
            let p = inv.invoicing_period.clone().unwrap_or_default();
            self.start("cac:InvoicePeriod");
            self.date("cbc:StartDate", p.start);
            self.date("cbc:EndDate", p.end);
            self.opt("cbc:DescriptionCode", inv.tax_point_date_code.as_deref());
            self.end();
        }
        if inv.purchase_order_reference.is_some() || inv.sales_order_reference.is_some() {
            self.start("cac:OrderReference");
            self.leaf(
                "cbc:ID",
                inv.purchase_order_reference.as_deref().unwrap_or("NA"),
            );
            self.opt("cbc:SalesOrderID", inv.sales_order_reference.as_deref());
            self.end();
        }
        for p in &inv.preceding_invoices {
            self.start("cac:BillingReference");
            self.start("cac:InvoiceDocumentReference");
            self.leaf("cbc:ID", &p.reference);
            self.date("cbc:IssueDate", p.issue_date);
            self.end();
            self.end();
        }
        self.id_ref(
            "cac:DespatchDocumentReference",
            inv.despatch_advice_reference.as_deref(),
        );
        self.id_ref(
            "cac:ReceiptDocumentReference",
            inv.receiving_advice_reference.as_deref(),
        );
        if credit_note {
            self.id_ref(
                "cac:ContractDocumentReference",
                inv.contract_reference.as_deref(),
            );
            self.additional_documents(inv, true);
            self.id_ref(
                "cac:OriginatorDocumentReference",
                inv.tender_or_lot_reference.as_deref(),
            );
        } else {
            self.id_ref(
                "cac:OriginatorDocumentReference",
                inv.tender_or_lot_reference.as_deref(),
            );
            self.id_ref(
                "cac:ContractDocumentReference",
                inv.contract_reference.as_deref(),
            );
            self.additional_documents(inv, false);
            self.id_ref("cac:ProjectReference", inv.project_reference.as_deref());
        }

        let pi = inv.payment_instructions.as_ref();
        let creditor = pi
            .and_then(|p| p.direct_debit.as_ref())
            .and_then(|d| d.creditor_identifier.as_deref());
        // BT-90 may sit on the seller or the payee; the writer always uses
        // the seller.
        self.seller(&inv.seller, creditor);
        self.buyer(&inv.buyer);
        if let Some(p) = &inv.payee {
            self.start("cac:PayeeParty");
            if let Some(id) = &p.identifier {
                self.start("cac:PartyIdentification");
                self.ident("cbc:ID", id);
                self.end();
            }
            self.start("cac:PartyName");
            self.leaf("cbc:Name", &p.name);
            self.end();
            if let Some(id) = &p.legal_registration_identifier {
                self.start("cac:PartyLegalEntity");
                self.ident("cbc:CompanyID", id);
                self.end();
            }
            self.end();
        }
        if let Some(t) = &inv.tax_representative {
            self.start("cac:TaxRepresentativeParty");
            self.start("cac:PartyName");
            self.leaf("cbc:Name", &t.name);
            self.end();
            self.address("cac:PostalAddress", &t.address);
            self.tax_scheme(&t.vat_identifier, "VAT");
            self.end();
        }
        if let Some(d) = &inv.delivery {
            self.start("cac:Delivery");
            self.date("cbc:ActualDeliveryDate", d.actual_delivery_date);
            if d.location_identifier.is_some() || d.address.is_some() {
                self.start("cac:DeliveryLocation");
                if let Some(id) = &d.location_identifier {
                    self.ident("cbc:ID", id);
                }
                if let Some(a) = &d.address {
                    self.address("cac:Address", a);
                }
                self.end();
            }
            if let Some(n) = &d.party_name {
                self.start("cac:DeliveryParty");
                self.start("cac:PartyName");
                self.leaf("cbc:Name", n);
                self.end();
                self.end();
            }
            self.end();
        }
        if let Some(p) = pi {
            self.payment_means(p, if credit_note { inv.due_date } else { None });
        }
        if let Some(t) = &inv.payment_terms {
            self.start("cac:PaymentTerms");
            self.leaf("cbc:Note", &payment_terms(t));
            self.end();
        }
        if !credit_note {
            for p in &inv.third_party_payments {
                self.start("cac:PrepaidPayment");
                self.opt("cbc:ID", p.payment_type.as_deref());
                self.amount("cbc:PaidAmount", &p.amount);
                self.opt("cbc:InstructionID", p.description.as_deref());
                self.end();
            }
        }
        let logistics: Vec<_> = inv
            .extended
            .logistics_charges
            .iter()
            .map(|c| {
                let vat = c.vat.first();
                AllowanceCharge {
                    amount: c.amount,
                    vat_category_code: vat.map(|v| v.category_code.clone()).unwrap_or_default(),
                    vat_rate: vat.and_then(|v| v.rate),
                    reason: Some(c.description.clone()),
                    ..AllowanceCharge::default()
                }
            })
            .collect();
        for (ac, charge) in inv
            .allowances
            .iter()
            .map(|a| (a, false))
            .chain(inv.charges.iter().chain(&logistics).map(|c| (c, true)))
        {
            self.start("cac:AllowanceCharge");
            self.leaf("cbc:ChargeIndicator", if charge { "true" } else { "false" });
            self.opt("cbc:AllowanceChargeReasonCode", ac.reason_code.as_deref());
            self.opt("cbc:AllowanceChargeReason", ac.reason.as_deref());
            self.opt(
                "cbc:MultiplierFactorNumeric",
                ac.percentage.map(|p| p.to_string()).as_deref(),
            );
            self.amount("cbc:Amount", &ac.amount);
            self.opt_amount("cbc:BaseAmount", ac.base_amount.as_ref());
            self.tax_category(&ac.vat_category_code, ac.vat_rate.as_ref(), None, None);
            self.end();
        }

        let t = &inv.totals;
        if t.vat_total.is_some() || !inv.vat_breakdown.is_empty() {
            self.start("cac:TaxTotal");
            // Mandatory in a TaxTotal. BT-110 is the sum of the VAT
            // breakdown (BR-CO-14).
            let total = t
                .vat_total
                .unwrap_or_else(|| inv.vat_breakdown.iter().map(|v| v.tax_amount).sum());
            self.amount("cbc:TaxAmount", &total);
            for v in &inv.vat_breakdown {
                self.start("cac:TaxSubtotal");
                self.amount("cbc:TaxableAmount", &v.taxable_amount);
                self.amount("cbc:TaxAmount", &v.tax_amount);
                self.tax_category(
                    &v.category_code,
                    v.rate.as_ref(),
                    v.exemption_reason_code.as_deref(),
                    v.exemption_reason.as_deref(),
                );
                self.end();
            }
            self.end();
        }
        if let Some(v) = t.vat_total_in_tax_currency {
            let currency = inv.tax_currency_code.as_deref().unwrap_or_default();
            self.start("cac:TaxTotal");
            self.w
                .leaf("cbc:TaxAmount", &[("currencyID", currency)], &v.to_string());
            self.end();
        }

        self.start("cac:LegalMonetaryTotal");
        self.opt_amount("cbc:LineExtensionAmount", t.line_net_total.as_ref());
        self.amount("cbc:TaxExclusiveAmount", &t.total_without_vat);
        self.amount("cbc:TaxInclusiveAmount", &t.total_with_vat);
        self.opt_amount("cbc:AllowanceTotalAmount", t.allowance_total.as_ref());
        self.opt_amount("cbc:ChargeTotalAmount", t.charge_total.as_ref());
        self.opt_amount("cbc:PrepaidAmount", t.prepaid_amount.as_ref());
        self.opt_amount("cbc:PayableRoundingAmount", t.rounding_amount.as_ref());
        self.amount("cbc:PayableAmount", &t.amount_due);
        self.end();

        for l in &inv.lines {
            let name = if credit_note {
                "cac:CreditNoteLine"
            } else {
                "cac:InvoiceLine"
            };
            self.line(name, l, credit_note);
        }
        self.end();
    }

    fn additional_documents(&mut self, inv: &Invoice, credit_note: bool) {
        if let Some(id) = &inv.invoiced_object_identifier {
            self.start("cac:AdditionalDocumentReference");
            self.ident("cbc:ID", id);
            self.leaf("cbc:DocumentTypeCode", "130");
            self.end();
        }
        if credit_note && let Some(p) = &inv.project_reference {
            self.start("cac:AdditionalDocumentReference");
            self.leaf("cbc:ID", p);
            self.leaf("cbc:DocumentTypeCode", "50");
            self.end();
        }
        for d in &inv.additional_documents {
            self.start("cac:AdditionalDocumentReference");
            self.leaf("cbc:ID", &d.reference);
            self.opt("cbc:DocumentDescription", d.description.as_deref());
            if d.attachment.is_some() || d.external_location.is_some() {
                self.start("cac:Attachment");
                if let Some(a) = &d.attachment {
                    self.w.leaf(
                        "cbc:EmbeddedDocumentBinaryObject",
                        &[("mimeCode", &a.mime_code), ("filename", &a.filename)],
                        &BASE64.encode(&a.content),
                    );
                }
                if let Some(u) = &d.external_location {
                    self.start("cac:ExternalReference");
                    self.leaf("cbc:URI", u);
                    self.end();
                }
                self.end();
            }
            self.end();
        }
    }

    fn sepa(&mut self, creditor: &str) {
        self.start("cac:PartyIdentification");
        self.w.leaf("cbc:ID", &[("schemeID", "SEPA")], creditor);
        self.end();
    }

    fn seller(&mut self, s: &Seller, creditor: Option<&str>) {
        self.start("cac:AccountingSupplierParty");
        self.start("cac:Party");
        if let Some(e) = &s.electronic_address {
            self.ident("cbc:EndpointID", e);
        }
        for id in &s.identifiers {
            self.start("cac:PartyIdentification");
            self.ident("cbc:ID", id);
            self.end();
        }
        if let Some(c) = creditor {
            self.sepa(c);
        }
        if let Some(n) = &s.trading_name {
            self.start("cac:PartyName");
            self.leaf("cbc:Name", n);
            self.end();
        }
        if let Some(a) = &s.address {
            self.address("cac:PostalAddress", a);
        }
        if let Some(v) = &s.vat_identifier {
            self.tax_scheme(v, "VAT");
        }
        if let Some(v) = &s.tax_registration_identifier {
            // Any tax scheme other than VAT marks BT-32; `FC` is the
            // conventional one.
            self.tax_scheme(v, "FC");
        }
        self.start("cac:PartyLegalEntity");
        self.leaf("cbc:RegistrationName", &s.name);
        if let Some(id) = &s.legal_registration_identifier {
            self.ident("cbc:CompanyID", id);
        }
        self.opt(
            "cbc:CompanyLegalForm",
            s.additional_legal_information.as_deref(),
        );
        self.end();
        if let Some(c) = &s.contact {
            self.contact(c);
        }
        self.end();
        self.end();
    }

    fn buyer(&mut self, b: &Buyer) {
        self.start("cac:AccountingCustomerParty");
        self.start("cac:Party");
        if let Some(e) = &b.electronic_address {
            self.ident("cbc:EndpointID", e);
        }
        for id in &b.identifiers {
            self.start("cac:PartyIdentification");
            self.ident("cbc:ID", id);
            self.end();
        }
        if let Some(n) = &b.trading_name {
            self.start("cac:PartyName");
            self.leaf("cbc:Name", n);
            self.end();
        }
        if let Some(a) = &b.address {
            self.address("cac:PostalAddress", a);
        }
        if let Some(v) = &b.vat_identifier {
            self.tax_scheme(v, "VAT");
        }
        self.start("cac:PartyLegalEntity");
        self.leaf("cbc:RegistrationName", &b.name);
        if let Some(id) = &b.legal_registration_identifier {
            self.ident("cbc:CompanyID", id);
        }
        self.end();
        if let Some(c) = &b.contact {
            self.contact(c);
        }
        self.end();
        self.end();
    }

    fn tax_scheme(&mut self, company_id: &str, scheme: &str) {
        self.start("cac:PartyTaxScheme");
        self.leaf("cbc:CompanyID", company_id);
        self.start("cac:TaxScheme");
        self.leaf("cbc:ID", scheme);
        self.end();
        self.end();
    }

    fn address(&mut self, name: &str, a: &PostalAddress) {
        self.start(name);
        self.opt("cbc:StreetName", a.line1.as_deref());
        self.opt("cbc:AdditionalStreetName", a.line2.as_deref());
        self.opt("cbc:CityName", a.city.as_deref());
        self.opt("cbc:PostalZone", a.post_code.as_deref());
        self.opt("cbc:CountrySubentity", a.country_subdivision.as_deref());
        if let Some(l) = &a.line3 {
            self.start("cac:AddressLine");
            self.leaf("cbc:Line", l);
            self.end();
        }
        self.start("cac:Country");
        self.leaf("cbc:IdentificationCode", &a.country_code);
        self.end();
        self.end();
    }

    fn contact(&mut self, c: &Contact) {
        self.start("cac:Contact");
        self.opt("cbc:Name", c.name.as_deref().or(c.department.as_deref()));
        self.opt("cbc:Telephone", c.telephone.as_deref());
        self.opt("cbc:ElectronicMail", c.email.as_deref());
        self.end();
    }

    fn tax_category(
        &mut self,
        id: &str,
        rate: Option<&Decimal>,
        reason_code: Option<&str>,
        reason: Option<&str>,
    ) {
        self.start("cac:TaxCategory");
        self.leaf("cbc:ID", id);
        self.opt("cbc:Percent", rate.map(|r| r.to_string()).as_deref());
        self.opt("cbc:TaxExemptionReasonCode", reason_code);
        self.opt("cbc:TaxExemptionReason", reason);
        self.start("cac:TaxScheme");
        self.leaf("cbc:ID", "VAT");
        self.end();
        self.end();
    }

    /// BG-16 as one `cac:PaymentMeans` per credit transfer (at least one);
    /// card and mandate go on the first.
    fn payment_means(&mut self, p: &PaymentInstructions, credit_note_due_date: Option<Date>) {
        let count = p.credit_transfers.len().max(1);
        for i in 0..count {
            self.start("cac:PaymentMeans");
            match &p.means_text {
                Some(name) => self
                    .w
                    .leaf("cbc:PaymentMeansCode", &[("name", name)], &p.means_code),
                None => self.leaf("cbc:PaymentMeansCode", &p.means_code),
            }
            self.date("cbc:PaymentDueDate", credit_note_due_date);
            self.opt("cbc:PaymentID", p.remittance_information.as_deref());
            if i == 0
                && let Some(c) = &p.card
            {
                self.start("cac:CardAccount");
                self.leaf("cbc:PrimaryAccountNumberID", &c.primary_account_number);
                // NetworkID is mandatory in UBL but not an EN 16931 term.
                self.leaf("cbc:NetworkID", "NA");
                self.opt("cbc:HolderName", c.holder_name.as_deref());
                self.end();
            }
            if let Some(t) = p.credit_transfers.get(i) {
                self.start("cac:PayeeFinancialAccount");
                self.leaf("cbc:ID", &t.account_identifier);
                self.opt("cbc:Name", t.account_name.as_deref());
                if let Some(bic) = &t.service_provider_identifier {
                    self.start("cac:FinancialInstitutionBranch");
                    self.leaf("cbc:ID", bic);
                    self.end();
                }
                self.end();
            }
            if i == 0
                && let Some(d) = &p.direct_debit
                && (d.mandate_reference.is_some() || d.debited_account.is_some())
            {
                self.start("cac:PaymentMandate");
                self.opt("cbc:ID", d.mandate_reference.as_deref());
                if let Some(a) = &d.debited_account {
                    self.start("cac:PayerFinancialAccount");
                    self.leaf("cbc:ID", a);
                    self.end();
                }
                self.end();
            }
            self.end();
        }
    }

    fn line(&mut self, name: &str, l: &InvoiceLine, credit_note: bool) {
        self.start(name);
        self.leaf("cbc:ID", &l.id);
        self.opt("cbc:Note", l.note.as_deref());
        if let Some(q) = l.quantity {
            let unit = [("unitCode", l.unit_code.as_str())];
            self.w.leaf(
                if credit_note {
                    "cbc:CreditedQuantity"
                } else {
                    "cbc:InvoicedQuantity"
                },
                if l.unit_code.is_empty() { &[] } else { &unit },
                &q.to_string(),
            );
        }
        self.opt_amount("cbc:LineExtensionAmount", l.net_amount.as_ref());
        self.opt(
            "cbc:AccountingCost",
            l.buyer_accounting_reference.as_deref(),
        );
        if let Some(p) = &l.period {
            self.start("cac:InvoicePeriod");
            self.date("cbc:StartDate", p.start);
            self.date("cbc:EndDate", p.end);
            self.end();
        }
        if let Some(r) = &l.order_line_reference {
            self.start("cac:OrderLineReference");
            self.leaf("cbc:LineID", r);
            self.end();
        }
        if let Some(id) = &l.object_identifier {
            self.start("cac:DocumentReference");
            self.ident("cbc:ID", id);
            self.leaf("cbc:DocumentTypeCode", "130");
            self.end();
        }
        for (ac, charge) in l
            .allowances
            .iter()
            .map(|a| (a, false))
            .chain(l.charges.iter().map(|c| (c, true)))
        {
            self.start("cac:AllowanceCharge");
            self.leaf("cbc:ChargeIndicator", if charge { "true" } else { "false" });
            self.opt("cbc:AllowanceChargeReasonCode", ac.reason_code.as_deref());
            self.opt("cbc:AllowanceChargeReason", ac.reason.as_deref());
            self.opt(
                "cbc:MultiplierFactorNumeric",
                ac.percentage.map(|p| p.to_string()).as_deref(),
            );
            self.amount("cbc:Amount", &ac.amount);
            self.opt_amount("cbc:BaseAmount", ac.base_amount.as_ref());
            self.end();
        }

        let item = &l.item;
        self.start("cac:Item");
        self.opt("cbc:Description", item.description.as_deref());
        self.leaf("cbc:Name", &item.name);
        self.id_ref(
            "cac:BuyersItemIdentification",
            item.buyers_identifier.as_deref(),
        );
        self.id_ref(
            "cac:SellersItemIdentification",
            item.sellers_identifier.as_deref(),
        );
        if let Some(id) = &item.standard_identifier {
            self.start("cac:StandardItemIdentification");
            self.ident("cbc:ID", id);
            self.end();
        }
        if let Some(c) = &item.origin_country {
            self.start("cac:OriginCountry");
            self.leaf("cbc:IdentificationCode", c);
            self.end();
        }
        for c in &item.classifications {
            let mut attrs = Vec::new();
            if let Some(s) = &c.scheme {
                attrs.push(("listID", s.as_str()));
            }
            if let Some(v) = &c.scheme_version {
                attrs.push(("listVersionID", v.as_str()));
            }
            self.start("cac:CommodityClassification");
            self.w.leaf("cbc:ItemClassificationCode", &attrs, &c.value);
            self.end();
        }
        if l.vat != LineVat::default() {
            self.start("cac:ClassifiedTaxCategory");
            self.leaf("cbc:ID", &l.vat.category_code);
            self.opt("cbc:Percent", l.vat.rate.map(|r| r.to_string()).as_deref());
            self.start("cac:TaxScheme");
            self.leaf("cbc:ID", "VAT");
            self.end();
            self.end();
        }
        for a in &item.attributes {
            self.start("cac:AdditionalItemProperty");
            self.leaf("cbc:Name", &a.name);
            self.leaf("cbc:Value", &a.value);
            self.end();
        }
        self.end();

        if let Some(net) = l.price.net_price {
            self.price(&l.price, net);
        }
        for sub in &l.sub_lines {
            let name = if credit_note {
                "cac:SubCreditNoteLine"
            } else {
                "cac:SubInvoiceLine"
            };
            self.line(name, sub, credit_note);
        }
        self.end();
    }

    fn price(&mut self, p: &PriceDetails, net: Decimal) {
        self.start("cac:Price");
        self.amount("cbc:PriceAmount", &net);
        if let Some(q) = p.base_quantity {
            match &p.base_quantity_unit_code {
                Some(u) => self
                    .w
                    .leaf("cbc:BaseQuantity", &[("unitCode", u)], &q.to_string()),
                None => self.leaf("cbc:BaseQuantity", &q.to_string()),
            }
        }
        if p.discount.is_some() || p.gross_price.is_some() {
            self.start("cac:AllowanceCharge");
            self.leaf("cbc:ChargeIndicator", "false");
            // Mandatory here. BT-147 is what the net price is below the
            // gross price.
            let discount = p.discount.or_else(|| Some(p.gross_price? - net));
            self.opt_amount("cbc:Amount", discount.as_ref());
            self.opt_amount("cbc:BaseAmount", p.gross_price.as_ref());
            self.end();
        }
        self.end();
    }
}
