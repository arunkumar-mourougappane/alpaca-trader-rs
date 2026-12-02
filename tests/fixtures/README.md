# Alpaca payload fixtures

JSON bodies shaped like the example responses in Alpaca's API documentation
(<https://docs.alpaca.markets/>), used by `tests/payload_roundtrip.rs`. They are
**not captured from a live account**: IDs, symbols and numbers are illustrative.
What they keep from the real API is the shape that matters to the client:

- every amount is a JSON **string**, with the scale Alpaca sends (`"107.00"`,
  `"262113.632"`, `"-23140.2"`);
- many fields are `null` when they do not apply (`qty` on a notional order,
  `filled_avg_price` on an open order, `legs` on a simple one);
- responses carry many fields the client does not model, which must be ignored.

To refresh them, replace a file with a real response (redact the account number
and IDs) and run `cargo test --test payload_roundtrip`.
