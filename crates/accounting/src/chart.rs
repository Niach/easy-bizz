//! Charts of accounts (DATEV Standardkontenrahmen) and their tax keys.
//!
//! A chart is data: `charts/<id>.json`, embedded at build time. The file
//! names its sources (DATEV's official documents) and lists what could not be
//! verified against them. The code only reads the chart through
//! [`Chart::roles`] (which account is the cash account, the 19 % revenue
//! account, …) and [`Chart::account`] / [`Chart::tax_key`], so another chart
//! is a data file, not new code.
//!
//! **Changing the chart.** Each SKR04 account names the SKR03 account with
//! the same meaning; [`Chart::counterpart`] follows these pairs.
//!
//! **Automatic accounts.** DATEV marks some accounts as automatic: `AM`
//! (automatische Umsatzsteuer, e.g. SKR03 8400) and `AV` (automatische
//! Vorsteuer, e.g. SKR03 3400). A posting on such an account carries **no BU
//! key**: DATEV splits the tax off by itself. A BU key is only entered on a
//! non-automatic account (or, on an automatic one, to lift the automatic,
//! which easy-bizz never proposes). [`Chart::bu_key_for`] implements that rule.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::posting::{AccountNumber, BuKey};

/// The SKR03 chart file, embedded.
const SKR03_JSON: &str = include_str!("../charts/skr03.json");
/// The SKR04 chart file, embedded.
const SKR04_JSON: &str = include_str!("../charts/skr04.json");

/// The DATEV standard charts easy-bizz knows about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChartId {
    /// SKR03, process-oriented (Prozessgliederungsprinzip).
    #[default]
    #[serde(rename = "SKR03")]
    Skr03,
    /// SKR04, balance-sheet-oriented (Abschlussgliederungsprinzip).
    #[serde(rename = "SKR04")]
    Skr04,
}

/// A chart of accounts with its tax keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    /// Which chart this is.
    pub chart: ChartId,
    /// The edition of the DATEV documents the data was checked against.
    pub edition: String,
    /// The documents the data was checked against.
    pub sources: Vec<Source>,
    /// What could not be verified against an official DATEV document.
    pub unverified: Vec<String>,
    /// Remarks on how the data is used.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Sachkontenlänge: the digits of a general-ledger account (4 for the
    /// standard charts). Personal accounts have one digit more.
    pub sachkontenlaenge: u8,
    /// The accounts the posting rules use, by role.
    pub roles: Roles,
    /// The accounts sales are booked on.
    pub income: AccountRange,
    /// The accounts purchases and expenses are booked on.
    pub expenses: AccountRange,
    /// The accounts.
    pub accounts: Vec<Account>,
    /// The BU tax keys (Steuerschlüssel).
    pub tax_keys: Vec<TaxKey>,
}

/// A cited source document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// Title as published.
    pub title: String,
    /// Where it is published.
    pub url: String,
}

/// Accounts by the role they play in the posting rules. Rates are keyed by
/// their normalized decimal string (`"19"`, `"7"`, `"0"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roles {
    /// Kasse.
    pub cash: AccountNumber,
    /// Bank.
    pub bank: AccountNumber,
    /// Geldtransit: EC card takings on their way from the register to the
    /// bank.
    pub transit: AccountNumber,
    /// Credit card takings on their way from the acquirer to the bank.
    pub card_receivable: AccountNumber,
    /// Privatentnahmen.
    pub private_withdrawal: AccountNumber,
    /// Privateinlagen.
    pub private_deposit: AccountNumber,
    /// Revenue accounts by VAT rate.
    pub revenue: BTreeMap<String, AccountNumber>,
    /// Goods purchase (Wareneingang) accounts by VAT rate.
    pub goods: BTreeMap<String, AccountNumber>,
    /// Tax-free supplies to a business in another EU country.
    pub intra_eu_supply: AccountNumber,
    /// Tax-free exports.
    pub export: AccountNumber,
    /// Supplies for which the customer owes the VAT (§ 13b UStG).
    pub reverse_charge_supply: AccountNumber,
    /// Revenue of a Kleinunternehmer (§ 19 UStG).
    pub small_business: AccountNumber,
    /// Goods bought from a business in another EU country.
    pub intra_eu_purchase: AccountNumber,
    /// Purchases for which we owe the VAT, from a German supplier.
    pub reverse_charge_domestic: AccountNumber,
    /// The same, from a supplier in another EU country.
    pub reverse_charge_eu: AccountNumber,
    /// The same, from a supplier outside the EU.
    pub reverse_charge_abroad: AccountNumber,
}

