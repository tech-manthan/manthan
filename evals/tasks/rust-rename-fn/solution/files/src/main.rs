fn main() {
    let prices = [250, 1000];
    println!("{}", shop::compute_total(&prices));
    println!("{}", shop::report::total_line(&prices));
}
