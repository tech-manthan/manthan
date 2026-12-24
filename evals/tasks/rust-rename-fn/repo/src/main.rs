fn main() {
    let prices = [250, 1000];
    println!("{}", shop::calc_total(&prices));
    println!("{}", shop::report::total_line(&prices));
}
