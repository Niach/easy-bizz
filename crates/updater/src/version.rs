use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// `0.1.6`: three numbers and nothing else, so two of them always compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(pub u32, pub u32, pub u32);

impl FromStr for Version {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("not a version: {text}");
        let mut parts = text.split('.').map(|part| {
            let plain = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            // `01` would be a second spelling of the same file name.
            let one_way = part == "0" || !part.starts_with('0');
            part.parse().ok().filter(|_| plain && one_way)
        });
        let mut next = || parts.next().flatten().ok_or_else(wrong);
        let version = Version(next()?, next()?, next()?);
        match parts.next() {
            None => Ok(version),
            Some(_) => Err(wrong()),
        }
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Version> for String {
    fn from(v: Version) -> String {
        v.to_string()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[cfg(test)]
mod tests {
    use super::Version;

    #[test]
    fn versions_compare_as_numbers() {
        let v = |t: &str| t.parse::<Version>();
        assert!(v("0.1.10").unwrap() > v("0.1.9").unwrap());
        assert!(v("1.0.0").unwrap() > v("0.99.99").unwrap());
        for wrong in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "+1.2.3",
            "01.2.3",
            "1.2.3-rc1",
        ] {
            assert!(v(wrong).is_err(), "{wrong}");
        }
    }
}
