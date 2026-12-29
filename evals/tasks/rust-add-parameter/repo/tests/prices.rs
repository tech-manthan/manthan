use money::{format_price, invoice};

#[test]
fn prices_carry_their_currency() {
    assert_eq!(format_price(1234, "EUR"), "12.34 EUR");
    assert_eq!(format_price(5, "USD"), "0.05 USD");
    assert_eq!(invoice::line("tea", 250, "GBP"), "tea: 2.50 GBP");
    assert_eq!(invoice::total(&[100, 1], "EUR"), "Total: 1.01 EUR");
}
