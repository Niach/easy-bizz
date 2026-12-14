//! The easy-bizz extension runtime and agent authoring kit.
//!
//! easy-bizz ships no POS or vendor connectors: an AI agent writes them on
//! demand, as Rhai intake extensions, against this kit.
//!
//! - **Worker** ([`worker`]): one process per extension run
//!   (`easy-bizz-ext worker`), a Rhai engine with limits on operations, call
//!   depth, string/array/map sizes and wall-clock time, and a host-side
//!   memory watchdog. It has no filesystem, network, environment or clock:
//!   every effect is a JSON-RPC call over stdio to the host.
//! - **Host functions** ([`host::HostSide`]): `intake_put`, the cursor,
//!   `http_fetch` (only to the manifest's origins, through an injected
//!   [`http::HttpTransport`]), `credential` (an opaque handle; the secret
//!   never reaches the script), `hotfolder_list`/`hotfolder_read` (only in a
//!   declared folder slot), `imap_fetch` (only the mailbox a person granted,
//!   read only, through an injected [`mail::MailTransport`]) and `log`, all on top of [`intake::IntakeHost`].
//! - **Helpers** (in the worker): CSV, XML, JSON, ZIP, text, SHA-256,
//!   decimals, dates.
//! - **Spec as data** ([`HOST_API`], `host-api.json`): every function's
//!   name, params, return type, errors, permission and an example; a test
//!   keeps the Rhai registrations equal to it.
//! - **Conformance** ([`conformance`]): `easy-bizz-ext test <dir>`: manifest,
//!   a dry run on recorded fixtures, idempotency, cursor resume after a
//!   crash, permission denials and resource limits, as a JSON report.

pub mod conformance;
mod convert;
pub mod engine;
mod error;
mod helpers;
pub mod host;
pub mod http;
mod limits;
pub mod mail;
pub mod package;
pub mod rpc;
pub mod scaffold;
pub mod worker;

pub use error::{ErrorKind, Failure, FailureKind, HostError};
pub use limits::Limits;

/// The host API spec (`host-api.json`).
pub const HOST_API: &str = include_str!("../host-api.json");
