//! `manthan`: the coding agent's command-line client. The work happens in
//! the `manthan_cli` library; this only parses arguments and starts the runtime.

use std::time::Instant;

use clap::Parser as _;

fn main() {
    let started = Instant::now();
    // `manthan sandbox-exec ...`: the sandbox re-runs this binary to confine a command
    // (Landlock and seccomp on Linux, the AppContainer on Windows). Hidden: not a user command,
    // and handled before anything else starts (no runtime, no threads).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(manthan_sandbox::helper::SUBCOMMAND) {
        std::process::exit(manthan_sandbox::helper::main(&args[1..]));
    }
    let cli = manthan_cli::cli::Cli::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("manthan: cannot start the async runtime: {e}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(manthan_cli::commands::main(cli, started));
    // Background tasks (flag refresh) must not keep the process alive.
    runtime.shutdown_timeout(std::time::Duration::from_millis(200));
    std::process::exit(code);
}
