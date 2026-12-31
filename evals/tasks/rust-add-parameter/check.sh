source "$EVAL_LIB"
unchanged tests
cargo_test
expect_output "12.34 USD" cargo run --offline --quiet -- 1234 USD
expect_output "0.07 EUR" cargo run --offline --quiet -- 7
