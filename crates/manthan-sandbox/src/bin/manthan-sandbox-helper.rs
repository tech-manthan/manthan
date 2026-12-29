//! The sandbox helper on its own, for this crate's tests: what `manthan sandbox-exec` does in
//! the real binary.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(manthan_sandbox::helper::main(&args));
}
