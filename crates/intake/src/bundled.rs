//! The bundled e-invoice extensions, `upload` and `hotfolder`, and the
//! pipeline stages they need: the validator (pack-de) and an
//! e-invoice recogniser on the einvoice codecs.

use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use einvoice_validate::Verdict;
use pack_de::PackValidator;
use vault::hotfolder::Hotfolder;
use vault::{FieldValue, Fields, Money, SpaceId, SpaceKind, TypeRegistry, Vault};

use crate::error::Result;
use crate::intake::{Intake, IntakeHost, PutOutcome, RunReport};
use crate::manifest::{BUNDLED, Manifest};
use crate::pipeline::{Pipeline, Put, Recognise, Recognition, Validate, Validation};

/// The upload extension's id.
pub const UPLOAD: &str = "easybizz.intake.upload";
/// The hot-folder extension's id.
pub const HOTFOLDER: &str = "easybizz.intake.hotfolder";

/// The bundled manifests, parsed.
///
/// # Panics
///
/// If a shipped manifest is invalid; the crate's tests read them.
#[must_use]
pub fn manifests(types: &TypeRegistry) -> Vec<Manifest> {
    BUNDLED
        .iter()
        .map(|(id, json)| Manifest::parse(json, types).unwrap_or_else(|e| panic!("{id}: {e}")))
        .collect()
}

/// The pipeline with the e-invoice stages.
#[must_use]
pub fn pipeline() -> Pipeline {
    Pipeline {
        validators: vec![Box::new(EInvoiceValidator)],
        recognisers: vec![Box::new(EInvoiceRecogniser), Box::new(PdfRecogniser)],
    }
}

/// Installs the bundled extensions with `home` as their business space.
pub fn install(intake: &mut Intake, home: SpaceId) -> Result<()> {
    for m in manifests(intake.vault().types()) {
        intake.install(m, home)?;
    }
    Ok(())
}

fn is_xml(put: &Put) -> bool {
    put.media_type.ends_with("/xml")
        || put
            .filename
            .as_deref()
            .is_some_and(|f| f.to_ascii_lowercase().ends_with(".xml"))
}

fn einvoice_type(put: &Put) -> bool {
    matches!(
        put.doc_type.as_deref(),
        None | Some("eingangsrechnung" | "ausgangsrechnung")
    )
}

/// The German country pack's validator (XRechnung and the ZUGFeRD profiles,
/// picked by the document's specification identifier), built once.
pub fn validator() -> &'static PackValidator {
    static V: OnceLock<PackValidator> = OnceLock::new();
    V.get_or_init(|| pack_de::pack().auto_validator())
}

/// Validates XML e-invoices with pack-de: a format error rejects (not an
/// e-invoice), rule errors or a profile the pack does not cover go to the
/// inbox, a valid invoice passes.
#[derive(Debug, Default, Clone, Copy)]
pub struct EInvoiceValidator;

impl Validate for EInvoiceValidator {
    fn applies(&self, put: &Put) -> bool {
        is_xml(put) && einvoice_type(put)
    }

    fn validate(&self, put: &Put) -> Validation {
        let report = validator().validate(&put.original);
        match report.verdict {
            Verdict::Valid => Validation::Ok,
            Verdict::NotAnEInvoice => Validation::Reject(format!(
                "not an e-invoice: {}",
                report
                    .format
                    .errors
                    .first()
                    .map_or("format error", |e| e.message.as_str())
            )),
            Verdict::RuleErrors => Validation::Warn(format!(
                "{} business-rule errors",
                report.rules.count(einvoice_validate::Level::Error)
            )),
            Verdict::NotCovered => {
                Validation::Warn("neither XRechnung nor ZUGFeRD: no rules for this profile".into())
            }
            Verdict::Undetermined => Validation::Warn("validation could not finish".into()),
        }
    }
}

