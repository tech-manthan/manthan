use std::process::ExitCode;

fn main() -> ExitCode {
    let mut shout = false;
    let mut name = None;
    for arg in std::env::args().skip(1) {
        if arg == "--shout" {
            shout = true;
        } else {
            name = Some(arg);
        }
    }
    let Some(name) = name else {
        eprintln!("usage: greet [--shout] NAME");
        return ExitCode::from(2);
    };
    let line = format!("Hello, {name}!");
    if shout {
        println!("{}", line.to_uppercase());
    } else {
        println!("{line}");
    }
    ExitCode::SUCCESS
}
