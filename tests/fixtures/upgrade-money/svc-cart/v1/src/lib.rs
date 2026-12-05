//! Checkout totals for the cart service.

use shared_money::{add_tax, format_cents};

/// Sales tax the shop charges on every order, in percent.
pub const SALES_TAX_PERCENT: u8 = 8;

/// The order total with sales tax, in cents.
pub fn checkout_total(item_cents: &[u64]) -> u64 {
    add_tax(item_cents.iter().sum(), SALES_TAX_PERCENT)
}

/// The receipt's last line: `Total: $10.80`.
pub fn receipt_line(item_cents: &[u64]) -> String {
    format!("Total: {}", format_cents(checkout_total(item_cents)))
}
