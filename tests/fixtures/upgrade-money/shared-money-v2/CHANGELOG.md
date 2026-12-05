# Changelog

## 2.0.0

Breaking:

- Amounts are a `Money` value instead of a bare `u64` of cents. Build one
  with `Money::from_cents`, read it back with `Money::cents`.
- `format_cents(u64)` is now `format_money(Money)`. The output is unchanged.
- `add_tax(Money, rate_bps: u16) -> Result<Money, TaxError>`: the rate is in
  **basis points** (`800` is 8 %), no longer in percent, so rates such as
  8.25 % (`825`) can be expressed. Rounding is still half up. A rate above
  100 % (`10_000`) is `TaxError::RateTooHigh`; an amount that would not fit
  is `TaxError::Overflow`. Version 1 panicked or wrapped instead.

## 1.4.0

- `add_tax` rounds half up.
