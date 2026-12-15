//! UN/CEFACT Cross Industry Invoice (CII D16B) codec, as used by
//! XRechnung-CII and ZUGFeRD 2.x / Factur-X.
//!
//! The mapping follows EN 16931-3-3 (syntax binding for CII D16B). It is a
//! pure model ↔ XML mapping: nothing is computed, defaulted or checked
//! beyond what the model's types need.
//!
//! Of ZUGFeRD EXTENDED it maps the line hierarchy, third-party payments and
//! the terms in [`extended`](crate::extended). These are skipped on read:
//! delivery terms and means of transport; the document's language, copy
//! indicator and effective period; the invoice issuer's reference; prices
//! with a type code; a second contact of a party, its type and fax number; a
//! party's role code and the address of its legal registration; type code
//! and measure of item attributes; type codes of accounting accounts; note
//! codes of lines; names and banks of debited accounts; a payee per payment
//! terms; VAT and gross totals per line.
//!
//! D16B allows one `ram:InvoiceReferencedDocument`. Several preceding
//! invoices (BG-3) are all written, which only the Factur-X schemas accept:
//! write such an XRechnung as UBL.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::FormatError;
use crate::codec::{
    date_102, non_default, parse_bool, parse_date_102, payment_terms, tax_point_code_from_cii,
    tax_point_code_to_cii,
};
use crate::detect::{Format, format_of};
use crate::extended::*;
use crate::model::*;
use crate::xml::{self, Element, Writer};

/// `rsm:` CrossIndustryInvoice namespace.
pub const RSM: &str = "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100";
/// `ram:` reusable aggregate business information entities.
pub const RAM: &str =
    "urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100";
/// `udt:` unqualified data types.
pub const UDT: &str = "urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100";
/// `qdt:` qualified data types.
pub const QDT: &str = "urn:un:unece:uncefact:data:standard:QualifiedDataType:100";

/// How deep sub-lines nest at most, far beyond real invoices.
const MAX_LINE_DEPTH: usize = 64;

/// Reads a CII invoice.
pub fn read(xml: &[u8]) -> Result<Invoice, FormatError> {
    read_root(&xml::parse(xml)?)
}

/// BT-24 from a CII root.
pub(crate) fn specification_identifier(root: &Element) -> Result<String, FormatError> {
    root.req_text(
        "rsm:ExchangedDocumentContext/ram:GuidelineSpecifiedDocumentContextParameter/ram:ID",
    )
}

pub(crate) fn read_root(root: &Element) -> Result<Invoice, FormatError> {
    match format_of(root)? {
        Format::Cii => {}
        Format::UblInvoice | Format::UblCreditNote => {
            return Err(FormatError::WrongSyntax {
                expected: "CII",
                found: "UBL",
            });
        }
    }
    let context = root.req("rsm:ExchangedDocumentContext")?;
    let doc = root.req("rsm:ExchangedDocument")?;
    let tx = root.req("rsm:SupplyChainTradeTransaction")?;
    let agreement = tx.req("ram:ApplicableHeaderTradeAgreement")?;
    let settlement = tx.req("ram:ApplicableHeaderTradeSettlement")?;
    let delivery = tx.get("ram:ApplicableHeaderTradeDelivery");

    let currency_code = settlement.req_text("ram:InvoiceCurrencyCode")?;
    let tax_currency_code = settlement.text_at("ram:TaxCurrencyCode");

    let mut inv = Invoice {
        number: doc.req_text("ram:ID")?,
        issue_date: req_date(doc, "ram:IssueDateTime/udt:DateTimeString")?,
        type_code: doc.req_text("ram:TypeCode")?,
        currency_code,
        tax_currency_code,
        process: ProcessControl {
            business_process_type: context
                .text_at("ram:BusinessProcessSpecifiedDocumentContextParameter/ram:ID"),
            specification_identifier: specification_identifier(root)?,
        },
        notes: doc.all("ram:IncludedNote").into_iter().map(note).collect(),
        buyer_reference: agreement.text_at("ram:BuyerReference"),
        seller: seller(agreement.req("ram:SellerTradeParty")?)?,
        buyer: buyer(agreement.req("ram:BuyerTradeParty")?)?,
        tax_representative: agreement
            .get("ram:SellerTaxRepresentativeTradeParty")
            .map(tax_representative)
            .transpose()?,
        sales_order_reference: agreement
            .text_at("ram:SellerOrderReferencedDocument/ram:IssuerAssignedID"),
        purchase_order_reference: agreement
            .text_at("ram:BuyerOrderReferencedDocument/ram:IssuerAssignedID"),
        contract_reference: agreement
            .text_at("ram:ContractReferencedDocument/ram:IssuerAssignedID"),
        project_reference: agreement.text_at("ram:SpecifiedProcuringProject/ram:ID"),
        ..Invoice::default()
    };

    for d in agreement.all("ram:AdditionalReferencedDocument") {
        match d.text_at("ram:TypeCode").as_deref() {
            Some("50") if inv.tender_or_lot_reference.is_none() => {
                inv.tender_or_lot_reference = d.text_at("ram:IssuerAssignedID")
            }
            Some("130") if inv.invoiced_object_identifier.is_none() => {
                inv.invoiced_object_identifier = Some(Identifier {
                    value: d.text_at("ram:IssuerAssignedID").unwrap_or_default(),
                    scheme: d.text_at("ram:ReferenceTypeCode"),
                })
            }
            Some("916") => inv.additional_documents.push(supporting_document(d)?),
            _ => inv.extended.other_documents.push(reference(d)?),
        }
    }

    if let Some(delivery) = delivery {
        inv.despatch_advice_reference =
            delivery.text_at("ram:DespatchAdviceReferencedDocument/ram:IssuerAssignedID");
        inv.receiving_advice_reference =
            delivery.text_at("ram:ReceivingAdviceReferencedDocument/ram:IssuerAssignedID");
        let ship_to = delivery.get("ram:ShipToTradeParty");
        inv.delivery = non_default(Delivery {
            party_name: ship_to.and_then(|p| p.text_at("ram:Name")),
            location_identifier: ship_to.and_then(party_id),
            actual_delivery_date: opt_date(
                delivery,
                "ram:ActualDeliverySupplyChainEvent/ram:OccurrenceDateTime/udt:DateTimeString",
            )?,
            address: ship_to
                .and_then(|p| p.get("ram:PostalTradeAddress"))
                .map(address),
        });
    }

    read_settlement(settlement, &mut inv)?;
    let none = Element::default();
    read_extended(
        root,
        agreement,
        delivery.unwrap_or(&none),
        settlement,
        &mut inv,
    )?;

    let mut lines = Vec::new();
    for line in tx.all("ram:IncludedSupplyChainTradeLineItem") {
        let parent = line.text_at("ram:AssociatedDocumentLineDocument/ram:ParentLineID");
        lines.push((read_line(line)?, parent));
    }
    inv.lines = nest(lines);
    Ok(inv)
}

/// CII lists all lines flat, sub-lines naming their parent's BT-126. A line
/// stays at the top if its parent does not exist or if its parents do not
/// end within [`MAX_LINE_DEPTH`] steps, as in a cycle.
fn nest(lines: Vec<(InvoiceLine, Option<String>)>) -> Vec<InvoiceLine> {
    let mut by_id = HashMap::new();
    for (i, (line, _)) in lines.iter().enumerate() {
        by_id.entry(line.id.clone()).or_insert(i);
    }
    let parents: Vec<Option<usize>> = lines
        .iter()
        .map(|(_, parent)| by_id.get(parent.as_ref()?).copied())
        .collect();
    let ends = |line: usize| {
        std::iter::successors(Some(line), |&at| parents[at])
            .nth(MAX_LINE_DEPTH)
            .is_none()
    };
    let mut children = vec![Vec::new(); lines.len()];
    let mut top = Vec::new();
    for (i, parent) in parents.iter().enumerate() {
        match parent {
            Some(parent) if ends(i) => children[*parent].push(i),
            _ => top.push(i),
        }
    }
    fn build(
        ids: &[usize],
        children: &[Vec<usize>],
        lines: &mut [Option<InvoiceLine>],
    ) -> Vec<InvoiceLine> {
        ids.iter()
            .filter_map(|&i| {
                let mut line = lines[i].take()?;
                line.sub_lines = build(&children[i], children, lines);
                Some(line)
            })
            .collect()
    }
    let mut lines: Vec<_> = lines.into_iter().map(|(line, _)| Some(line)).collect();
    build(&top, &children, &mut lines)
}

