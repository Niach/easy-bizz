//! Resource limits of one run.

use serde::{Deserialize, Serialize};

/// What one run may use. The defaults are `host-api.json`'s `limits`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Rhai operations (roughly: expressions evaluated).
    pub max_operations: u64,
    /// Nested function calls.
    pub max_call_depth: usize,
    /// Nesting of expressions (and of statements in functions).
    pub max_expr_depth: usize,
    /// Bytes in one string.
    pub max_string_bytes: usize,
    /// Items in one array, bytes in one blob.
    pub max_array_len: usize,
    /// Entries in one map.
    pub max_map_len: usize,
    /// Wall-clock time of the run, host calls included.
    pub timeout_ms: u64,
    /// Resident memory of the worker process.
    pub max_memory_mb: u64,
    /// Bytes of one HTTP response body.
    pub max_http_body_bytes: usize,
    /// Bytes of one hot-folder file.
    pub max_file_bytes: usize,
    /// Uncompressed bytes of one ZIP entry.
    pub max_zip_entry_bytes: usize,
    /// Messages one `imap_fetch` returns.
    pub max_mail_messages: usize,
    /// Bytes of one mail message, as the server stores it.
    pub max_mail_message_bytes: usize,
    /// Decoded bytes of one mail attachment.
    pub max_mail_attachment_bytes: usize,
    /// Decoded attachment bytes after which one `imap_fetch` starts no
    /// further message.
    pub max_mail_batch_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_operations: 50_000_000,
            max_call_depth: 64,
            max_expr_depth: 64,
            max_string_bytes: 16 << 20,
            max_array_len: 64 << 20,
            max_map_len: 100_000,
            timeout_ms: 60_000,
            max_memory_mb: 512,
            max_http_body_bytes: 32 << 20,
            max_file_bytes: 64 << 20,
            max_zip_entry_bytes: 64 << 20,
            max_mail_messages: 50,
            max_mail_message_bytes: 40 << 20,
            max_mail_attachment_bytes: 16 << 20,
            max_mail_batch_bytes: 16 << 20,
        }
    }
}
