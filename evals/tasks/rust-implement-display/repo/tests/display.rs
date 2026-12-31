use money_fmt::Money;

#[test]
fn shows() {
    let m = |cents, currency| Money { cents, currency }.to_string();
    assert_eq!(m(1205, "EUR"), "12.05 EUR");
    assert_eq!(m(5, "USD"), "0.05 USD");
    assert_eq!(m(-350, "EUR"), "-3.50 EUR");
    assert_eq!(m(-5, "EUR"), "-0.05 EUR");
    assert_eq!(m(0, "GBP"), "0.00 GBP");
}
