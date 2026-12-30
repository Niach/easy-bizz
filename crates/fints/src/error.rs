use fints_client::return_code::{Credentials, Kind};
use fints_client::{Category, FinTSError, TransportKind};

/// Why the bank gave nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// User name or PIN are wrong. Trying again can lock the access.
    #[error("the bank refused user name or PIN")]
    PinRefused,
    /// The bank locked the access.
    #[error("the bank locked the access")]
    Locked,
    /// The TAN was wrong, or the person declined in the app.
    #[error("the bank refused the TAN")]
    TanRefused,
    /// Nobody answered in time.
    #[error("the approval came too late")]
    Expired,
    /// No connection, or the bank has a break. Later it may work.
    #[error("the bank cannot be reached")]
    Unreachable,
    /// The server is not the one it says it is.
    #[error("the bank's server cannot be trusted")]
    Untrusted,
    /// The bank does not know easy-bizz: the product number is missing or
    /// not registered.
    #[error("easy-bizz is not registered with the bank")]
    Unregistered,
    /// This bank or this access has no way to read accounts.
    #[error("the bank does not offer this")]
    NotOffered,
    /// The bank said no, in its own words.
    #[error("the bank refused: {0}")]
    Refused(String),
    /// Something came that cannot be read.
    #[error("the bank's answer cannot be read")]
    Unreadable,
    /// A step that does not fit where the visit is.
    #[error("nothing is waiting for this")]
    OutOfTurn,
}

impl Error {
    /// Whether it may be tried again without a person. After anything the
    /// bank refused it must not: a wrong PIN a few times locks the access.
    #[must_use]
    pub fn may_repeat(&self) -> bool {
        matches!(self, Self::Unreachable)
    }
}

impl From<FinTSError> for Error {
    fn from(e: FinTSError) -> Self {
        let bank = e.bank_error();
        let unregistered = bank.is_some_and(|b| {
            b.codes()
                .iter()
                .any(|c| c.kind() == Kind::ProductNotRegistered)
        });
        let words = || {
            let words = bank.map(|b| b.code().text.trim().to_owned());
            words.unwrap_or_default()
        };
        match (e.kind(), &e) {
            _ if unregistered => Self::Unregistered,
            (Category::Credentials(Credentials::Locked), _) => Self::Locked,
            (Category::Credentials(_), _) => Self::PinRefused,
            (_, FinTSError::DecoupledMaxPolls(_)) => Self::Expired,
            (Category::Tan, _) => Self::TanRefused,
            (
                _,
                FinTSError::Transport {
                    kind: TransportKind::Tls,
                    ..
                },
            ) => Self::Untrusted,
            (Category::Temporary, _) => Self::Unreachable,
            (Category::Unsupported, _) => Self::NotOffered,
            _ if bank.is_some() => Self::Refused(words()),
            (Category::DialogEnded, _) => Self::Expired,
            _ => Self::Unreadable,
        }
    }
}
