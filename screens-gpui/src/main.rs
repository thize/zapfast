use zapfast_gpui_screens::cli::{Cli, USAGE};

fn main() {
    let cli = match Cli::parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            std::process::exit(2);
        }
    };
    if !cli.demo {
        eprintln!(
            "These screens have no backend of their own yet: run with --demo, or use the app that wires them to one.\n{USAGE}"
        );
        std::process::exit(2);
    }
    println!("PID {}", std::process::id());
    zapfast_gpui_screens::run::run(cli);
}
