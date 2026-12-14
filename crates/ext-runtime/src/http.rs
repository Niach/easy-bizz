//! The HTTP transport behind `http_fetch`: injected, so tests and the
//! conformance runner use recorded responses and only a real run reaches
//! the network.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A request, after the host checked the origin and put the secrets in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// GET, POST, …
    pub method: String,
    /// The URL.
    pub url: String,
    /// Headers, names lower case.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Option<Vec<u8>>,
    /// The timeout.
    pub timeout: Duration,
}

/// A response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// Headers, names lower case.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

/// Why a request failed before a status arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// DNS, TLS, connection, timeout; no recording.
    Failed(String),
    /// The body is larger than allowed.
    TooLarge,
}

/// Sends requests.
pub trait HttpTransport {
    /// Sends one request; reads at most `max_body` bytes of the response.
    fn fetch(&mut self, req: &HttpRequest, max_body: usize)
    -> Result<HttpResponse, TransportError>;
}

/// No network at all.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoNetwork;

impl HttpTransport for NoNetwork {
    fn fetch(&mut self, req: &HttpRequest, _: usize) -> Result<HttpResponse, TransportError> {
        Err(TransportError::Failed(format!(
            "no network in this run ({} {})",
            req.method, req.url
        )))
    }
}

/// The real network: a blocking HTTPS client (ureq, rustls) that follows
/// no redirects, so every hop is checked against the manifest again.
pub struct NetTransport {
    agent: ureq::Agent,
}

impl Default for NetTransport {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .https_only(true)
            .user_agent(concat!("easy-bizz-ext/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { agent }
    }
}

impl HttpTransport for NetTransport {
    fn fetch(
        &mut self,
        req: &HttpRequest,
        max_body: usize,
    ) -> Result<HttpResponse, TransportError> {
        let failed = |e: &dyn std::fmt::Display| TransportError::Failed(e.to_string());
        let mut b = ureq::http::Request::builder()
            .method(req.method.as_str())
            .uri(req.url.as_str());
        for (k, v) in &req.headers {
            b = b.header(k.as_str(), v.as_str());
        }
        let request = b
            .body(req.body.clone().unwrap_or_default())
            .map_err(|e| failed(&e))?;
        let config = self
            .agent
            .configure_request(request)
            .timeout_global(Some(req.timeout))
            .build();
        let mut resp = self.agent.run(config).map_err(|e| failed(&e))?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_ascii_lowercase(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        let mut body = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(max_body as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|e| failed(&e))?;
        if body.len() > max_body {
            return Err(TransportError::TooLarge);
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// One recorded exchange: `fixtures/http/*.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exchange {
    /// What the script must send.
    pub request: RecordedRequest,
    /// What it gets back.
    pub response: RecordedResponse,
}

/// The request side of a recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedRequest {
    /// The method (default GET).
    #[serde(default = "get")]
    pub method: String,
    /// The URL.
    pub url: String,
    /// `exact` (default) or `path` (ignore the query string).
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub matching: Option<String>,
    /// Headers the request must carry (names case-insensitive); a value may
    /// contain `{{credential:<slot>}}`, the test credential of the slot.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

fn get() -> String {
    "GET".into()
}

/// The response side of a recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedResponse {
    /// The status (default 200).
    #[serde(default = "ok")]
    pub status: u16,
    /// Headers.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The body as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Or as JSON (sent compact).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<serde_json::Value>,
    /// Or a file next to the recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_file: Option<String>,
}

fn ok() -> u16 {
    200
}

/// Recorded responses: the transport of tests and the conformance runner.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    exchanges: Vec<(Exchange, Vec<u8>)>,
    credentials: BTreeMap<String, String>,
    /// Requests no recording matched.
    pub unmatched: Vec<String>,
    /// Requests served.
    pub served: usize,
}

impl Recorded {
    /// Recordings, with the test credentials their headers may name.
    #[must_use]
    pub fn new(exchanges: Vec<Exchange>, credentials: BTreeMap<String, String>) -> Self {
        let exchanges = exchanges
            .into_iter()
            .map(|e| {
                let body = match (&e.response.json, &e.response.body) {
                    (Some(j), _) => j.to_string().into_bytes(),
                    (None, Some(b)) => b.clone().into_bytes(),
                    (None, None) => Vec::new(),
                };
                (e, body)
            })
            .collect();
        Self {
            exchanges,
            credentials,
            unmatched: Vec::new(),
            served: 0,
        }
    }

    /// Loads `dir/*.json` (sorted by name); `body_file` is relative to `dir`.
    pub fn load(dir: &Path, credentials: BTreeMap<String, String>) -> Result<Self, String> {
        let mut out = Self::new(Vec::new(), credentials);
        if !dir.is_dir() {
            return Ok(out);
        }
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for p in paths {
            let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let e: Exchange =
                serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
            let body = match (&e.response.json, &e.response.body, &e.response.body_file) {
                (Some(j), _, _) => j.to_string().into_bytes(),
                (None, Some(b), _) => b.clone().into_bytes(),
                (None, None, Some(f)) => {
                    if f.contains("..") || Path::new(f).is_absolute() {
                        return Err(format!("{}: body_file must stay in http/", p.display()));
                    }
                    std::fs::read(dir.join(f)).map_err(|e| format!("{}: {f}: {e}", p.display()))?
                }
                (None, None, None) => Vec::new(),
            };
            out.exchanges.push((e, body));
        }
        Ok(out)
    }

    /// How many recordings there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.exchanges.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.exchanges.is_empty()
    }

    fn expand(&self, v: &str) -> String {
        let mut s = v.to_string();
        for (slot, value) in &self.credentials {
            s = s.replace(&format!("{{{{credential:{slot}}}}}"), value);
        }
        s
    }
}

fn strip_query(u: &str) -> &str {
    u.split(['?', '#']).next().unwrap_or(u)
}

impl HttpTransport for Recorded {
    fn fetch(
        &mut self,
        req: &HttpRequest,
        max_body: usize,
    ) -> Result<HttpResponse, TransportError> {
        let mut header_miss = None;
        for (e, body) in &self.exchanges {
            let r = &e.request;
            let url_ok = match r.matching.as_deref() {
                Some("path") => strip_query(&r.url) == strip_query(&req.url),
                _ => r.url == req.url,
            };
            if !url_ok || !r.method.eq_ignore_ascii_case(&req.method) {
                continue;
            }
            let missing = r.headers.iter().find(|(k, v)| {
                let want = self.expand(v);
                !req.headers
                    .iter()
                    .any(|(hk, hv)| hk.eq_ignore_ascii_case(k) && *hv == want)
            });
            if let Some((k, v)) = missing {
                header_miss = Some(format!("header {k}: {v}"));
                continue;
            }
            if body.len() > max_body {
                return Err(TransportError::TooLarge);
            }
            self.served += 1;
            return Ok(HttpResponse {
                status: e.response.status,
                headers: e
                    .response
                    .headers
                    .iter()
                    .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
                    .collect(),
                body: body.clone(),
            });
        }
        let what = format!("{} {}", req.method, req.url);
        self.unmatched.push(what.clone());
        Err(TransportError::Failed(match header_miss {
            Some(h) => format!("the recording of {what} expects {h}"),
            None => format!("no recorded response for {what}"),
        }))
    }
}
