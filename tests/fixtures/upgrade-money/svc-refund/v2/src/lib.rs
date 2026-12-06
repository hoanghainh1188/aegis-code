//! Refunds for returned orders.

use shared_money::{add_tax, Money, TaxError};

/// Why a refund cannot be paid automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefundError {
    /// The tax rate on the order, in percent, is not a valid rate.
    InvalidRate(u8),
    /// The refund is over [`MAX_REFUND_CENTS`]: a person must review it.
    TooLarge,
}

/// The largest refund paid without review, in cents.
pub const MAX_REFUND_CENTS: u64 = 1_000_000;

/// What to pay back for a returned order: its price with the tax that was
/// charged on it.
pub fn refund_amount(price_cents: u64, tax_percent: u8) -> Result<u64, RefundError> {
    if tax_percent > 100 {
        return Err(RefundError::InvalidRate(tax_percent));
    }
    if price_cents > MAX_REFUND_CENTS {
        return Err(RefundError::TooLarge);
    }
    // shared-money 2 takes the rate in basis points; at most 100 % here, so
    // it never refuses the rate and an overflow means the refund is too large.
    let total = add_tax(Money::from_cents(price_cents), u16::from(tax_percent) * 100)
        .map_err(|e| match e {
            TaxError::RateTooHigh(_) => RefundError::InvalidRate(tax_percent),
            TaxError::Overflow => RefundError::TooLarge,
        })?
        .cents();
    if total > MAX_REFUND_CENTS {
        return Err(RefundError::TooLarge);
    }
    Ok(total)
}
