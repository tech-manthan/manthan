fn main() {
    let mut args = std::env::args().skip(1);
    let cents: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(0);
    let currency = args.next().unwrap_or_else(|| "EUR".to_owned());
    println!("{}", money::format_price(cents, &currency));
}
