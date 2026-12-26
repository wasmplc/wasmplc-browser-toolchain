//! `wasmplc-compare`: one project built with matiec and with iecf, compared
//! scan by scan - plccompare.py's command line (crate::plccompare has
//! the why). Exit status: 0 the same, 1 different, 2 could not be run.

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let status =
        wasmplc_toolchain::plccompare::main(&argv, &mut std::io::stdout(), &mut std::io::stderr());
    std::process::exit(status);
}
