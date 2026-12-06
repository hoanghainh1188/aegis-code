//! Money helpers shared by the shop's services.

use std::fmt;

/// An amount of money, in cents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Money {
    cents: u64,
}

impl Money {
    pub const ZERO: Money = Money { cents: 0 };

    pub const fn from_cents(cents: u64) -> Self {
        Money { cents }
    }

    pub const fn cents(self) -> u64 {
        self.cents
    }

    /// The sum, or `None` if it does not fit.
    pub fn checked_add(self, other: Money) -> Option<Money> {
        self.cents.checked_add(other.cents).map(Money::from_cents)
    }
}

/// Why [`add_tax`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaxError {
    /// The rate, in basis points, is above 100 %.
    RateTooHigh(u16),
    /// The taxed amount does not fit in a `Money`.
    Overflow,
}

impl fmt::Display for TaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TaxError::RateTooHigh(bps) => write!(f, "tax rate of {bps} bps is above 100%"),
            TaxError::Overflow => write!(f, "taxed amount does not fit"),
        }
    }
}

impl std::error::Error for TaxError {}

/// Formats an amount as dollars: `format_money(Money::from_cents(1250)) == "$12.50"`.
pub fn format_money(amount: Money) -> String {
    format!("${}.{:02}", amount.cents / 100, amount.cents % 100)
}

/// Adds tax at `rate_bps` basis points (`800` is 8 %), rounding half up.
pub fn add_tax(amount: Money, rate_bps: u16) -> Result<Money, TaxError> {
    if rate_bps > 10_000 {
        return Err(TaxError::RateTooHigh(rate_bps));
    }
    let tax = amount
        .cents
        .checked_mul(u64::from(rate_bps))
        .and_then(|t| t.checked_add(5_000))
        .ok_or(TaxError::Overflow)?
        / 10_000;
    amount
        .cents
        .checked_add(tax)
        .map(Money::from_cents)
        .ok_or(TaxError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taxes_in_basis_points() {
        assert_eq!(
            add_tax(Money::from_cents(1000), 800),
            Ok(Money::from_cents(1080))
        );
        assert_eq!(
            add_tax(Money::from_cents(1000), 825),
            Ok(Money::from_cents(1083))
        );
        assert_eq!(
            add_tax(Money::from_cents(1), 10_001),
            Err(TaxError::RateTooHigh(10_001))
        );
        assert_eq!(
            add_tax(Money::from_cents(u64::MAX), 100),
            Err(TaxError::Overflow)
        );
    }

    #[test]
    fn formats_dollars() {
        assert_eq!(format_money(Money::from_cents(1250)), "$12.50");
        assert_eq!(format_money(Money::from_cents(7)), "$0.07");
    }
}
