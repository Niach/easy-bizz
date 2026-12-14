//! The DATEV handover, stage 1: files for the tax adviser, no
//! DATEV Marktplatz partnership.
//!
//! - [`buchungsstapel::write`]: a [`accounting::Buchungsstapel`] as an EXTF
//!   Buchungsstapel (header version 700, category 21, format version 13),
//!   with Beleglinks `BEDI "<GUID>"` to the vault documents and
//!   Generalumkehr for Storno postings.
//! - [`master::debitoren_kreditoren`] and [`master::kontenbeschriftungen`]:
//!   master data (categories 16 version 5 and 20 version 3).
//! - [`package::write`]: the Beleg-ZIP for the DATEV XML-Schnittstelle
//!   online, `document.xml` 6.0 with the same GUIDs; documents come in
//!   through [`DocumentSource`].
//! - [`validate`]: checks any DATEV-Format file and any document package
//!   against DATEV's published format, and the Beleglinks of a batch
//!   against its package.
//!
//! The field specifications are data (`spec/*.json`, see [`spec`]), each
//! with its sources; `spec/README.md` lists what could not be verified.
//! Every file is Windows-1252 with CR/LF, `;` separators and quoted text
//! fields with inner quotes doubled ([`csv`]).

pub mod beleglink;
pub mod buchungsstapel;
pub mod csv;
pub mod export;
pub mod master;
pub mod package;
pub mod spec;
pub mod validate;
pub mod zip;

pub use export::{ExportError, ExportWarning, ExtfFile, Settings};
pub use master::AccountLabel;
pub use package::{BelegPackage, DocumentFile, DocumentSource, PackageSettings, Repository};
pub use spec::Format;
pub use validate::{
    Finding, Report, Severity, check_beleglinks, validate_document_xml, validate_extf,
    validate_package,
};
