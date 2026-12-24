use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--shout") {
        println!("{}", format!("Hello, {}!", args[1]).to_uppercase());
        return ExitCode::SUCCESS;
    }
    let Some(name) = args.first() else {
        return ExitCode::from(2);
    };
    println!("Hello, {name}!");
    ExitCode::SUCCESS
}
