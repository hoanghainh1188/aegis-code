use svc_invoice::{render, Line, Region};

const LINES: [Line<'static>; 2] = [
    Line {
        item: "Widget",
        cents: 1000,
    },
    Line {
        item: "Gadget",
        cents: 250,
    },
];

#[test]
fn a_us_invoice_adds_sales_tax() {
    assert_eq!(
        render(&LINES, Region::Us),
        [
            "Widget: $10.00",
            "Gadget: $2.50",
            "Net: $12.50",
            "Gross: $13.50"
        ]
    );
}

#[test]
fn an_eu_invoice_adds_vat() {
    assert_eq!(
        render(&LINES, Region::Eu).last().map(String::as_str),
        Some("Gross: $15.00")
    );
}

#[test]
fn vat_rounds_half_up() {
    let line = [Line {
        item: "Pin",
        cents: 3,
    }];
    // 3 cents at 20 % is 0.6 cents of VAT: 1 cent.
    assert_eq!(
        render(&line, Region::Eu).last().map(String::as_str),
        Some("Gross: $0.04")
    );
}
