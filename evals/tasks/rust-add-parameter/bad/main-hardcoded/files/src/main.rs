fn main() {
    let cents: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    println!("{}", money::format_price(cents, "EUR"));
}