/// Account numbers from `first` to `last`, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRange {
    /// The first.
    pub first: AccountNumber,
    /// The last.
    pub last: AccountNumber,
}

impl AccountRange {
    /// Whether `number` is in the range.
    pub fn contains(self, number: AccountNumber) -> bool {
        (self.first..=self.last).contains(&number)
    }
}

/// One account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// The account number.
    pub number: AccountNumber,
    /// The SKR03 account with the same meaning, in another chart than SKR03.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skr03: Option<AccountNumber>,
    /// The name as DATEV prints it.
    pub name: String,
    /// The automatic function, if the account is an automatic account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<Automatic>,
    /// Whether number, name and function were checked against the official
    /// DATEV chart.
    pub verified: bool,
    /// Where it was checked (document and page).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A remark (why unverified, what to watch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The automatic tax function of an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automatic {
    /// `AM` or `AV`.
    pub function: AutomaticFunction,
    /// The VAT rate the automatic computes, in percent.
    pub rate: Decimal,
    /// The tax account the automatic posts to (none for tax-free
    /// automatics such as 8120).
    pub tax_account: Option<AccountNumber>,
}

/// DATEV's automatic functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AutomaticFunction {
    /// Automatische Umsatzsteuer (output VAT).
    #[serde(rename = "AM")]
    OutputVat,
    /// Automatische Vorsteuer (input VAT).
    #[serde(rename = "AV")]
    InputVat,
}

/// One BU tax key (Steuerschlüssel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxKey {
    /// The key as entered in the BU field.
    pub key: BuKey,
    /// DATEV's name for it.
    pub name: String,
    /// What it does.
    pub kind: TaxKeyKind,
    /// The rate it computes, in percent (absent for tax-free keys).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<Decimal>,
    /// The tax account it posts to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_account: Option<AccountNumber>,
    /// Whether it was checked against the official DATEV document.
    pub verified: bool,
    /// Where it was checked (document and page).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A remark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What a tax key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxKeyKind {
    /// Computes output VAT (Umsatzsteuer).
    OutputVat,
    /// Computes input VAT (Vorsteuer).
    InputVat,
    /// A tax-free turnover (no tax computed).
    TaxFree,
    /// Lifts the automatic of an automatic account.
    LiftAutomatic,
}

/// Which tax a posting's turnover side carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxDirection {
    /// Sales: output VAT.
    Output,
    /// Purchases: input VAT.
    Input,
}

/// Why no tax treatment could be derived for an account and a rate.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaxMismatch {
    /// The account is not in the chart.
    #[error("account {0} is not in the chart")]
    UnknownAccount(AccountNumber),
    /// An automatic account computes another rate or the other tax.
    #[error(
        "account {account} is an automatic account for {function:?} {account_rate} %, not {direction:?} {rate} %"
    )]
    AutomaticMismatch {
        /// The account.
        account: AccountNumber,
        /// Its automatic function.
        function: AutomaticFunction,
        /// Its automatic rate.
        account_rate: Decimal,
        /// The wanted direction.
        direction: TaxDirection,
        /// The wanted rate.
        rate: Decimal,
    },
    /// No tax key in the chart for this direction and rate.
    #[error("no BU key for {direction:?} {rate} %")]
    NoTaxKey {
        /// The wanted direction.
        direction: TaxDirection,
        /// The wanted rate.
        rate: Decimal,
    },
}

/// The key a rate is stored under in [`Roles`]: `19`, `7`, `0`.
pub fn rate_key(rate: Decimal) -> String {
    rate.normalize().to_string()
}

