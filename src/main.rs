//! Nugget Software — GreenNugget's graphical package manager (Rust/GTK4),
//! plus the `nugget` CLI (blueprint §6.2/§6.5 Phase 1) when arguments
//! are given. No arguments → GUI. See README.md for design/deviations.

mod backend;
mod cli;
mod github;
mod terminal;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        ui::run();
    } else {
        std::process::exit(cli::run(args));
    }
}
