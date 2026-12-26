//! The prevention tier: an unbounded loop refused at build time
//! (test_loop_check.py).
//!
//! The watchdog and the overrun fault are DETECTION - they act after a
//! device has already stopped scanning. This is what turns the obvious
//! cases into a build error instead.
//!
//! What these tests pin is mostly what it must NOT do. A checker that cries
//! about a WHILE inside a comment, or about a FOR, is one people switch
//! off - and a switched-off checker is worth less than none, because it
//! also carries the belief that something is checking.

use std::collections::BTreeMap;

use wasmplc_toolchain::loop_check::{check_files, check_il, check_python, check_st, LoopKind};

fn kinds(findings: &[wasmplc_toolchain::loop_check::LoopFinding]) -> Vec<&'static str> {
    findings.iter().map(|f| f.kind.as_str()).collect()
}

#[test]
fn test_a_bare_while_is_refused() {
    let f = check_st(
        "PROGRAM P\nWHILE running DO\n x := x + 1;\nEND_WHILE\nEND_PROGRAM\n",
        "P.st",
    );
    assert_eq!(f.len(), 1);
    assert!(f[0].kind == LoopKind::While && f[0].line == 2);
    let msg = f[0].message();
    assert!(
        msg.contains("watchdog"),
        "the refusal has to say what would happen instead"
    );
    assert!(
        msg.contains("wasmplc:bounded"),
        "and how to get past it deliberately"
    );
}

#[test]
fn test_repeat_is_the_same_case() {
    let f = check_st("REPEAT\n x := x + 1;\nUNTIL done END_REPEAT\n", "P.st");
    assert_eq!(kinds(&f), ["repeat"]);
}

/// IEC evaluates a FOR's limit once at entry, so it terminates. It may
/// still be slow, which is the budget check's business and the watchdog's
/// - not this one's.
#[test]
fn test_for_is_left_alone() {
    assert!(check_st("FOR i := 1 TO 5000 DO\n x := x + i;\nEND_FOR\n", "P.st").is_empty());
}

/// A checker that cannot tell code from prose gets switched off, and a
/// switched-off checker still carries the belief that something checks.
#[test]
fn test_a_while_in_a_comment_is_not_a_loop() {
    let text = "(* WHILE the pump runs, keep the valve open *)\n\
                x := 1; // WHILE here too\n\
                msg := 'WHILE in a string';\n";
    assert!(check_st(text, "P.st").is_empty());
}

#[test]
fn test_a_comment_does_not_swallow_the_code_after_it() {
    let text = "(* a note *)\nWHILE running DO\n x := 1;\nEND_WHILE\n";
    let f = check_st(text, "P.st");
    assert!(
        f.len() == 1 && f[0].line == 2,
        "blanking a comment must preserve line numbers"
    );
}

/// Both placements read naturally, and a rule people get wrong once is a
/// rule they stop trusting.
#[test]
fn test_an_asserted_bound_is_accepted_above_or_beside() {
    for text in [
        "(* wasmplc:bounded 500 *)\nWHILE running DO\n x := 1;\nEND_WHILE\n",
        "WHILE running DO (* wasmplc:bounded 500 *)\n x := 1;\nEND_WHILE\n",
    ] {
        assert!(check_st(text, "P.st").is_empty(), "{text}");
    }
}

/// IL has no loop keyword. A keyword scan alone left every .il file
/// unchecked while appearing to cover it - found by asking what the
/// checker actually does with IL rather than assuming.
#[test]
fn test_il_loops_by_jumping_backwards() {
    let il = "PROGRAM Main\n\
              VAR n : DINT; END_VAR\n\
              spin:\n  LD n\n  ADD 1\n  ST n\n  JMP spin\n\
              END_PROGRAM\n";
    let f = check_il(il, "Main.il");
    assert_eq!(kinds(&f), ["jump"]);
    assert_eq!(f[0].line, 7);
}

/// Control moves on; it cannot come back.
#[test]
fn test_a_forward_jump_is_not_a_loop() {
    let il = "  JMPC done\n  LD n\ndone:\n  ST n\n";
    assert!(check_il(il, "Main.il").is_empty());
}

#[test]
fn test_an_il_jump_can_assert_its_bound_too() {
    let il = "spin:\n  LD n\n  (* wasmplc:bounded 100 *)\n  JMP spin\n";
    assert!(check_il(il, "Main.il").is_empty());
}

/// `x := 1` must not read as a label named x.
#[test]
fn test_an_il_label_is_not_an_assignment() {
    let il = "  x := 1;\n  JMP x\n";
    assert!(
        check_il(il, "Main.il").is_empty(),
        "an assignment was taken for a label"
    );
}

#[test]
fn test_python_while_warns_with_its_real_line() {
    let f = check_python(
        "import io\n\ndef scan():\n    while True:\n        pass\n",
        "t.py",
    );
    assert_eq!(kinds(&f), ["while"]);
    assert_eq!(f[0].line, 4);
}

#[test]
fn test_python_for_is_left_alone() {
    assert!(check_python(
        "def scan():\n    for i in range(10):\n        pass\n",
        "t.py"
    )
    .is_empty());
}

/// The case ST cannot have - matiec rejects a self-call and its single-pass
/// declaration order makes mutual recursion impossible - and the case that
/// matters most in Python, where the stack is small.
#[test]
fn test_python_recursion_is_caught_directly_and_indirectly() {
    let direct = check_python("def f(n):\n    return f(n - 1)\n", "t.py");
    assert_eq!(kinds(&direct), ["recursion"]);

    let mutual = check_python(
        "def a(n):\n    return b(n)\n\n\ndef b(n):\n    return a(n - 1)\n",
        "t.py",
    );
    assert_eq!(kinds(&mutual), ["recursion", "recursion"]);
}

#[test]
fn test_python_ordinary_calls_are_not_recursion() {
    assert!(check_python(
        "def a():\n    return b()\n\n\ndef b():\n    return 1\n",
        "t.py"
    )
    .is_empty());
}

/// A syntax error reported here would be a worse version of the one the
/// compiler is about to give.
#[test]
fn test_broken_python_is_left_to_the_compiler() {
    assert!(check_python("def f(:\n", "t.py").is_empty());
}

/// Same loop, different determinism class: a hard-RT task runs under a
/// period it must meet, a Python task has a budget check and a recoverable
/// fault path (spec/languages.md §2).
#[test]
fn test_the_tier_decides_refuse_or_warn() {
    let files: BTreeMap<String, String> = [
        ("Main.st", "WHILE running DO\n x := 1;\nEND_WHILE\n"),
        ("task.py", "def scan():\n    while True:\n        pass\n"),
        ("notes.md", "WHILE this is not code\n"),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_owned(), text.to_owned()))
    .collect();
    let (refused, warned) = check_files(&files);
    assert_eq!(
        refused.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(),
        ["Main.st"]
    );
    assert_eq!(
        warned.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(),
        ["task.py"]
    );
}