fn read_settlement(s: &Element, inv: &mut Invoice) -> Result<(), FormatError> {
    inv.payee = s.get("ram:PayeeTradeParty").map(|p| Payee {
        name: p.text_at("ram:Name").unwrap_or_default(),
        identifier: party_id(p),
        legal_registration_identifier: p
            .ident_at("ram:SpecifiedLegalOrganization/ram:ID", "schemeID"),
    });

    // BG-16: payment means, plus the BG-19 terms in payment terms.
    let means = s.all("ram:SpecifiedTradeSettlementPaymentMeans");
    let terms = s.all("ram:SpecifiedTradePaymentTerms");
    let first = |path: &str| means.iter().find_map(|m| m.text_at(path));
    let first_term = |path: &str| terms.iter().find_map(|t| t.text_at(path));
    let mut transfers = Vec::new();
    for m in &means {
        for acc in m.all("ram:PayeePartyCreditorFinancialAccount") {
            transfers.push(CreditTransfer {
                account_identifier: acc
                    .text_at("ram:IBANID")
                    .or_else(|| acc.text_at("ram:ProprietaryID"))
                    .unwrap_or_default(),
                account_name: acc.text_at("ram:AccountName"),
                service_provider_identifier: m
                    .text_at("ram:PayeeSpecifiedCreditorFinancialInstitution/ram:BICID"),
            });
        }
    }
    let card = means
        .iter()
        .find_map(|m| m.get("ram:ApplicableTradeSettlementFinancialCard"))
        .map(|c| PaymentCard {
            primary_account_number: c.text_at("ram:ID").unwrap_or_default(),
            holder_name: c.text_at("ram:CardholderName"),
        });
    let direct_debit = non_default(DirectDebit {
        mandate_reference: first_term("ram:DirectDebitMandateID"),
        creditor_identifier: s.text_at("ram:CreditorReferenceID"),
        debited_account: first("ram:PayerPartyDebtorFinancialAccount/ram:IBANID"),
    });
    inv.payment_instructions = non_default(PaymentInstructions {
        means_code: first("ram:TypeCode").unwrap_or_default(),
        means_text: first("ram:Information"),
        remittance_information: s.text_at("ram:PaymentReference"),
        credit_transfers: transfers,
        card,
        direct_debit,
    });
    let terms: Vec<PaymentTerms> = terms
        .iter()
        .map(|t| read_terms(t))
        .collect::<Result<_, _>>()?;
    let descriptions: Vec<&str> = terms
        .iter()
        .filter_map(|t| t.description.as_deref())
        .collect();
    inv.payment_terms = (!descriptions.is_empty()).then(|| descriptions.join("\n"));
    // With a cash discount, its date comes first and the due date last.
    inv.due_date = terms.iter().filter_map(|t| t.due_date).max();
    let plain = |t: &PaymentTerms| {
        t.partial_amount.is_none() && t.penalty.is_none() && t.discount.is_none()
    };
    if terms.len() > 1 || !terms.iter().all(plain) {
        inv.extended.payment_terms = terms;
    }

    for tax in s.all("ram:ApplicableTradeTax") {
        if inv.tax_point_date.is_none() {
            inv.tax_point_date = match tax.get("ram:TaxPointDate/udt:DateString") {
                Some(d) => Some(parse_date_102(&d.text, &tax.path_of("ram:TaxPointDate"))?),
                None => None,
            };
        }
        if inv.tax_point_date_code.is_none() {
            inv.tax_point_date_code = tax
                .text_at("ram:DueDateTypeCode")
                .map(tax_point_code_from_cii);
        }
        inv.vat_breakdown.push(VatBreakdown {
            taxable_amount: tax.req_dec("ram:BasisAmount")?,
            tax_amount: tax.req_dec("ram:CalculatedAmount")?,
            category_code: tax.req_text("ram:CategoryCode")?,
            rate: tax.dec_at("ram:RateApplicablePercent")?,
            exemption_reason: tax.text_at("ram:ExemptionReason"),
            exemption_reason_code: tax.text_at("ram:ExemptionReasonCode"),
            line_total: tax.dec_at("ram:LineTotalBasisAmount")?,
            allowance_charge_total: tax.dec_at("ram:AllowanceChargeBasisAmount")?,
        });
    }

    inv.invoicing_period = s
        .get("ram:BillingSpecifiedPeriod")
        .map(period)
        .transpose()?;

    for ac in s.all("ram:SpecifiedTradeAllowanceCharge") {
        let is_charge = indicator(ac)?;
        let item = AllowanceCharge {
            amount: ac.req_dec("ram:ActualAmount")?,
            base_amount: ac.dec_at("ram:BasisAmount")?,
            percentage: ac.dec_at("ram:CalculationPercent")?,
            vat_category_code: ac
                .text_at("ram:CategoryTradeTax/ram:CategoryCode")
                .unwrap_or_default(),
            vat_rate: ac.dec_at("ram:CategoryTradeTax/ram:RateApplicablePercent")?,
            reason: ac.text_at("ram:Reason"),
            reason_code: ac.text_at("ram:ReasonCode"),
        };
        if is_charge {
            inv.charges.push(item);
        } else {
            inv.allowances.push(item);
        }
    }

    let sum = s.req("ram:SpecifiedTradeSettlementHeaderMonetarySummation")?;
    let mut vat_total = None;
    let mut vat_total_tax = None;
    for t in sum.all("ram:TaxTotalAmount") {
        let amount = crate::codec::parse_decimal(&t.text, &sum.path_of("ram:TaxTotalAmount"))?;
        let currency = t.attr("currencyID").map(str::trim);
        let in_tax_currency = inv.tax_currency_code.is_some()
            && currency == inv.tax_currency_code.as_deref()
            && currency != Some(inv.currency_code.as_str());
        if in_tax_currency {
            vat_total_tax = Some(amount);
        } else {
            vat_total = Some(amount);
        }
    }
    inv.totals = DocumentTotals {
        line_net_total: sum.dec_at("ram:LineTotalAmount")?,
        allowance_total: sum.dec_at("ram:AllowanceTotalAmount")?,
        charge_total: sum.dec_at("ram:ChargeTotalAmount")?,
        total_without_vat: sum.req_dec("ram:TaxBasisTotalAmount")?,
        vat_total,
        vat_total_in_tax_currency: vat_total_tax,
        total_with_vat: sum.req_dec("ram:GrandTotalAmount")?,
        prepaid_amount: sum.dec_at("ram:TotalPrepaidAmount")?,
        rounding_amount: sum.dec_at("ram:RoundingAmount")?,
        amount_due: sum.req_dec("ram:DuePayableAmount")?,
    };

    for a in s.all("ram:SpecifiedFinancialAdjustment") {
        inv.third_party_payments.push(ThirdPartyPayment {
            payment_type: None,
            amount: a.req_dec("ram:ActualAmount")?,
            description: a.text_at("ram:Reason"),
        });
    }
    for r in s.all("ram:InvoiceReferencedDocument") {
        inv.preceding_invoices.push(PrecedingInvoice {
            reference: r.text_at("ram:IssuerAssignedID").unwrap_or_default(),
            issue_date: match r.get("ram:FormattedIssueDateTime/qdt:DateTimeString") {
                Some(d) => Some(parse_date_102(
                    &d.text,
                    &r.path_of("ram:FormattedIssueDateTime"),
                )?),
                None => None,
            },
        });
    }
    inv.buyer_accounting_reference =
        s.text_at("ram:ReceivableSpecifiedTradeAccountingAccount/ram:ID");
    Ok(())
}

fn read_extended(
    root: &Element,
    agreement: &Element,
    delivery: &Element,
    settlement: &Element,
    inv: &mut Invoice,
) -> Result<(), FormatError> {
    let ext = &mut inv.extended;
    ext.test = root.bool_at("rsm:ExchangedDocumentContext/ram:TestIndicator/udt:Indicator")?;
    ext.document_name = root.text_at("rsm:ExchangedDocument/ram:Name");
    for (section, roles) in [
        (
            agreement,
            &[
                PartyRole::SalesAgent,
                PartyRole::BuyerTaxRepresentative,
                PartyRole::ProductEndUser,
                PartyRole::BuyerAgent,
            ][..],
        ),
        (delivery, &[PartyRole::UltimateShipTo, PartyRole::ShipFrom]),
        (
            settlement,
            &[PartyRole::Invoicer, PartyRole::Invoicee, PartyRole::Payer],
        ),
    ] {
        for role in roles {
            if let Some(p) = section.get(role.element()) {
                ext.parties.push((*role, party(p)));
            }
        }
    }
    // Without what EN 16931 has of them, which is in the model's own terms.
    let more = |p: &Element| {
        let first = party_id(p);
        let mut more = Party {
            name: String::new(),
            ..party(p)
        };
        if let Some(at) = more
            .identifiers
            .iter()
            .position(|id| Some(id) == first.as_ref())
        {
            more.identifiers.remove(at);
        }
        more
    };
    if let Some(p) = delivery.get("ram:ShipToTradeParty") {
        ext.ship_to = Party {
            address: None,
            ..more(p)
        };
    }
    if let Some(p) = settlement.get("ram:PayeeTradeParty") {
        ext.payee = Party {
            legal_registration_identifier: None,
            ..more(p)
        };
    }
    let date = |section: &Element, document: &str| {
        formatted_date_at(section, &format!("{document}/ram:FormattedIssueDateTime"))
    };
    ext.sales_order_date = date(agreement, "ram:SellerOrderReferencedDocument")?;
    ext.purchase_order_date = date(agreement, "ram:BuyerOrderReferencedDocument")?;
    ext.contract_date = date(agreement, "ram:ContractReferencedDocument")?;
    ext.despatch_advice_date = date(delivery, "ram:DespatchAdviceReferencedDocument")?;
    ext.receiving_advice_date = date(delivery, "ram:ReceivingAdviceReferencedDocument")?;
    ext.quotation = reference_at(agreement, "ram:QuotationReferencedDocument")?;
    ext.delivery_note = reference_at(delivery, "ram:DeliveryNoteReferencedDocument")?;
    ext.ultimate_customer_orders =
        references(agreement, "ram:UltimateCustomerOrderReferencedDocument")?;
    ext.tax_currency_exchange = settlement
        .get("ram:TaxApplicableTradeCurrencyExchange")
        .map(|x| {
            Ok::<_, FormatError>(CurrencyExchange {
                source_currency: x.text_at("ram:SourceCurrencyCode").unwrap_or_default(),
                target_currency: x.text_at("ram:TargetCurrencyCode").unwrap_or_default(),
                rate: x.req_dec("ram:ConversionRate")?,
                date: opt_date(x, "ram:ConversionRateDateTime/udt:DateTimeString")?,
            })
        })
        .transpose()?;
    for c in settlement.all("ram:SpecifiedLogisticsServiceCharge") {
        ext.logistics_charges.push(LogisticsCharge {
            description: c.text_at("ram:Description").unwrap_or_default(),
            amount: c.req_dec("ram:AppliedAmount")?,
            vat: included_vat(c, "ram:AppliedTradeTax")?,
        });
    }
    for p in settlement.all("ram:SpecifiedAdvancePayment") {
        ext.advance_payments.push(AdvancePayment {
            amount: p.req_dec("ram:PaidAmount")?,
            date: formatted_date_at(p, "ram:FormattedReceivedDateTime")?,
            vat: included_vat(p, "ram:IncludedTradeTax")?,
            invoice: reference_at(p, "ram:InvoiceSpecifiedReferencedDocument")?,
        });
    }
    Ok(())
}

