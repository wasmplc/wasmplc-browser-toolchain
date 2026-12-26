//! The plain sentence after a matiec error that says what but not why
//! (test_matiec_hints.py: its unit level, plus one real build - the hint
//! is only worth having if matiec's real wording triggers it).

mod support;

use wasmplc_toolchain::matiec_hints::{hints, MIXED_BLOCK};

const MIXED: &str = "PROGRAM Main
VAR
  BlinkCounter : UINT := 0;
  temp_sp AT %MD0 : REAL := 20.0;
  hot : BOOL;
END_VAR
hot := temp_sp > 50.0;
END_PROGRAM
";

fn split() -> String {
    MIXED
        .replace("  temp_sp AT %MD0 : REAL := 20.0;\n", "")
        .replacen(
            "END_VAR\n",
            "END_VAR\nVAR\n  temp_sp AT %MD0 : REAL := 20.0;\nEND_VAR\n",
            1,
        )
}

#[test]
fn test_a_block_mixing_located_and_plain_is_explained() {
    assert_eq!(
        hints("Main.st:4: error: invalid variable(s) declaration.", MIXED),
        [MIXED_BLOCK]
    );
    // matiec's other wording, pointing at the plain line after the located one.
    assert_eq!(
        hints(
            "Main.st:5: error: invalid located variable declaration.",
            MIXED
        ),
        [MIXED_BLOCK]
    );
    // Said once, however many lines matiec complains about.
    let two = "x:4: error: invalid variable(s) declaration.\nx:5: error: invalid located variable declaration.";
    assert_eq!(hints(two, MIXED), [MIXED_BLOCK]);
}

#[test]
fn test_the_same_message_for_another_reason_is_left_alone() {
    // A variable named `dt` draws the same words from matiec, in a block
    // with nothing located in it (MATIEC.md §7).
    let reserved = "PROGRAM Main\nVAR\n  dt : REAL;\nEND_VAR\nEND_PROGRAM\n";
    assert!(hints(
        "Main.st:3: error: invalid located variable declaration.",
        reserved
    )
    .is_empty());
    assert!(hints(
        "Main.st:4: error: invalid variable(s) declaration.",
        &split()
    )
    .is_empty());
    // Outside any block, or past the end of the file.
    assert!(hints("Main.st:7: error: invalid variable(s) declaration.", MIXED).is_empty());
    assert!(hints("Main.st:99: error: invalid variable(s) declaration.", MIXED).is_empty());
    assert!(hints("Main.st:4: error: something else entirely.", MIXED).is_empty());
}

#[test]
fn test_matiec_itself_draws_the_hint() {
    // The Python's `matiec_paths` fixture: matiec as this machine has it,
    // or the test skips saying so.
    let matiec = match support::installed_compiler("matiec") {
        Ok(matiec) => matiec,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let (matiec_bin, matiec_lib) = (&matiec.flags[3], &matiec.flags[5]);
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("Main.st");
    std::fs::write(
        &src,
        format!(
            "{MIXED}\nCONFIGURATION Config0\n  RESOURCE Res0 ON PLC\n\
             \x20   TASK t(INTERVAL := T#10ms, PRIORITY := 0);\n\
             \x20   PROGRAM i WITH t : Main;\n  END_RESOURCE\nEND_CONFIGURATION\n"
        ),
    )
    .unwrap();
    // `--compiler matiec`, which the Python test does not pass: it was
    // written when matiec was the default, and since iecf is, the Python
    // test builds with iecf and fails on iecf's own (better) wording of the
    // same error. The test is of matiec's wording, so it names matiec.
    let args: Vec<std::ffi::OsString> = vec![
        "st".into(),
        src.clone().into_os_string(),
        "-o".into(),
        tmp.path().join("m.wasm").into_os_string(),
        "--compiler".into(),
        "matiec".into(),
        "--matiec-bin".into(),
        matiec_bin.into(),
        "--matiec-lib".into(),
        matiec_lib.into(),
    ];
    let r = support::run_build(args, &[]);
    let stderr = String::from_utf8_lossy(&r.stderr);
    assert!(!r.status.success(), "{stderr}");
    assert!(stderr.contains(MIXED_BLOCK), "{stderr}");
    // matiec's own place, in the user's file
    assert!(
        stderr.contains(&format!("{}:4:", src.display())),
        "{stderr}"
    );
}