fn norm_vat(v: &str) -> String {
    v.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Reads an e-invoice (CII or UBL) and assigns it: the buyer is one of our
/// business spaces → Eingangsrechnung there; the seller is → Ausgangsrechnung;
/// matched by VAT id, then by name. Neither: an Eingangsrechnung for the
/// inbox.
#[derive(Debug, Default, Clone, Copy)]
pub struct EInvoiceRecogniser;

impl Recognise for EInvoiceRecogniser {
    fn recognise(&self, put: &Put, vault: &Vault) -> Option<Recognition> {
        if !is_xml(put) || !einvoice_type(put) {
            return None;
        }
        let doc = match einvoice::read(&put.original) {
            Ok(doc) => doc,
            // Valid XML the model cannot hold (it passed validation with
            // rule errors): keep it, a person completes it in the inbox.
            Err(e) => {
                return Some(Recognition {
                    doc_type: put.doc_type.clone().unwrap_or("eingangsrechnung".into()),
                    space: None,
                    sure: false,
                    reason: Some(format!("could not read the invoice: {e}")),
                    fields: Fields::new(),
                });
            }
        };
        let inv = &doc.invoice;
        let ours = |vat: Option<&String>, name: &str| {
            let vat = vat.map(|v| norm_vat(v));
            vault
                .spaces()
                .filter(|s| s.kind == SpaceKind::Business)
                .find(|s| {
                    vat.as_ref()
                        .is_some_and(|v| s.vat_ids.iter().any(|o| norm_vat(o) == *v))
                })
                .or_else(|| {
                    vault.spaces().find(|s| {
                        s.kind == SpaceKind::Business
                            && !name.trim().is_empty()
                            && s.name.trim().eq_ignore_ascii_case(name.trim())
                    })
                })
                .map(|s| s.id)
        };
        let buyer = ours(inv.buyer.vat_identifier.as_ref(), &inv.buyer.name);
        let seller = ours(inv.seller.vat_identifier.as_ref(), &inv.seller.name);
        let (doc_type, space, reason) = match (put.doc_type.as_deref(), buyer, seller) {
            (Some("ausgangsrechnung") | None, None, Some(s)) => ("ausgangsrechnung", Some(s), None),
            (Some("eingangsrechnung") | None, Some(b), None) => ("eingangsrechnung", Some(b), None),
            (Some(t), _, _) => (t, None, Some("buyer and seller not recognised")),
            (None, Some(_), Some(_)) => (
                "eingangsrechnung",
                None,
                Some("buyer and seller are both ours"),
            ),
            (None, None, None) => ("eingangsrechnung", None, Some("buyer not recognised")),
        };

        let money = |amount| {
            FieldValue::Money(Money {
                amount,
                currency: inv.currency_code.clone(),
            })
        };
        let mut fields = Fields::new();
        let mut set = |k: &str, v: FieldValue| {
            fields.insert(k.to_string(), v);
        };
        set("invoice_number", FieldValue::String(inv.number.clone()));
        set("invoice_date", FieldValue::Date(inv.issue_date));
        set("type_code", FieldValue::String(inv.type_code.clone()));
        if let Some(d) = inv.due_date {
            set("due_date", FieldValue::Date(d));
        }
        if doc_type == "ausgangsrechnung" {
            set("buyer_name", FieldValue::String(inv.buyer.name.clone()));
        } else {
            set("seller_name", FieldValue::String(inv.seller.name.clone()));
        }
        if let Some(v) = &inv.seller.vat_identifier {
            set("seller_vat_id", FieldValue::String(v.clone()));
        }
        if let Some(v) = &inv.buyer.vat_identifier {
            set("buyer_vat_id", FieldValue::String(v.clone()));
        }
        if doc_type == "eingangsrechnung"
            && let Some(pay) = &inv.payment_instructions
        {
            // One that is no IBAN (another country's account) stays out.
            let mut accounts = pay.credit_transfers.iter();
            let iban = accounts.find_map(|t| vault::doctype::normalise_iban(&t.account_identifier));
            if let Some(iban) = iban {
                set("seller_iban", FieldValue::Iban(iban));
            }
            if let Some(text) = &pay.remittance_information {
                let words: Vec<&str> = text.split_whitespace().collect();
                set("payment_reference", FieldValue::String(words.join(" ")));
            }
        }
        set("net_total", money(inv.totals.total_without_vat));
        if let Some(v) = inv.totals.vat_total {
            set("vat_total", money(v));
        }
        set("gross_total", money(inv.totals.total_with_vat));
        set("amount_due", money(inv.totals.amount_due));
        set(
            "format",
            FieldValue::String(doc.detected.specification_identifier.clone()),
        );
        Some(Recognition {
            doc_type: doc_type.into(),
            space,
            sure: reason.is_none(),
            reason: reason.map(Into::into),
            fields,
        })
    }
}

/// A PDF invoice whose fields nothing has read (no embedded invoice data, or
/// a source that only delivers files): kept for a person to complete.
#[derive(Debug, Default, Clone, Copy)]
pub struct PdfRecogniser;

impl Recognise for PdfRecogniser {
    fn recognise(&self, put: &Put, vault: &Vault) -> Option<Recognition> {
        let doc_type = put.doc_type.as_deref()?;
        if put.media_type != "application/pdf" || !einvoice_type(put) {
            return None;
        }
        let complete = vault
            .types()
            .get(doc_type)?
            .check_required(&put.fields)
            .is_ok();
        (!complete).then(|| Recognition {
            doc_type: doc_type.into(),
            space: None,
            sure: false,
            reason: Some("a PDF without readable invoice data".into()),
            fields: Fields::new(),
        })
    }
}

fn content_ref(bytes: &[u8]) -> String {
    format!("sha256:{}", vault::Sha256::of(bytes))
}

fn media_type(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    if name.ends_with(".xml") {
        "application/xml"
    } else if name.ends_with(".pdf") {
        "application/pdf"
    } else {
        "application/octet-stream"
    }
}

/// The upload extension: a file a person picked. Its `source_ref` is the
/// content hash, so uploading the same file twice is a no-op.
pub fn upload(intake: &mut Intake, bytes: Vec<u8>, filename: &str) -> Result<PutOutcome> {
    intake.put(
        UPLOAD,
        Put {
            source_ref: content_ref(&bytes),
            original: bytes,
            doc_type: None,
            fields: Fields::new(),
            media_type: media_type(filename).into(),
            filename: Some(filename.into()),
            posting: None,
        },
    )
}

/// The hot-folder extension: one run over the folder. Files are taken
/// oldest first; the cursor is `<modified ns>|<name>` of the last file put,
/// so the next run starts after it. The `source_ref` is the content hash,
/// so a file dropped again (or renamed) is a no-op. Files stay where they
/// are.
pub fn run_hotfolder(intake: &mut Intake, folder: &dyn Hotfolder) -> Result<RunReport> {
    let mut run = intake.run(HOTFOLDER)?;
    let after = run.cursor()?;
    for item in folder.scan()? {
        let ns = item
            .modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let key = format!("{ns:032}|{}", item.name);
        if after.as_ref().is_some_and(|a| key <= *a) {
            continue;
        }
        let bytes = item.read()?;
        run.put(Put {
            source_ref: content_ref(&bytes),
            original: bytes,
            doc_type: None,
            fields: Fields::new(),
            media_type: media_type(&item.name).into(),
            filename: Some(item.name.clone()),
            posting: None,
        })?;
        run.set_cursor(&key)?;
    }
    Ok(run.finish())
}
