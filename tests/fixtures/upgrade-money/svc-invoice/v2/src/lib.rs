//! Printed invoices.

use shared_money::{add_tax, format_money, Money};

/// Where the customer is billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Us,
    Eu,
}

impl Region {
    /// Sales tax or VAT, in percent.
    pub fn tax_percent(self) -> u8 {
        match self {
            Region::Us => 8,
            Region::Eu => 20,
        }
    }
}

/// One item of an invoice.
#[derive(Debug, Clone, Copy)]
pub struct Line<'a> {
    pub item: &'a str,
    pub cents: u64,
}

/// The invoice's text: one line per item, then the net and gross totals.
pub fn render(lines: &[Line<'_>], region: Region) -> Vec<String> {
    let mut out: Vec<String> = lines
        .iter()
        .map(|l| format!("{}: {}", l.item, format_money(Money::from_cents(l.cents))))
        .collect();
    let net = Money::from_cents(lines.iter().map(|l| l.cents).sum());
    // shared-money 2 takes the rate in basis points: 20 % is 2000.
    let gross = add_tax(net, u16::from(region.tax_percent()) * 100)
        .expect("every region's rate is below 100%");
    out.push(format!("Net: {}", format_money(net)));
    out.push(format!("Gross: {}", format_money(gross)));
    out
}