fn read_line_extended(
    product: &Element,
    agreement: &Element,
    delivery: &Element,
    settlement: &Element,
) -> Result<LineExtended, FormatError> {
    let summation = "ram:SpecifiedTradeSettlementLineMonetarySummation";
    Ok(LineExtended {
        purchase_order: DocumentReference {
            line_id: None,
            ..reference_at(agreement, "ram:BuyerOrderReferencedDocument")?.unwrap_or_default()
        },
        sales_order: reference_at(agreement, "ram:SellerOrderReferencedDocument")?,
        quotation: reference_at(agreement, "ram:QuotationReferencedDocument")?,
        contract: reference_at(agreement, "ram:ContractReferencedDocument")?,
        other_documents: references(agreement, "ram:AdditionalReferencedDocument")?,
        ultimate_customer_orders: references(
            agreement,
            "ram:UltimateCustomerOrderReferencedDocument",
        )?,
        price_adjustments: Vec::new(),
        charge_free_quantity: delivery.quantity_at("ram:ChargeFreeQuantity")?,
        package_quantity: delivery.quantity_at("ram:PackageQuantity")?,
        per_package_quantity: delivery.quantity_at("ram:PerPackageUnitQuantity")?,
        ship_to: delivery.get("ram:ShipToTradeParty").map(party),
        ultimate_ship_to: delivery.get("ram:UltimateShipToTradeParty").map(party),
        delivery_date: opt_date(
            delivery,
            "ram:ActualDeliverySupplyChainEvent/ram:OccurrenceDateTime/udt:DateTimeString",
        )?,
        despatch_advice: reference_at(delivery, "ram:DespatchAdviceReferencedDocument")?,
        receiving_advice: reference_at(delivery, "ram:ReceivingAdviceReferencedDocument")?,
        delivery_note: reference_at(delivery, "ram:DeliveryNoteReferencedDocument")?,
        exemption_reason: settlement.text_at("ram:ApplicableTradeTax/ram:ExemptionReason"),
        exemption_reason_code: settlement.text_at("ram:ApplicableTradeTax/ram:ExemptionReasonCode"),
        allowance_charge_total: settlement
            .dec_at(&format!("{summation}/ram:TotalAllowanceChargeAmount"))?,
        preceding_invoices: references(settlement, "ram:InvoiceReferencedDocument")?,
        industry_identifier: product.text_at("ram:IndustryAssignedID"),
        model_identifier: product.text_at("ram:ModelID"),
        model_name: product.text_at("ram:ModelName"),
        brand_name: product.text_at("ram:BrandName"),
        batches: product
            .all("ram:BatchID")
            .into_iter()
            .map(Element::value)
            .collect(),
        pieces: product
            .all("ram:IndividualTradeProductInstance")
            .into_iter()
            .map(|p| Piece {
                batch: p.text_at("ram:BatchID"),
                serial_number: p.text_at("ram:SupplierAssignedSerialID"),
            })
            .collect(),
        manufacturer: product.get("ram:ManufacturerTradeParty").map(party),
        included_products: product
            .all("ram:IncludedReferencedProduct")
            .into_iter()
            .map(|p| {
                Ok(IncludedProduct {
                    name: p.text_at("ram:Name").unwrap_or_default(),
                    description: p.text_at("ram:Description"),
                    standard_identifiers: p
                        .all("ram:GlobalID")
                        .into_iter()
                        .map(|e| e.ident("schemeID"))
                        .collect(),
                    sellers_identifier: p.text_at("ram:SellerAssignedID"),
                    buyers_identifier: p.text_at("ram:BuyerAssignedID"),
                    industry_identifier: p.text_at("ram:IndustryAssignedID"),
                    quantity: p.quantity_at("ram:UnitQuantity")?,
                })
            })
            .collect::<Result<_, FormatError>>()?,
    })
}

impl PartyRole {
    fn element(self) -> &'static str {
        match self {
            PartyRole::SalesAgent => "ram:SalesAgentTradeParty",
            PartyRole::BuyerTaxRepresentative => "ram:BuyerTaxRepresentativeTradeParty",
            PartyRole::ProductEndUser => "ram:ProductEndUserTradeParty",
            PartyRole::BuyerAgent => "ram:BuyerAgentTradeParty",
            PartyRole::UltimateShipTo => "ram:UltimateShipToTradeParty",
            PartyRole::ShipFrom => "ram:ShipFromTradeParty",
            PartyRole::Invoicer => "ram:InvoicerTradeParty",
            PartyRole::Invoicee => "ram:InvoiceeTradeParty",
            PartyRole::Payer => "ram:PayerTradeParty",
        }
    }
}

fn reference(d: &Element) -> Result<DocumentReference, FormatError> {
    Ok(DocumentReference {
        id: d.text_at("ram:IssuerAssignedID"),
        uri: d.text_at("ram:URIID"),
        line_id: d.text_at("ram:LineID"),
        type_code: d.text_at("ram:TypeCode"),
        name: d.text_at("ram:Name"),
        reference_type_code: d.text_at("ram:ReferenceTypeCode"),
        date: formatted_date_at(d, "ram:FormattedIssueDateTime")?,
    })
}

fn reference_at(el: &Element, path: &str) -> Result<Option<DocumentReference>, FormatError> {
    el.get(path).map(reference).transpose()
}

fn references(el: &Element, path: &str) -> Result<Vec<DocumentReference>, FormatError> {
    el.all(path).into_iter().map(reference).collect()
}

/// A `qdt:FormattedDateTimeType`.
fn formatted_date_at(el: &Element, path: &str) -> Result<Option<Date>, FormatError> {
    opt_date(el, &format!("{path}/qdt:DateTimeString"))
}

fn included_vat(el: &Element, path: &str) -> Result<Vec<IncludedVat>, FormatError> {
    el.all(path)
        .into_iter()
        .map(|t| {
            Ok(IncludedVat {
                amount: t.dec_at("ram:CalculatedAmount")?,
                category_code: t.text_at("ram:CategoryCode").unwrap_or_default(),
                rate: t.dec_at("ram:RateApplicablePercent")?,
                exemption_reason: t.text_at("ram:ExemptionReason"),
                exemption_reason_code: t.text_at("ram:ExemptionReasonCode"),
            })
        })
        .collect()
}

fn read_terms(t: &Element) -> Result<PaymentTerms, FormatError> {
    let condition = |path: &str, amount: &str| {
        t.get(path)
            .map(|c| {
                Ok::<_, FormatError>(PaymentCondition {
                    base_date: opt_date(c, "ram:BasisDateTime/udt:DateTimeString")?,
                    period: c.quantity_at("ram:BasisPeriodMeasure")?,
                    base_amount: c.dec_at("ram:BasisAmount")?,
                    percentage: c.dec_at("ram:CalculationPercent")?,
                    amount: c.dec_at(amount)?,
                })
            })
            .transpose()
    };
    Ok(PaymentTerms {
        description: t.text_at("ram:Description"),
        due_date: opt_date(t, "ram:DueDateDateTime/udt:DateTimeString")?,
        partial_amount: t.dec_at("ram:PartialPaymentAmount")?,
        penalty: condition(
            "ram:ApplicableTradePaymentPenaltyTerms",
            "ram:ActualPenaltyAmount",
        )?,
        discount: condition(
            "ram:ApplicableTradePaymentDiscountTerms",
            "ram:ActualDiscountAmount",
        )?,
    })
}

