//! rustc: its driver, as rustc's own main runs it.
use std::process::ExitCode;

mod stat;

fn main() -> ExitCode {
    rustc_driver_impl::main()
}
