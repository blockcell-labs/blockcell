#[cfg(not(test))]
fn main() -> std::process::ExitCode {
    blockcell::run_cli(
        blockcell::Distribution::Standalone,
        std::env::args_os().collect(),
    )
}

#[cfg(test)]
include!("lib.rs");
