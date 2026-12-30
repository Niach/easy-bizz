//! The line to the bank.

use std::future::Future;
use std::io::Read;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use fints_client::transport::{BoxFuture, Transport};
use fints_client::{FinTSError, TransportKind};

use crate::guard;

/// More than years of transactions.
const LARGEST: u64 = 32 << 20;

/// Carries one message to the bank and brings the answer.
pub trait Line: Send + Sync {
    /// The answer to `message`, both as the protocol has them.
    ///
    /// # Errors
    /// The bank cannot be reached. The text must not hold the message: it
    /// has the PIN in it.
    fn send(&self, url: &str, message: &[u8]) -> Result<Vec<u8>, NoAnswer>;
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoAnswer {
    /// Nothing came, or not in time.
    Unreachable,
    /// The server has another certificate than it should.
    Untrusted,
    /// It answered with this HTTP status.
    Status(u16),
}

/// HTTPS to the address of the bank, no redirects.
pub struct Https(ureq::Agent);

impl Default for Https {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent("easy-bizz")
            .build();
        Self(config.into())
    }
}

impl Line for Https {
    fn send(&self, url: &str, message: &[u8]) -> Result<Vec<u8>, NoAnswer> {
        let post = self.0.post(url).header("Content-Type", "text/plain");
        let mut answer = post.send(BASE64.encode(message)).map_err(|e| match e {
            ureq::Error::Rustls(_) | ureq::Error::Tls(_) => NoAnswer::Untrusted,
            _ => NoAnswer::Unreachable,
        })?;
        let status = answer.status().as_u16();
        if status != 200 {
            return Err(NoAnswer::Status(status));
        }
        let mut body = Vec::new();
        let read = answer.body_mut().as_reader().take(LARGEST);
        { read }
            .read_to_end(&mut body)
            .map_err(|_| NoAnswer::Unreachable)?;
        body.retain(|b| !b.is_ascii_whitespace());
        BASE64.decode(&body).map_err(|_| NoAnswer::Unreachable)
    }
}

/// The only way out: reading passes, everything else stops here.
pub(crate) struct ReadOnly(pub Arc<dyn Line>);

impl Transport for ReadOnly {
    fn send<'a>(
        &'a self,
        url: &'a str,
        message: &'a [u8],
    ) -> BoxFuture<'a, fints_client::Result<Vec<u8>>> {
        Box::pin(async move {
            if guard::only_reads(message).is_err() {
                return Err(FinTSError::Internal(
                    "held back: not a reading message".into(),
                ));
            }
            self.0.send(url, message).map_err(|e| match e {
                NoAnswer::Unreachable => FinTSError::Timeout,
                NoAnswer::Untrusted => FinTSError::transport(TransportKind::Tls, "certificate"),
                NoAnswer::Status(status) => FinTSError::Http {
                    status,
                    message: String::new(),
                },
            })
        })
    }
}

/// Runs what the library calls asynchronous. It waits for nothing but the
/// line, and that one blocks.
pub(crate) fn now<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        std::thread::yield_now();
    }
}