fn read_line(l: &Element) -> Result<InvoiceLine, FormatError> {
    let doc = l.req("ram:AssociatedDocumentLineDocument")?;
    let product = l.req("ram:SpecifiedTradeProduct")?;
    // A line that only groups others may lack any of these.
    let none = Element::default();
    let agreement = l.get("ram:SpecifiedLineTradeAgreement").unwrap_or(&none);
    let delivery = l.get("ram:SpecifiedLineTradeDelivery").unwrap_or(&none);
    let settlement = l.get("ram:SpecifiedLineTradeSettlement").unwrap_or(&none);
    // EXTENDED allows further prices, marked with a type code.
    let price = |path: &str| {
        agreement
            .all(path)
            .into_iter()
            .find(|p| p.get("ram:TypeCode").is_none())
    };
    let net = price("ram:NetPriceProductTradePrice").unwrap_or(&none);
    let gross = price("ram:GrossPriceProductTradePrice");
    let adjustments: Vec<(bool, LineAllowanceCharge)> = gross
        .map(|g| g.all("ram:AppliedTradeAllowanceCharge"))
        .unwrap_or_default()
        .into_iter()
        .map(|ac| Ok((indicator(ac)?, line_allowance_charge(ac)?)))
        .collect::<Result<_, FormatError>>()?;
    let basis = net
        .get("ram:BasisQuantity")
        .or_else(|| gross.and_then(|g| g.get("ram:BasisQuantity")));

    let mut line = InvoiceLine {
        id: doc.req_text("ram:LineID")?,
        note: notes_text(doc),
        status_reason_code: doc.text_at("ram:LineStatusReasonCode"),
        quantity: delivery.dec_at("ram:BilledQuantity")?,
        unit_code: delivery.attr_at("ram:BilledQuantity", "unitCode"),
        net_amount: settlement
            .dec_at("ram:SpecifiedTradeSettlementLineMonetarySummation/ram:LineTotalAmount")?,
        order_line_reference: agreement.text_at("ram:BuyerOrderReferencedDocument/ram:LineID"),
        buyer_accounting_reference: settlement
            .text_at("ram:ReceivableSpecifiedTradeAccountingAccount/ram:ID"),
        period: settlement
            .get("ram:BillingSpecifiedPeriod")
            .map(period)
            .transpose()?,
        price: PriceDetails {
            net_price: net.dec_at("ram:ChargeAmount")?,
            discount: (!adjustments.is_empty()).then(|| {
                let signed = |(charge, a): &(bool, LineAllowanceCharge)| {
                    if *charge { -a.amount } else { a.amount }
                };
                let first = signed(&adjustments[0]);
                adjustments[1..]
                    .iter()
                    .map(signed)
                    .fold(first, |a, b| a + b)
            }),
            gross_price: match gross {
                Some(g) => g.dec_at("ram:ChargeAmount")?,
                None => None,
            },
            base_quantity: basis
                .map(|b| crate::codec::parse_decimal(&b.text, &net.path_of("ram:BasisQuantity")))
                .transpose()?,
            base_quantity_unit_code: basis
                .and_then(|b| b.attr("unitCode"))
                .map(|u| u.trim().to_owned()),
        },
        vat: LineVat {
            // EXTENDED group lines (sub-invoice lines) carry no VAT.
            category_code: settlement
                .text_at("ram:ApplicableTradeTax/ram:CategoryCode")
                .unwrap_or_default(),
            rate: settlement.dec_at("ram:ApplicableTradeTax/ram:RateApplicablePercent")?,
        },
        item: Item {
            name: product.req_text("ram:Name")?,
            description: product.text_at("ram:Description"),
            sellers_identifier: product.text_at("ram:SellerAssignedID"),
            buyers_identifier: product.text_at("ram:BuyerAssignedID"),
            standard_identifier: product.ident_at("ram:GlobalID", "schemeID"),
            classifications: product
                .all("ram:DesignatedProductClassification")
                .into_iter()
                .map(|c| {
                    let code = c.get("ram:ClassCode").unwrap_or(&none);
                    Classification {
                        value: code.value(),
                        scheme: code.attr("listID").map(|s| s.trim().to_owned()),
                        scheme_version: code.attr("listVersionID").map(|s| s.trim().to_owned()),
                        name: c.text_at("ram:ClassName"),
                    }
                })
                .collect(),
            origin_country: product.text_at("ram:OriginTradeCountry/ram:ID"),
            attributes: product
                .all("ram:ApplicableProductCharacteristic")
                .into_iter()
                .map(|c| ItemAttribute {
                    name: c.text_at("ram:Description").unwrap_or_default(),
                    value: c.text_at("ram:Value").unwrap_or_default(),
                })
                .collect(),
        },
        extended: Box::new(read_line_extended(
            product, agreement, delivery, settlement,
        )?),
        ..InvoiceLine::default()
    };
    let special = |(charge, a): &(bool, LineAllowanceCharge)| {
        *charge
            || *a
                != LineAllowanceCharge {
                    amount: a.amount,
                    ..LineAllowanceCharge::default()
                }
    };
    if adjustments.len() > 1 || adjustments.iter().any(special) {
        line.extended.price_adjustments = adjustments;
    }
    for d in settlement.all("ram:AdditionalReferencedDocument") {
        if d.text_at("ram:TypeCode").as_deref() == Some("130") {
            line.object_identifier = Some(Identifier {
                value: d.text_at("ram:IssuerAssignedID").unwrap_or_default(),
                scheme: d.text_at("ram:ReferenceTypeCode"),
            });
        }
    }
    for ac in settlement.all("ram:SpecifiedTradeAllowanceCharge") {
        let item = line_allowance_charge(ac)?;
        if indicator(ac)? {
            line.charges.push(item);
        } else {
            line.allowances.push(item);
        }
    }
    Ok(line)
}

fn line_allowance_charge(ac: &Element) -> Result<LineAllowanceCharge, FormatError> {
    Ok(LineAllowanceCharge {
        amount: ac.req_dec("ram:ActualAmount")?,
        base_amount: ac.dec_at("ram:BasisAmount")?,
        percentage: ac.dec_at("ram:CalculationPercent")?,
        reason: ac.text_at("ram:Reason"),
        reason_code: ac.text_at("ram:ReasonCode"),
    })
}

fn indicator(ac: &Element) -> Result<bool, FormatError> {
    let el = ac.req("ram:ChargeIndicator/udt:Indicator")?;
    parse_bool(&el.text, &ac.path_of("ram:ChargeIndicator/udt:Indicator"))
}

fn note(n: &Element) -> Note {
    Note {
        subject_code: n.text_at("ram:SubjectCode"),
        text: n
            .all("ram:Content")
            .iter()
            .map(|c| c.value())
            .collect::<Vec<_>>()
            .join("\n"),
        content_code: n.text_at("ram:ContentCode"),
    }
}

