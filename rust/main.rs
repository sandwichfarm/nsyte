//! Native nsyte executable.
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    nsyte::run(std::env::args().skip(1)).await
}
