use svc_refund::{refund_amount, RefundError, MAX_REFUND_CENTS};

#[test]
fn refunds_the_price_with_its_tax() {
    assert_eq!(refund_amount(1000, 8), Ok(1080));
    assert_eq!(refund_amount(1000, 0), Ok(1000));
    assert_eq!(refund_amount(1000, 100), Ok(2000));
}

#[test]
fn refuses_a_rate_above_100_percent() {
    assert_eq!(refund_amount(1000, 101), Err(RefundError::InvalidRate(101)));
    assert_eq!(refund_amount(1000, 255), Err(RefundError::InvalidRate(255)));
}

#[test]
fn a_large_refund_needs_review() {
    assert_eq!(
        refund_amount(MAX_REFUND_CENTS, 8),
        Err(RefundError::TooLarge)
    );
    assert_eq!(refund_amount(u64::MAX, 8), Err(RefundError::TooLarge));
    assert_eq!(refund_amount(925_926, 8), Ok(1_000_000));
}

#[test]
fn a_bad_rate_is_reported_before_the_amount() {
    assert_eq!(
        refund_amount(2 * MAX_REFUND_CENTS, 150),
        Err(RefundError::InvalidRate(150))
    );
}
