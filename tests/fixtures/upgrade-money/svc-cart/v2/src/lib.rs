//! Checkout totals for the cart service.

use shared_money::{add_tax, format_money, Money};

/// Sales tax the shop charges on every order, in percent.
pub const SALES_TAX_PERCENT: u8 = 8;

/// The order total with sales tax, in cents.
pub fn checkout_total(item_cents: &[u64]) -> u64 {
    let subtotal = Money::from_cents(item_cents.iter().sum());
    // shared-money 2 takes the rate in basis points: 8 % is 800.
    add_tax(subtotal, u16::from(SALES_TAX_PERCENT) * 100)
        .expect("the sales tax rate is below 100%")
        .cents()
}

/// The receipt's last line: `Total: $10.80`.
pub fn receipt_line(item_cents: &[u64]) -> String {
    format!(
        "Total: {}",
        format_money(Money::from_cents(checkout_total(item_cents)))
    )
}
