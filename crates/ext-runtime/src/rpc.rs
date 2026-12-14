//! The worker protocol: JSON-RPC 2.0, one message per line over stdio.
//!
//! 1. The host sends `run` (id 0) with a [`Job`].
//! 2. While the script runs, the worker sends a request per host function
//!    call (ids from 1; method = the function name, params = its arguments
//!    as JSON) and waits for the host's response; `log` is a notification
//!    (no id, no response).
//! 3. The worker answers `run` with a [`Done`] result, or an error whose
//!    `data` is a [`crate::Failure`].
//!
//! Host errors travel as JSON-RPC errors with code [`HOST_ERROR`] and the
//! [`crate::HostError`] as `data`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Limits;

/// The JSON-RPC error code of a host error.
pub const HOST_ERROR: i64 = -32000;
/// The JSON-RPC error code of a failed run.
pub const RUN_FAILED: i64 = -32001;
/// The id of the `run` request.
pub const RUN_ID: u64 = 0;
/// The longest line either side accepts.
pub const MAX_LINE: usize = 256 << 20;

/// One JSON-RPC message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Always `2.0`.
    pub jsonrpc: String,
    /// The request id; absent on a notification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// A request's method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// A request's params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// A response's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// A response's error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// A JSON-RPC error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// The code.
    pub code: i64,
    /// The message.
    pub message: String,
    /// Details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Message {
    fn empty(id: Option<u64>) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            method: None,
            params: None,
            result: None,
            error: None,
        }
    }

    /// A request.
    #[must_use]
    pub fn request(id: u64, method: &str, params: Value) -> Self {
        Self {
            method: Some(method.into()),
            params: Some(params),
            ..Self::empty(Some(id))
        }
    }

    /// A notification.
    #[must_use]
    pub fn notification(method: &str, params: Value) -> Self {
        Self {
            method: Some(method.into()),
            params: Some(params),
            ..Self::empty(None)
        }
    }

    /// A success response.
    #[must_use]
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            result: Some(result),
            ..Self::empty(Some(id))
        }
    }

    /// An error response.
    #[must_use]
    pub fn err(id: u64, code: i64, message: String, data: Option<Value>) -> Self {
        Self {
            error: Some(RpcError {
                code,
                message,
                data,
            }),
            ..Self::empty(Some(id))
        }
    }

    /// The message as one line (with the newline).
    #[must_use]
    pub fn line(&self) -> String {
        let mut s = serde_json::to_string(self).unwrap_or_default();
        s.push('\n');
        s
    }
}

/// What the worker runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// The script source.
    pub script: String,
    /// Its file name, for error positions.
    pub entry: String,
    /// The `ctx` passed to `fn run(ctx)`.
    pub context: Value,
    /// The limits.
    pub limits: Limits,
}

/// A finished run, as the worker reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Done {
    /// What `run` returned.
    pub value: Value,
    /// Operations used.
    pub operations: u64,
}