/// BT-127: the line notes' contents joined by newlines.
fn notes_text(doc: &Element) -> Option<String> {
    let notes = doc.all("ram:IncludedNote/ram:Content");
    (!notes.is_empty()).then(|| {
        notes
            .iter()
            .map(|c| c.value())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn supporting_document(d: &Element) -> Result<SupportingDocument, FormatError> {
    let attachment = match d.get("ram:AttachmentBinaryObject") {
        Some(a) => Some(Attachment {
            content: decode_base64(&a.text, &d.path_of("ram:AttachmentBinaryObject"))?,
            mime_code: a.attr("mimeCode").unwrap_or_default().trim().to_owned(),
            filename: a.attr("filename").unwrap_or_default().trim().to_owned(),
        }),
        None => None,
    };
    Ok(SupportingDocument {
        reference: d.text_at("ram:IssuerAssignedID").unwrap_or_default(),
        description: d.text_at("ram:Name"),
        external_location: d.text_at("ram:URIID"),
        attachment,
    })
}

pub(crate) fn decode_base64(text: &str, path: &str) -> Result<Vec<u8>, FormatError> {
    let compact: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    BASE64
        .decode(compact)
        .map_err(|_| FormatError::InvalidValue {
            path: path.to_owned(),
            value: text.chars().take(40).collect(),
            expected: "base64",
        })
}

/// A party's first `ram:ID` (no scheme) or `ram:GlobalID` (with scheme).
fn party_id(p: &Element) -> Option<Identifier> {
    p.get("ram:ID")
        .map(|e| Identifier::new(e.value()))
        .or_else(|| p.ident_at("ram:GlobalID", "schemeID"))
}

/// All `ram:ID`s (no scheme), then all `ram:GlobalID`s (with scheme).
fn party_ids(p: &Element) -> Vec<Identifier> {
    let mut ids: Vec<Identifier> = p
        .all("ram:ID")
        .into_iter()
        .map(|e| Identifier::new(e.value()))
        .collect();
    ids.extend(
        p.all("ram:GlobalID")
            .into_iter()
            .map(|e| e.ident("schemeID")),
    );
    ids
}

fn tax_registration(p: &Element, scheme: &str) -> Option<String> {
    p.all("ram:SpecifiedTaxRegistration/ram:ID")
        .into_iter()
        .find(|e| e.attr("schemeID").map(str::trim) == Some(scheme))
        .map(|e| e.value())
}

fn seller(p: &Element) -> Result<Seller, FormatError> {
    p.req_text("ram:Name")?;
    Ok(party(p))
}

fn party(p: &Element) -> Party {
    let identifiers = party_ids(p);
    Party {
        name: p.text_at("ram:Name").unwrap_or_default(),
        trading_name: p.text_at("ram:SpecifiedLegalOrganization/ram:TradingBusinessName"),
        identifiers,
        legal_registration_identifier: p
            .ident_at("ram:SpecifiedLegalOrganization/ram:ID", "schemeID"),
        vat_identifier: tax_registration(p, "VA"),
        tax_registration_identifier: tax_registration(p, "FC"),
        additional_legal_information: p.text_at("ram:Description"),
        electronic_address: p.ident_at("ram:URIUniversalCommunication/ram:URIID", "schemeID"),
        address: p.get("ram:PostalTradeAddress").map(address),
        contact: p.get("ram:DefinedTradeContact").map(contact),
    }
}

fn buyer(p: &Element) -> Result<Buyer, FormatError> {
    Ok(Buyer {
        name: p.req_text("ram:Name")?,
        trading_name: p.text_at("ram:SpecifiedLegalOrganization/ram:TradingBusinessName"),
        identifiers: party_ids(p),
        legal_registration_identifier: p
            .ident_at("ram:SpecifiedLegalOrganization/ram:ID", "schemeID"),
        vat_identifier: tax_registration(p, "VA"),
        electronic_address: p.ident_at("ram:URIUniversalCommunication/ram:URIID", "schemeID"),
        address: p.get("ram:PostalTradeAddress").map(address),
        contact: p.get("ram:DefinedTradeContact").map(contact),
    })
}

fn tax_representative(p: &Element) -> Result<TaxRepresentative, FormatError> {
    Ok(TaxRepresentative {
        name: p.text_at("ram:Name").unwrap_or_default(),
        vat_identifier: tax_registration(p, "VA").unwrap_or_default(),
        address: p
            .get("ram:PostalTradeAddress")
            .map(address)
            .unwrap_or_default(),
    })
}

fn address(a: &Element) -> PostalAddress {
    PostalAddress {
        line1: a.text_at("ram:LineOne"),
        line2: a.text_at("ram:LineTwo"),
        line3: a.text_at("ram:LineThree"),
        city: a.text_at("ram:CityName"),
        post_code: a.text_at("ram:PostcodeCode"),
        country_subdivision: a.text_at("ram:CountrySubDivisionName"),
        country_code: a.text_at("ram:CountryID").unwrap_or_default(),
    }
}

fn contact(c: &Element) -> Contact {
    Contact {
        name: c.text_at("ram:PersonName"),
        department: c.text_at("ram:DepartmentName"),
        telephone: c.text_at("ram:TelephoneUniversalCommunication/ram:CompleteNumber"),
        email: c.text_at("ram:EmailURIUniversalCommunication/ram:URIID"),
    }
}

fn period(p: &Element) -> Result<Period, FormatError> {
    Ok(Period {
        start: opt_date(p, "ram:StartDateTime/udt:DateTimeString")?,
        end: opt_date(p, "ram:EndDateTime/udt:DateTimeString")?,
    })
}

/// A `udt:DateTimeString` in format 102.
fn opt_date(el: &Element, path: &str) -> Result<Option<Date>, FormatError> {
    let Some(d) = el.get(path) else {
        return Ok(None);
    };
    let at = el.path_of(path);
    if let Some(format) = d.attr("format")
        && format.trim() != "102"
    {
        return Err(FormatError::InvalidValue {
            path: at,
            value: format.to_owned(),
            expected: "date format 102",
        });
    }
    parse_date_102(&d.text, &at).map(Some)
}

fn req_date(el: &Element, path: &str) -> Result<Date, FormatError> {
    opt_date(el, path)?.ok_or_else(|| el.missing(path))
}

// ---------------------------------------------------------------------------
// Writing

/// Writes an invoice as CII D16B. Elements appear in schema order; terms
/// that are `None` are left out.
pub fn write(inv: &Invoice) -> String {
    let mut w = Writer::new();
    w.start(
        "rsm:CrossIndustryInvoice",
        &[
            ("xmlns:rsm", RSM),
            ("xmlns:qdt", QDT),
            ("xmlns:ram", RAM),
            ("xmlns:udt", UDT),
        ],
    );

    let ext = &inv.extended;
    w.start("rsm:ExchangedDocumentContext", &[]);
    if let Some(test) = ext.test {
        w.start("ram:TestIndicator", &[]);
        w.leaf("udt:Indicator", &[], if test { "true" } else { "false" });
        w.end();
    }
    if let Some(bpt) = &inv.process.business_process_type {
        w.start("ram:BusinessProcessSpecifiedDocumentContextParameter", &[]);
        w.leaf("ram:ID", &[], bpt);
        w.end();
    }
    w.start("ram:GuidelineSpecifiedDocumentContextParameter", &[]);
    w.leaf("ram:ID", &[], &inv.process.specification_identifier);
    w.end();
    w.end();

    w.start("rsm:ExchangedDocument", &[]);
    w.leaf("ram:ID", &[], &inv.number);
    w.opt("ram:Name", ext.document_name.as_deref());
    w.leaf("ram:TypeCode", &[], &inv.type_code);
    date_time(&mut w, "ram:IssueDateTime", inv.issue_date);
    for n in &inv.notes {
        w.start("ram:IncludedNote", &[]);
        w.opt("ram:ContentCode", n.content_code.as_deref());
        if !n.text.is_empty() || n.content_code.is_none() {
            w.leaf("ram:Content", &[], &n.text);
        }
        w.opt("ram:SubjectCode", n.subject_code.as_deref());
        w.end();
    }
    w.end();

    w.start("rsm:SupplyChainTradeTransaction", &[]);
    for line in &inv.lines {
        write_line(&mut w, line, None);
    }
    write_agreement(&mut w, inv);
    write_delivery(&mut w, inv);
    write_settlement(&mut w, inv);
    w.end();

    w.end();
    w.finish()
}

fn date_time(w: &mut Writer, name: &str, d: Date) {
    w.start(name, &[]);
    w.leaf("udt:DateTimeString", &[("format", "102")], &date_102(d));
    w.end();
}

fn amount(w: &mut Writer, name: &str, v: Option<&Decimal>) {
    if let Some(v) = v {
        w.leaf(name, &[], &v.to_string());
    }
}

/// Writes a line and, after it, its sub-lines.
fn write_line(w: &mut Writer, l: &InvoiceLine, parent: Option<&str>) {
    w.start("ram:IncludedSupplyChainTradeLineItem", &[]);

    w.start("ram:AssociatedDocumentLineDocument", &[]);
    w.leaf("ram:LineID", &[], &l.id);
    w.opt("ram:ParentLineID", parent);
    // Mandatory in a hierarchy (BR-FXEXT-06). An invoice read from UBL has
    // no code, but there a line is the sum of its sub-lines: a `GROUP`.
    let derived = match (l.sub_lines.is_empty(), parent) {
        (false, _) => Some("GROUP"),
        (true, Some(_)) => Some("DETAIL"),
        (true, None) => None,
    };
    w.opt(
        "ram:LineStatusReasonCode",
        l.status_reason_code.as_deref().or(derived),
    );
    if let Some(note) = &l.note {
        w.start("ram:IncludedNote", &[]);
        w.leaf("ram:Content", &[], note);
        w.end();
    }
    w.end();

    let item = &l.item;
    let ext = &*l.extended;
    w.start("ram:SpecifiedTradeProduct", &[]);
    if let Some(id) = &item.standard_identifier {
        w.leaf("ram:GlobalID", &scheme_attr("schemeID", id), &id.value);
    }
    w.opt("ram:SellerAssignedID", item.sellers_identifier.as_deref());
    w.opt("ram:BuyerAssignedID", item.buyers_identifier.as_deref());
    w.opt("ram:IndustryAssignedID", ext.industry_identifier.as_deref());
    w.opt("ram:ModelID", ext.model_identifier.as_deref());
    w.leaf("ram:Name", &[], &item.name);
    w.opt("ram:Description", item.description.as_deref());
    for b in &ext.batches {
        w.leaf("ram:BatchID", &[], b);
    }
    w.opt("ram:BrandName", ext.brand_name.as_deref());
    w.opt("ram:ModelName", ext.model_name.as_deref());
    for a in &item.attributes {
        w.start("ram:ApplicableProductCharacteristic", &[]);
        w.leaf("ram:Description", &[], &a.name);
        w.leaf("ram:Value", &[], &a.value);
        w.end();
    }
    for c in &item.classifications {
        let mut attrs = Vec::new();
        if let Some(s) = &c.scheme {
            attrs.push(("listID", s.as_str()));
        }
        if let Some(v) = &c.scheme_version {
            attrs.push(("listVersionID", v.as_str()));
        }
        w.start("ram:DesignatedProductClassification", &[]);
        w.leaf("ram:ClassCode", &attrs, &c.value);
        w.opt("ram:ClassName", c.name.as_deref());
        w.end();
    }
    for p in &ext.pieces {
        w.start("ram:IndividualTradeProductInstance", &[]);
        w.opt("ram:BatchID", p.batch.as_deref());
        w.opt("ram:SupplierAssignedSerialID", p.serial_number.as_deref());
        w.end();
    }
    if let Some(country) = &item.origin_country {
        w.start("ram:OriginTradeCountry", &[]);
        w.leaf("ram:ID", &[], country);
        w.end();
    }
    if let Some(p) = &ext.manufacturer {
        write_party(w, "ram:ManufacturerTradeParty", p);
    }
    for p in &ext.included_products {
        write_included_product(w, p);
    }
    w.end();

    let price = &l.price;
    let basis = price.base_quantity.map(|q| q.to_string());
    let basis_attrs: Vec<(&str, &str)> = price
        .base_quantity_unit_code
        .as_deref()
        .map(|u| vec![("unitCode", u)])
        .unwrap_or_default();
    w.start("ram:SpecifiedLineTradeAgreement", &[]);
    write_reference(w, "ram:SellerOrderReferencedDocument", &ext.sales_order);
    let order = DocumentReference {
        line_id: l.order_line_reference.clone(),
        ..ext.purchase_order.clone()
    };
    write_reference(w, "ram:BuyerOrderReferencedDocument", [&order]);
    write_reference(w, "ram:QuotationReferencedDocument", &ext.quotation);
    write_reference(w, "ram:ContractReferencedDocument", &ext.contract);
    write_reference(w, "ram:AdditionalReferencedDocument", &ext.other_documents);
    // CII carries BT-147 inside the gross price, so a discount without a
    // gross price (BT-148) has no place here.
    if let Some(gross) = price.gross_price {
        w.start("ram:GrossPriceProductTradePrice", &[]);
        w.leaf("ram:ChargeAmount", &[], &gross.to_string());
        if let Some(b) = &basis {
            w.leaf("ram:BasisQuantity", &basis_attrs, b);
        }
        for (charge, a) in &ext.price_adjustments {
            write_line_allowance_charge(w, a, *charge);
        }
        if let Some(amount) = price.discount
            && ext.price_adjustments.is_empty()
        {
            let discount = LineAllowanceCharge {
                amount,
                ..LineAllowanceCharge::default()
            };
            write_line_allowance_charge(w, &discount, false);
        }
        w.end();
    }
    if let Some(net) = price.net_price {
        w.start("ram:NetPriceProductTradePrice", &[]);
        w.leaf("ram:ChargeAmount", &[], &net.to_string());
        if let Some(b) = &basis {
            w.leaf("ram:BasisQuantity", &basis_attrs, b);
        }
        w.end();
    }
    write_reference(
        w,
        "ram:UltimateCustomerOrderReferencedDocument",
        &ext.ultimate_customer_orders,
    );
    w.end();

    w.start("ram:SpecifiedLineTradeDelivery", &[]);
    if let Some(q) = l.quantity {
        let unit = [("unitCode", l.unit_code.as_str())];
        let unit = if l.unit_code.is_empty() {
            &[][..]
        } else {
            &unit
        };
        w.leaf("ram:BilledQuantity", unit, &q.to_string());
    }
    quantity(
        w,
        "ram:ChargeFreeQuantity",
        ext.charge_free_quantity.as_ref(),
    );
    quantity(w, "ram:PackageQuantity", ext.package_quantity.as_ref());
    quantity(
        w,
        "ram:PerPackageUnitQuantity",
        ext.per_package_quantity.as_ref(),
    );
    if let Some(p) = &ext.ship_to {
        write_party(w, "ram:ShipToTradeParty", p);
    }
    if let Some(p) = &ext.ultimate_ship_to {
        write_party(w, "ram:UltimateShipToTradeParty", p);
    }
    if let Some(d) = ext.delivery_date {
        w.start("ram:ActualDeliverySupplyChainEvent", &[]);
        date_time(w, "ram:OccurrenceDateTime", d);
        w.end();
    }
    write_reference(
        w,
        "ram:DespatchAdviceReferencedDocument",
        &ext.despatch_advice,
    );
    write_reference(
        w,
        "ram:ReceivingAdviceReferencedDocument",
        &ext.receiving_advice,
    );
    write_reference(w, "ram:DeliveryNoteReferencedDocument", &ext.delivery_note);
    w.end();

    w.start("ram:SpecifiedLineTradeSettlement", &[]);
    if l.vat != LineVat::default() {
        w.start("ram:ApplicableTradeTax", &[]);
        w.leaf("ram:TypeCode", &[], "VAT");
        w.opt("ram:ExemptionReason", ext.exemption_reason.as_deref());
        w.leaf("ram:CategoryCode", &[], &l.vat.category_code);
        w.opt(
            "ram:ExemptionReasonCode",
            ext.exemption_reason_code.as_deref(),
        );
        amount(w, "ram:RateApplicablePercent", l.vat.rate.as_ref());
        w.end();
    }
    if let Some(p) = &l.period {
        write_period(w, p);
    }
    for (ac, charge) in l
        .allowances
        .iter()
        .map(|a| (a, false))
        .chain(l.charges.iter().map(|c| (c, true)))
    {
        w.start("ram:SpecifiedTradeAllowanceCharge", &[]);
        line_allowance_charge_content(w, ac, charge);
        w.end();
    }
    if l.net_amount.is_some() || ext.allowance_charge_total.is_some() {
        w.start("ram:SpecifiedTradeSettlementLineMonetarySummation", &[]);
        amount(w, "ram:LineTotalAmount", l.net_amount.as_ref());
        amount(
            w,
            "ram:TotalAllowanceChargeAmount",
            ext.allowance_charge_total.as_ref(),
        );
        w.end();
    }
    write_reference(w, "ram:InvoiceReferencedDocument", &ext.preceding_invoices);
    if let Some(id) = &l.object_identifier {
        w.start("ram:AdditionalReferencedDocument", &[]);
        w.leaf("ram:IssuerAssignedID", &[], &id.value);
        w.leaf("ram:TypeCode", &[], "130");
        w.opt("ram:ReferenceTypeCode", id.scheme.as_deref());
        w.end();
    }
    if let Some(r) = &l.buyer_accounting_reference {
        w.start("ram:ReceivableSpecifiedTradeAccountingAccount", &[]);
        w.leaf("ram:ID", &[], r);
        w.end();
    }
    w.end();

    w.end();
    for sub in &l.sub_lines {
        write_line(w, sub, Some(&l.id));
    }
}

fn write_line_allowance_charge(w: &mut Writer, ac: &LineAllowanceCharge, charge: bool) {
    w.start("ram:AppliedTradeAllowanceCharge", &[]);
    line_allowance_charge_content(w, ac, charge);
    w.end();
}

fn line_allowance_charge_content(w: &mut Writer, ac: &LineAllowanceCharge, charge: bool) {
    indicator_el(w, charge);
    amount(w, "ram:CalculationPercent", ac.percentage.as_ref());
    amount(w, "ram:BasisAmount", ac.base_amount.as_ref());
    w.leaf("ram:ActualAmount", &[], &ac.amount.to_string());
    w.opt("ram:ReasonCode", ac.reason_code.as_deref());
    w.opt("ram:Reason", ac.reason.as_deref());
}

fn indicator_el(w: &mut Writer, charge: bool) {
    w.start("ram:ChargeIndicator", &[]);
    w.leaf("udt:Indicator", &[], if charge { "true" } else { "false" });
    w.end();
}

fn scheme_attr<'a>(name: &'a str, id: &'a Identifier) -> Vec<(&'a str, &'a str)> {
    id.scheme
        .as_deref()
        .map(|s| vec![(name, s)])
        .unwrap_or_default()
}

fn write_period(w: &mut Writer, p: &Period) {
    w.start("ram:BillingSpecifiedPeriod", &[]);
    if let Some(d) = p.start {
        date_time(w, "ram:StartDateTime", d);
    }
    if let Some(d) = p.end {
        date_time(w, "ram:EndDateTime", d);
    }
    w.end();
}

/// A reference of EN 16931, which is a number, with its EXTENDED date.
fn issuer_ref(w: &mut Writer, name: &str, id: Option<&str>, date: Option<Date>) {
    let reference = DocumentReference {
        id: id.map(str::to_owned),
        date,
        ..DocumentReference::default()
    };
    write_reference(w, name, [&reference]);
}

/// `ram:ID` for an identifier without scheme, `ram:GlobalID` with one.
fn write_party_id(w: &mut Writer, id: &Identifier) {
    match &id.scheme {
        Some(s) => w.leaf("ram:GlobalID", &[("schemeID", s)], &id.value),
        None => w.leaf("ram:ID", &[], &id.value),
    }
}

/// Schema order: every `ram:ID` before every `ram:GlobalID`.
fn write_party_ids(w: &mut Writer, ids: &[Identifier]) {
    for id in ids.iter().filter(|i| i.scheme.is_none()) {
        write_party_id(w, id);
    }
    for id in ids.iter().filter(|i| i.scheme.is_some()) {
        write_party_id(w, id);
    }
}

/// References in schema order, without those that say nothing.
fn write_reference<'a>(
    w: &mut Writer,
    name: &str,
    references: impl IntoIterator<Item = &'a DocumentReference>,
) {
    for r in references {
        if *r == DocumentReference::default() {
            continue;
        }
        w.start(name, &[]);
        w.opt("ram:IssuerAssignedID", r.id.as_deref());
        w.opt("ram:URIID", r.uri.as_deref());
        w.opt("ram:LineID", r.line_id.as_deref());
        w.opt("ram:TypeCode", r.type_code.as_deref());
        w.opt("ram:Name", r.name.as_deref());
        w.opt("ram:ReferenceTypeCode", r.reference_type_code.as_deref());
        if let Some(d) = r.date {
            formatted_date(w, "ram:FormattedIssueDateTime", d);
        }
        w.end();
    }
}

fn formatted_date(w: &mut Writer, name: &str, d: Date) {
    w.start(name, &[]);
    w.leaf("qdt:DateTimeString", &[("format", "102")], &date_102(d));
    w.end();
}

fn quantity(w: &mut Writer, name: &str, q: Option<&Quantity>) {
    if let Some(q) = q {
        let unit: Vec<_> = q.unit_code.iter().map(|u| ("unitCode", &**u)).collect();
        w.leaf(name, &unit, &q.value.to_string());
    }
}

fn write_included_vat(w: &mut Writer, name: &str, v: &IncludedVat) {
    w.start(name, &[]);
    amount(w, "ram:CalculatedAmount", v.amount.as_ref());
    w.leaf("ram:TypeCode", &[], "VAT");
    w.opt("ram:ExemptionReason", v.exemption_reason.as_deref());
    w.leaf("ram:CategoryCode", &[], &v.category_code);
    w.opt(
        "ram:ExemptionReasonCode",
        v.exemption_reason_code.as_deref(),
    );
    amount(w, "ram:RateApplicablePercent", v.rate.as_ref());
    w.end();
}

fn write_included_product(w: &mut Writer, p: &IncludedProduct) {
    w.start("ram:IncludedReferencedProduct", &[]);
    for id in &p.standard_identifiers {
        w.leaf("ram:GlobalID", &scheme_attr("schemeID", id), &id.value);
    }
    w.opt("ram:SellerAssignedID", p.sellers_identifier.as_deref());
    w.opt("ram:BuyerAssignedID", p.buyers_identifier.as_deref());
    w.opt("ram:IndustryAssignedID", p.industry_identifier.as_deref());
    w.leaf("ram:Name", &[], &p.name);
    w.opt("ram:Description", p.description.as_deref());
    quantity(w, "ram:UnitQuantity", p.quantity.as_ref());
    w.end();
}

fn write_terms(w: &mut Writer, t: &PaymentTerms, mandate: Option<&str>) {
    w.start("ram:SpecifiedTradePaymentTerms", &[]);
    w.opt(
        "ram:Description",
        t.description.as_deref().map(payment_terms).as_deref(),
    );
    if let Some(d) = t.due_date {
        date_time(w, "ram:DueDateDateTime", d);
    }
    w.opt("ram:DirectDebitMandateID", mandate);
    amount(w, "ram:PartialPaymentAmount", t.partial_amount.as_ref());
    for (name, total, condition) in [
        (
            "ram:ApplicableTradePaymentPenaltyTerms",
            "ram:ActualPenaltyAmount",
            &t.penalty,
        ),
        (
            "ram:ApplicableTradePaymentDiscountTerms",
            "ram:ActualDiscountAmount",
            &t.discount,
        ),
    ] {
        let Some(c) = condition else { continue };
        w.start(name, &[]);
        if let Some(d) = c.base_date {
            date_time(w, "ram:BasisDateTime", d);
        }
        quantity(w, "ram:BasisPeriodMeasure", c.period.as_ref());
        amount(w, "ram:BasisAmount", c.base_amount.as_ref());
        amount(w, "ram:CalculationPercent", c.percentage.as_ref());
        amount(w, total, c.amount.as_ref());
        w.end();
    }
    w.end();
}

fn write_roles(w: &mut Writer, ext: &Extended, roles: &[PartyRole]) {
    for role in roles {
        if let Some((_, p)) = ext.parties.iter().find(|(r, _)| r == role) {
            write_party(w, role.element(), p);
        }
    }
}

fn write_party(w: &mut Writer, element: &str, p: &Party) {
    w.start(element, &[]);
    write_party_ids(w, &p.identifiers);
    // EN 16931 requires the name of these two.
    let required = matches!(element, "ram:SellerTradeParty" | "ram:PayeeTradeParty");
    if required || !p.name.is_empty() {
        w.leaf("ram:Name", &[], &p.name);
    }
    w.opt("ram:Description", p.additional_legal_information.as_deref());
    legal_organization(
        w,
        p.legal_registration_identifier.as_ref(),
        p.trading_name.as_deref(),
    );
    if let Some(c) = &p.contact {
        write_contact(w, c);
    }
    if let Some(a) = &p.address {
        write_address(w, a);
    }
    electronic_address(w, p.electronic_address.as_ref());
    tax_registrations(
        w,
        &[
            ("VA", p.vat_identifier.as_deref()),
            ("FC", p.tax_registration_identifier.as_deref()),
        ],
    );
    w.end();
}

fn write_agreement(w: &mut Writer, inv: &Invoice) {
    w.start("ram:ApplicableHeaderTradeAgreement", &[]);
    w.opt("ram:BuyerReference", inv.buyer_reference.as_deref());

    write_party(w, "ram:SellerTradeParty", &inv.seller);

    let b = &inv.buyer;
    w.start("ram:BuyerTradeParty", &[]);
    write_party_ids(w, &b.identifiers);
    w.leaf("ram:Name", &[], &b.name);
    legal_organization(
        w,
        b.legal_registration_identifier.as_ref(),
        b.trading_name.as_deref(),
    );
    if let Some(c) = &b.contact {
        write_contact(w, c);
    }
    if let Some(a) = &b.address {
        write_address(w, a);
    }
    electronic_address(w, b.electronic_address.as_ref());
    tax_registrations(w, &[("VA", b.vat_identifier.as_deref())]);
    w.end();

    let ext = &inv.extended;
    write_roles(
        w,
        ext,
        &[PartyRole::SalesAgent, PartyRole::BuyerTaxRepresentative],
    );
    if let Some(t) = &inv.tax_representative {
        w.start("ram:SellerTaxRepresentativeTradeParty", &[]);
        w.leaf("ram:Name", &[], &t.name);
        write_address(w, &t.address);
        tax_registrations(w, &[("VA", Some(&t.vat_identifier))]);
        w.end();
    }

    write_roles(w, ext, &[PartyRole::ProductEndUser]);
    issuer_ref(
        w,
        "ram:SellerOrderReferencedDocument",
        inv.sales_order_reference.as_deref(),
        ext.sales_order_date,
    );
    issuer_ref(
        w,
        "ram:BuyerOrderReferencedDocument",
        inv.purchase_order_reference.as_deref(),
        ext.purchase_order_date,
    );
    write_reference(w, "ram:QuotationReferencedDocument", &ext.quotation);
    issuer_ref(
        w,
        "ram:ContractReferencedDocument",
        inv.contract_reference.as_deref(),
        ext.contract_date,
    );
    for d in &inv.additional_documents {
        w.start("ram:AdditionalReferencedDocument", &[]);
        w.leaf("ram:IssuerAssignedID", &[], &d.reference);
        w.opt("ram:URIID", d.external_location.as_deref());
        w.leaf("ram:TypeCode", &[], "916");
        w.opt("ram:Name", d.description.as_deref());
        if let Some(a) = &d.attachment {
            w.leaf(
                "ram:AttachmentBinaryObject",
                &[("mimeCode", &a.mime_code), ("filename", &a.filename)],
                &BASE64.encode(&a.content),
            );
        }
        w.end();
    }
    if let Some(t) = &inv.tender_or_lot_reference {
        w.start("ram:AdditionalReferencedDocument", &[]);
        w.leaf("ram:IssuerAssignedID", &[], t);
        w.leaf("ram:TypeCode", &[], "50");
        w.end();
    }
    if let Some(id) = &inv.invoiced_object_identifier {
        w.start("ram:AdditionalReferencedDocument", &[]);
        w.leaf("ram:IssuerAssignedID", &[], &id.value);
        w.leaf("ram:TypeCode", &[], "130");
        w.opt("ram:ReferenceTypeCode", id.scheme.as_deref());
        w.end();
    }
    write_reference(w, "ram:AdditionalReferencedDocument", &ext.other_documents);
    write_roles(w, ext, &[PartyRole::BuyerAgent]);
    if let Some(p) = &inv.project_reference {
        w.start("ram:SpecifiedProcuringProject", &[]);
        w.leaf("ram:ID", &[], p);
        // The project name is mandatory in CII but not part of EN 16931.
        w.leaf("ram:Name", &[], "Project reference");
        w.end();
    }
    write_reference(
        w,
        "ram:UltimateCustomerOrderReferencedDocument",
        &ext.ultimate_customer_orders,
    );
    w.end();
}

fn legal_organization(w: &mut Writer, id: Option<&Identifier>, trading_name: Option<&str>) {
    if id.is_none() && trading_name.is_none() {
        return;
    }
    w.start("ram:SpecifiedLegalOrganization", &[]);
    if let Some(id) = id {
        w.leaf("ram:ID", &scheme_attr("schemeID", id), &id.value);
    }
    w.opt("ram:TradingBusinessName", trading_name);
    w.end();
}

fn write_contact(w: &mut Writer, c: &Contact) {
    w.start("ram:DefinedTradeContact", &[]);
    w.opt("ram:PersonName", c.name.as_deref());
    w.opt("ram:DepartmentName", c.department.as_deref());
    if let Some(t) = &c.telephone {
        w.start("ram:TelephoneUniversalCommunication", &[]);
        w.leaf("ram:CompleteNumber", &[], t);
        w.end();
    }
    if let Some(e) = &c.email {
        w.start("ram:EmailURIUniversalCommunication", &[]);
        w.leaf("ram:URIID", &[], e);
        w.end();
    }
    w.end();
}

fn write_address(w: &mut Writer, a: &PostalAddress) {
    w.start("ram:PostalTradeAddress", &[]);
    w.opt("ram:PostcodeCode", a.post_code.as_deref());
    w.opt("ram:LineOne", a.line1.as_deref());
    w.opt("ram:LineTwo", a.line2.as_deref());
    w.opt("ram:LineThree", a.line3.as_deref());
    w.opt("ram:CityName", a.city.as_deref());
    w.leaf("ram:CountryID", &[], &a.country_code);
    w.opt(
        "ram:CountrySubDivisionName",
        a.country_subdivision.as_deref(),
    );
    w.end();
}

fn electronic_address(w: &mut Writer, id: Option<&Identifier>) {
    if let Some(id) = id {
        w.start("ram:URIUniversalCommunication", &[]);
        w.leaf("ram:URIID", &scheme_attr("schemeID", id), &id.value);
        w.end();
    }
}

fn tax_registrations(w: &mut Writer, regs: &[(&str, Option<&str>)]) {
    for (scheme, id) in regs {
        if let Some(id) = id {
            w.start("ram:SpecifiedTaxRegistration", &[]);
            w.leaf("ram:ID", &[("schemeID", scheme)], id);
            w.end();
        }
    }
}

fn write_delivery(w: &mut Writer, inv: &Invoice) {
    let ext = &inv.extended;
    w.start("ram:ApplicableHeaderTradeDelivery", &[]);
    let d = inv.delivery.clone().unwrap_or_default();
    let ship_to = Party {
        identifiers: d
            .location_identifier
            .into_iter()
            .chain(ext.ship_to.identifiers.iter().cloned())
            .collect(),
        name: d.party_name.unwrap_or_default(),
        address: d.address,
        ..ext.ship_to.clone()
    };
    if ship_to != Party::default() {
        write_party(w, "ram:ShipToTradeParty", &ship_to);
    }
    write_roles(w, ext, &[PartyRole::UltimateShipTo, PartyRole::ShipFrom]);
    if let Some(date) = d.actual_delivery_date {
        w.start("ram:ActualDeliverySupplyChainEvent", &[]);
        date_time(w, "ram:OccurrenceDateTime", date);
        w.end();
    }
    issuer_ref(
        w,
        "ram:DespatchAdviceReferencedDocument",
        inv.despatch_advice_reference.as_deref(),
        ext.despatch_advice_date,
    );
    issuer_ref(
        w,
        "ram:ReceivingAdviceReferencedDocument",
        inv.receiving_advice_reference.as_deref(),
        ext.receiving_advice_date,
    );
    write_reference(w, "ram:DeliveryNoteReferencedDocument", &ext.delivery_note);
    w.end();
}

fn write_settlement(w: &mut Writer, inv: &Invoice) {
    let pi = inv.payment_instructions.as_ref();
    let dd = pi.and_then(|p| p.direct_debit.as_ref());
    w.start("ram:ApplicableHeaderTradeSettlement", &[]);
    w.opt(
        "ram:CreditorReferenceID",
        dd.and_then(|d| d.creditor_identifier.as_deref()),
    );
    w.opt(
        "ram:PaymentReference",
        pi.and_then(|p| p.remittance_information.as_deref()),
    );
    w.opt("ram:TaxCurrencyCode", inv.tax_currency_code.as_deref());
    w.leaf("ram:InvoiceCurrencyCode", &[], &inv.currency_code);

    let ext = &inv.extended;
    write_roles(w, ext, &[PartyRole::Invoicer, PartyRole::Invoicee]);
    if let Some(p) = &inv.payee {
        let payee = Party {
            identifiers: p
                .identifier
                .iter()
                .chain(&ext.payee.identifiers)
                .cloned()
                .collect(),
            name: p.name.clone(),
            legal_registration_identifier: p.legal_registration_identifier.clone(),
            ..ext.payee.clone()
        };
        write_party(w, "ram:PayeeTradeParty", &payee);
    }
    write_roles(w, ext, &[PartyRole::Payer]);
    if let Some(x) = &ext.tax_currency_exchange {
        w.start("ram:TaxApplicableTradeCurrencyExchange", &[]);
        w.leaf("ram:SourceCurrencyCode", &[], &x.source_currency);
        w.leaf("ram:TargetCurrencyCode", &[], &x.target_currency);
        w.leaf("ram:ConversionRate", &[], &x.rate.to_string());
        if let Some(d) = x.date {
            date_time(w, "ram:ConversionRateDateTime", d);
        }
        w.end();
    }

    if let Some(p) = pi {
        write_payment_means(w, p);
    }

    for (i, v) in inv.vat_breakdown.iter().enumerate() {
        w.start("ram:ApplicableTradeTax", &[]);
        w.leaf("ram:CalculatedAmount", &[], &v.tax_amount.to_string());
        w.leaf("ram:TypeCode", &[], "VAT");
        w.opt("ram:ExemptionReason", v.exemption_reason.as_deref());
        w.leaf("ram:BasisAmount", &[], &v.taxable_amount.to_string());
        amount(w, "ram:LineTotalBasisAmount", v.line_total.as_ref());
        amount(
            w,
            "ram:AllowanceChargeBasisAmount",
            v.allowance_charge_total.as_ref(),
        );
        w.leaf("ram:CategoryCode", &[], &v.category_code);
        w.opt(
            "ram:ExemptionReasonCode",
            v.exemption_reason_code.as_deref(),
        );
        if i == 0 {
            if let Some(d) = inv.tax_point_date {
                w.start("ram:TaxPointDate", &[]);
                w.leaf("udt:DateString", &[("format", "102")], &date_102(d));
                w.end();
            }
            w.opt(
                "ram:DueDateTypeCode",
                inv.tax_point_date_code
                    .as_deref()
                    .map(tax_point_code_to_cii),
            );
        }
        amount(w, "ram:RateApplicablePercent", v.rate.as_ref());
        w.end();
    }

    if let Some(p) = &inv.invoicing_period {
        write_period(w, p);
    }

    for (ac, charge) in inv
        .allowances
        .iter()
        .map(|a| (a, false))
        .chain(inv.charges.iter().map(|c| (c, true)))
    {
        w.start("ram:SpecifiedTradeAllowanceCharge", &[]);
        indicator_el(w, charge);
        amount(w, "ram:CalculationPercent", ac.percentage.as_ref());
        amount(w, "ram:BasisAmount", ac.base_amount.as_ref());
        w.leaf("ram:ActualAmount", &[], &ac.amount.to_string());
        w.opt("ram:ReasonCode", ac.reason_code.as_deref());
        w.opt("ram:Reason", ac.reason.as_deref());
        w.start("ram:CategoryTradeTax", &[]);
        w.leaf("ram:TypeCode", &[], "VAT");
        w.leaf("ram:CategoryCode", &[], &ac.vat_category_code);
        amount(w, "ram:RateApplicablePercent", ac.vat_rate.as_ref());
        w.end();
        w.end();
    }

    let mandate = dd.and_then(|d| d.mandate_reference.as_deref());
    for c in &ext.logistics_charges {
        w.start("ram:SpecifiedLogisticsServiceCharge", &[]);
        w.leaf("ram:Description", &[], &c.description);
        w.leaf("ram:AppliedAmount", &[], &c.amount.to_string());
        for v in &c.vat {
            write_included_vat(w, "ram:AppliedTradeTax", v);
        }
        w.end();
    }
    let en16931 = [PaymentTerms {
        description: inv.payment_terms.clone(),
        due_date: inv.due_date,
        ..PaymentTerms::default()
    }];
    let terms = if !ext.payment_terms.is_empty() {
        &ext.payment_terms[..]
    } else if mandate.is_some() || en16931[0] != PaymentTerms::default() {
        &en16931[..]
    } else {
        &[]
    };
    for (i, t) in terms.iter().enumerate() {
        write_terms(w, t, mandate.filter(|_| i == 0));
    }

    let t = &inv.totals;
    w.start("ram:SpecifiedTradeSettlementHeaderMonetarySummation", &[]);
    amount(w, "ram:LineTotalAmount", t.line_net_total.as_ref());
    amount(w, "ram:ChargeTotalAmount", t.charge_total.as_ref());
    amount(w, "ram:AllowanceTotalAmount", t.allowance_total.as_ref());
    w.leaf(
        "ram:TaxBasisTotalAmount",
        &[],
        &t.total_without_vat.to_string(),
    );
    if let Some(v) = t.vat_total {
        w.leaf(
            "ram:TaxTotalAmount",
            &[("currencyID", &inv.currency_code)],
            &v.to_string(),
        );
    }
    if let Some(v) = t.vat_total_in_tax_currency {
        let currency = inv.tax_currency_code.as_deref().unwrap_or_default();
        w.leaf(
            "ram:TaxTotalAmount",
            &[("currencyID", currency)],
            &v.to_string(),
        );
    }
    amount(w, "ram:RoundingAmount", t.rounding_amount.as_ref());
    w.leaf("ram:GrandTotalAmount", &[], &t.total_with_vat.to_string());
    amount(w, "ram:TotalPrepaidAmount", t.prepaid_amount.as_ref());
    w.leaf("ram:DuePayableAmount", &[], &t.amount_due.to_string());
    w.end();

    for p in &inv.third_party_payments {
        w.start("ram:SpecifiedFinancialAdjustment", &[]);
        w.opt("ram:Reason", p.description.as_deref());
        w.leaf("ram:ActualAmount", &[], &p.amount.to_string());
        w.end();
    }
    for p in &inv.preceding_invoices {
        w.start("ram:InvoiceReferencedDocument", &[]);
        w.leaf("ram:IssuerAssignedID", &[], &p.reference);
        if let Some(d) = p.issue_date {
            formatted_date(w, "ram:FormattedIssueDateTime", d);
        }
        w.end();
    }
    if let Some(r) = &inv.buyer_accounting_reference {
        w.start("ram:ReceivableSpecifiedTradeAccountingAccount", &[]);
        w.leaf("ram:ID", &[], r);
        w.end();
    }
    for p in &ext.advance_payments {
        w.start("ram:SpecifiedAdvancePayment", &[]);
        w.leaf("ram:PaidAmount", &[], &p.amount.to_string());
        if let Some(d) = p.date {
            formatted_date(w, "ram:FormattedReceivedDateTime", d);
        }
        for v in &p.vat {
            write_included_vat(w, "ram:IncludedTradeTax", v);
        }
        write_reference(w, "ram:InvoiceSpecifiedReferencedDocument", &p.invoice);
        w.end();
    }
    w.end();
}

/// BG-16 as one `SpecifiedTradeSettlementPaymentMeans` per credit transfer
/// (at least one when BT-81 is set); the card and debited account go on
/// the first.
fn write_payment_means(w: &mut Writer, p: &PaymentInstructions) {
    let debited = p
        .direct_debit
        .as_ref()
        .and_then(|d| d.debited_account.as_deref());
    let count = p.credit_transfers.len().max(1);
    if p.credit_transfers.is_empty()
        && p.means_code.is_empty()
        && p.means_text.is_none()
        && p.card.is_none()
        && debited.is_none()
    {
        return;
    }
    for i in 0..count {
        w.start("ram:SpecifiedTradeSettlementPaymentMeans", &[]);
        w.leaf("ram:TypeCode", &[], &p.means_code);
        if i == 0 {
            w.opt("ram:Information", p.means_text.as_deref());
            if let Some(c) = &p.card {
                w.start("ram:ApplicableTradeSettlementFinancialCard", &[]);
                w.leaf("ram:ID", &[], &c.primary_account_number);
                w.opt("ram:CardholderName", c.holder_name.as_deref());
                w.end();
            }
            if let Some(d) = debited {
                w.start("ram:PayerPartyDebtorFinancialAccount", &[]);
                w.leaf("ram:IBANID", &[], d);
                w.end();
            }
        } else {
            w.opt("ram:Information", p.means_text.as_deref());
        }
        if let Some(t) = p.credit_transfers.get(i) {
            w.start("ram:PayeePartyCreditorFinancialAccount", &[]);
            if looks_like_iban(&t.account_identifier) {
                w.leaf("ram:IBANID", &[], &t.account_identifier);
            } else {
                w.leaf("ram:ProprietaryID", &[], &t.account_identifier);
            }
            w.opt("ram:AccountName", t.account_name.as_deref());
            w.end();
            if let Some(bic) = &t.service_provider_identifier {
                w.start("ram:PayeeSpecifiedCreditorFinancialInstitution", &[]);
                w.leaf("ram:BICID", &[], bic);
                w.end();
            }
        }
        w.end();
    }
}

/// IBANs go to `ram:IBANID`, anything else to `ram:ProprietaryID`. Only the
/// shape is checked (two letters, two digits); this picks an element, it
/// does not validate.
fn looks_like_iban(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 5
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..4].iter().all(u8::is_ascii_digit)
}
