use svc_cart::{checkout_total, receipt_line};

#[test]
fn adds_sales_tax() {
    assert_eq!(checkout_total(&[1000]), 1080);
    assert_eq!(checkout_total(&[999, 1]), 1080);
}

#[test]
fn rounds_tax_half_up() {
    assert_eq!(checkout_total(&[1250]), 1350);
    assert_eq!(checkout_total(&[6]), 6);
    assert_eq!(checkout_total(&[7]), 8);
}

#[test]
fn an_empty_cart_is_free() {
    assert_eq!(checkout_total(&[]), 0);
}

#[test]
fn the_receipt_shows_the_total() {
    assert_eq!(receipt_line(&[1000, 250]), "Total: $13.50");
}
