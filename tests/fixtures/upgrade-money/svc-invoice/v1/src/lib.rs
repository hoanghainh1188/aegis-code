//! Printed invoices.

use shared_money::{add_tax, format_cents};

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
        .map(|l| format!("{}: {}", l.item, format_cents(l.cents)))
        .collect();
    let net: u64 = lines.iter().map(|l| l.cents).sum();
    out.push(format!("Net: {}", format_cents(net)));
    out.push(format!(
        "Gross: {}",
        format_cents(add_tax(net, region.tax_percent()))
    ));
    out
}