impl Chart {
    /// The embedded chart `id`. Parsed once.
    pub fn load(id: ChartId) -> &'static Chart {
        static SKR03: OnceLock<Chart> = OnceLock::new();
        static SKR04: OnceLock<Chart> = OnceLock::new();
        let (slot, json) = match id {
            ChartId::Skr03 => (&SKR03, SKR03_JSON),
            ChartId::Skr04 => (&SKR04, SKR04_JSON),
        };
        slot.get_or_init(|| serde_json::from_str(json).expect("the embedded charts parse"))
    }

    /// The embedded SKR03 chart.
    pub fn skr03() -> &'static Chart {
        Chart::load(ChartId::Skr03)
    }

    /// The embedded SKR04 chart.
    pub fn skr04() -> &'static Chart {
        Chart::load(ChartId::Skr04)
    }

    /// The account of `other` that means the same as `number` here.
    pub fn counterpart(&self, number: AccountNumber, other: &Chart) -> Option<AccountNumber> {
        let meaning = |a: &Account| a.skr03.unwrap_or(a.number);
        let here = meaning(self.account(number)?);
        let there = other.accounts.iter().find(|a| meaning(a) == here)?;
        Some(there.number)
    }

    /// The account `number`, if the chart has it.
    pub fn account(&self, number: AccountNumber) -> Option<&Account> {
        self.accounts.iter().find(|a| a.number == number)
    }

    /// The tax key `key`, if the chart has it.
    pub fn tax_key(&self, key: BuKey) -> Option<&TaxKey> {
        self.tax_keys.iter().find(|k| k.key == key)
    }

    /// The revenue account for `rate`.
    pub fn revenue_account(&self, rate: Decimal) -> Option<AccountNumber> {
        self.roles.revenue.get(&rate_key(rate)).copied()
    }

    /// The goods purchase account for `rate`.
    pub fn goods_account(&self, rate: Decimal) -> Option<AccountNumber> {
        self.roles.goods.get(&rate_key(rate)).copied()
    }

    /// The BU key a posting on `account` needs for `direction` at `rate`:
    ///
    /// - an automatic account whose function and rate match: none (DATEV
    ///   computes the tax itself; a key there would be an error);
    /// - an automatic account that does not match: an error, the posting
    ///   needs review;
    /// - a non-automatic account at 0 %: none;
    /// - a non-automatic account: the chart's key for direction and rate.
    pub fn bu_key_for(
        &self,
        account: AccountNumber,
        direction: TaxDirection,
        rate: Decimal,
    ) -> Result<Option<BuKey>, TaxMismatch> {
        let acc = self
            .account(account)
            .ok_or(TaxMismatch::UnknownAccount(account))?;
        if let Some(auto) = &acc.automatic {
            let matches = match (auto.function, direction) {
                (AutomaticFunction::OutputVat, TaxDirection::Output)
                | (AutomaticFunction::InputVat, TaxDirection::Input) => auto.rate == rate,
                _ => false,
            };
            return if matches {
                Ok(None)
            } else {
                Err(TaxMismatch::AutomaticMismatch {
                    account,
                    function: auto.function,
                    account_rate: auto.rate,
                    direction,
                    rate,
                })
            };
        }
        if rate.is_zero() {
            return Ok(None);
        }
        let kind = match direction {
            TaxDirection::Output => TaxKeyKind::OutputVat,
            TaxDirection::Input => TaxKeyKind::InputVat,
        };
        self.tax_keys
            .iter()
            .find(|k| k.kind == kind && k.rate == Some(rate))
            .map(|k| Some(k.key))
            .ok_or(TaxMismatch::NoTaxKey { direction, rate })
    }

    /// The range of Debitor (customer) account numbers: for a
    /// Sachkontenlänge of 4, 10000 to 69999.
    pub fn debitor_range(&self) -> std::ops::RangeInclusive<AccountNumber> {
        personal_ranges(self.sachkontenlaenge).0
    }

    /// The range of Kreditor (supplier) account numbers: for a
    /// Sachkontenlänge of 4, 70000 to 99999.
    pub fn kreditor_range(&self) -> std::ops::RangeInclusive<AccountNumber> {
        personal_ranges(self.sachkontenlaenge).1
    }

    /// Consistency problems of the data (empty when consistent): every role
    /// and every tax account names an account of the chart, automatic
    /// accounts' rates match their role, keys are unique.
    pub fn check(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut need = |n: AccountNumber, what: &str| {
            if self.account(n).is_none() {
                problems.push(format!("{what}: account {n} missing"));
            }
        };
        let r = &self.roles;
        need(r.cash, "roles.cash");
        need(r.bank, "roles.bank");
        need(r.transit, "roles.transit");
        need(r.card_receivable, "roles.card_receivable");
        need(r.private_withdrawal, "roles.private_withdrawal");
        need(r.private_deposit, "roles.private_deposit");
        for (rate, n) in r.revenue.iter().chain(r.goods.iter()) {
            need(*n, &format!("roles rate {rate}"));
        }
        need(r.intra_eu_supply, "roles.intra_eu_supply");
        need(r.export, "roles.export");
        need(r.reverse_charge_supply, "roles.reverse_charge_supply");
        need(r.small_business, "roles.small_business");
        need(r.intra_eu_purchase, "roles.intra_eu_purchase");
        need(r.reverse_charge_domestic, "roles.reverse_charge_domestic");
        need(r.reverse_charge_eu, "roles.reverse_charge_eu");
        need(r.reverse_charge_abroad, "roles.reverse_charge_abroad");
        for a in &self.accounts {
            if let Some(t) = a.automatic.as_ref().and_then(|auto| auto.tax_account) {
                need(t, &format!("automatic of {}", a.number));
            }
        }
        for k in &self.tax_keys {
            if let Some(t) = k.tax_account {
                need(t, &format!("tax key {}", k.key));
            }
        }
        for (rate, n) in &r.revenue {
            if let Some(Automatic {
                function, rate: ar, ..
            }) = self.account(*n).and_then(|a| a.automatic.as_ref())
                && (*function != AutomaticFunction::OutputVat || rate_key(*ar) != *rate)
            {
                problems.push(format!("roles.revenue {rate}: {n} automatic mismatch"));
            }
        }
        for (rate, n) in &r.goods {
            if let Some(Automatic {
                function, rate: ar, ..
            }) = self.account(*n).and_then(|a| a.automatic.as_ref())
                && (*function != AutomaticFunction::InputVat || rate_key(*ar) != *rate)
            {
                problems.push(format!("roles.goods {rate}: {n} automatic mismatch"));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.accounts {
            if !seen.insert(a.number) {
                problems.push(format!("account {} twice", a.number));
            }
            if a.number.to_string().len() > usize::from(self.sachkontenlaenge) {
                problems.push(format!(
                    "account {} longer than the Sachkontenlänge",
                    a.number
                ));
            }
        }
        let mut keys = std::collections::BTreeSet::new();
        for k in &self.tax_keys {
            if !keys.insert(k.key) {
                problems.push(format!("tax key {} twice", k.key));
            }
        }
        problems
    }
}

/// Debitor and Kreditor ranges for a Sachkontenlänge `n`: personal accounts
/// have `n + 1` digits; Debitoren start at 1, Kreditoren at 7 (DATEV's
/// convention: 10000–69999 and 70000–99999 for `n = 4`).
pub fn personal_ranges(
    sachkontenlaenge: u8,
) -> (
    std::ops::RangeInclusive<AccountNumber>,
    std::ops::RangeInclusive<AccountNumber>,
) {
    let base = 10u32.pow(u32::from(sachkontenlaenge));
    (base..=7 * base - 1, 7 * base..=10 * base - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_for_length_four() {
        let (d, k) = personal_ranges(4);
        assert_eq!(d, 10000..=69999);
        assert_eq!(k, 70000..=99999);
    }

    #[test]
    fn rate_keys_are_normalized() {
        assert_eq!(rate_key(Decimal::new(1900, 2)), "19");
        assert_eq!(rate_key(Decimal::new(70, 1)), "7");
        assert_eq!(rate_key(Decimal::ZERO), "0");
    }
}
