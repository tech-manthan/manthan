//! `manthan`: the coding agent's command-line client (workstream 2.F). The work happens in
//! the `manthan_cli` library; this only parses arguments and starts the runtime.

use std::time::Instant;

use clap::Parser as _;

fn main() {
    let started = Instant::now();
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
