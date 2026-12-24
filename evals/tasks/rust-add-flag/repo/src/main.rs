use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(name) = args.first() else {
        eprintln!("usage: greet NAME");
        return ExitCode::from(2);
    };
    println!("Hello, {name}!");
    ExitCode::SUCCESS
}
