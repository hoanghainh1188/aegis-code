//! Money helpers shared by the shop's services.

/// Formats an amount in cents as dollars: `format_cents(1250) == "$12.50"`.
pub fn format_cents(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// Adds `percent` tax to `cents`, rounding half up:
/// `add_tax(1000, 8) == 1080`.
pub fn add_tax(cents: u64, percent: u8) -> u64 {
    cents + (cents * u64::from(percent) + 50) / 100
}
