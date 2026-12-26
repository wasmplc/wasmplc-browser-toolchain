//! matiec_fb_interface - which FUNCTION_BLOCK member fields are its real
//! public interface (VAR_INPUT/VAR_OUTPUT), for both user-defined FBs and
//! matiec's own standard-library ones (../matiec_fb_interface.py).
//!
//! matiec's VARIABLES.csv flattens every FB member field to one `VAR` kind
//! with no distinction between e.g. TON's public `ET`/`Q` and its private
//! bookkeeping (`STATE`, `PREV_IN`, ...) -- confirmed by reading matiec's
//! own lib/timer.txt: TON declares `IN`/`PT` under VAR_INPUT, `Q`/`ET` under
//! VAR_OUTPUT, and STATE/PREV_IN/CURRENT_TIME/START_TIME under a private
//! plain VAR block. Standard FBs are declared in exactly the same IEC ST
//! syntax as a user's own FUNCTION_BLOCK -- this module parses both with
//! one routine, no hardcoded per-FB-type field tables.
//!
//! v0 scope: VAR_INPUT and VAR_OUTPUT only (matches ARCHITECTURE.md's
//! existing input/output symbol vocabulary) -- VAR_IN_OUT, nested FBs, and
//! ARRAY/STRUCT-typed members are unhandled (out of scope, the same v0
//! boundary gen_layout/matiec_retain already draw for their own field
//! kinds).
//!
//! Public API:
//! - [`FbInterface`] `{inputs: Vec<String>, outputs: Vec<String>}` (the
//!   Python TypedDict).
//! - [`FbInterfaces`]: the Python's `dict[str, FbInterface]`, in its
//!   insertion order, with [`FbInterfaces::get`] (`.get(FB_TYPE_UPPER)`).
//! - [`parse_fb_interfaces`]`(sources: &[&str]) -> FbInterfaces`.

use std::sync::LazyLock;

use regex::Regex;

// Python's `\s` is Unicode's space and the four ASCII separators
// (\x1c-\x1f), which Rust's `\s` leaves out: the patterns say both.

static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\(\*.*?\*\)").expect("a valid pattern"));
static FB_SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)FUNCTION_BLOCK[\s\x1c-\x1f]+(\w+)\b(.*?)END_FUNCTION_BLOCK")
        .expect("a valid pattern")
});
static INPUT_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)VAR_INPUT\b(.*?)END_VAR").expect("a valid pattern"));
static OUTPUT_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)VAR_OUTPUT\b(.*?)END_VAR").expect("a valid pattern"));
/// `NAME1, NAME2 : TYPE;` or `NAME : TYPE := default;` -- comments already
/// stripped by the caller before this runs.
static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"([A-Za-z_]\w*(?:[\s\x1c-\x1f]*,[\s\x1c-\x1f]*[A-Za-z_]\w*)*)",
        r"[\s\x1c-\x1f]*:[\s\x1c-\x1f]*[^;]+;"
    ))
    .expect("a valid pattern")
});

/// A function block's public interface: its VAR_INPUT and VAR_OUTPUT
/// names, upper-cased, in declaration order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FbInterface {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// FB type (upper-cased) to its interface, in the order the types were
/// first declared - a later declaration of the same type replaces the
/// interface in place, as a Python dict does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FbInterfaces(pub Vec<(String, FbInterface)>);

impl FbInterfaces {
    /// The interface of `fb_type_upper`, or None.
    pub fn get(&self, fb_type_upper: &str) -> Option<&FbInterface> {
        self.0
            .iter()
            .find(|(fb_type, _)| fb_type == fb_type_upper)
            .map(|(_, interface)| interface)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn insert(&mut self, fb_type: String, interface: FbInterface) {
        match self.0.iter_mut().find(|(known, _)| *known == fb_type) {
            Some((_, known)) => *known = interface,
            None => self.0.push((fb_type, interface)),
        }
    }
}

/// What Python's `str.strip()` takes for space.
fn is_python_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\x1c'..='\x1f')
}

fn extract_names(block_text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for declaration in DECLARATION.captures_iter(block_text) {
        for name in declaration[1].split(',') {
            names.push(name.trim_matches(is_python_space).to_uppercase());
        }
    }
    names
}

/// `sources` is a list of raw IEC ST file contents (project .st files, or
/// matiec's own lib/*.txt standard-library files) -- the same function
/// either way. Returns {FB_TYPE_UPPER: {inputs, outputs}}, later
/// declarations of the same FB type overriding earlier ones (only relevant
/// if a project somehow redeclares a name matiec's lib also defines, an
/// edge case not worth erroring on).
pub fn parse_fb_interfaces(sources: &[&str]) -> FbInterfaces {
    let mut result = FbInterfaces::default();
    for source in sources {
        let text = COMMENT.replace_all(source, "");
        for span in FB_SPAN.captures_iter(&text) {
            let fb_type = span[1].to_uppercase();
            let body = &span[2];
            let names_of = |block: &Regex| {
                block
                    .captures(body)
                    .map(|found| extract_names(&found[1]))
                    .unwrap_or_default()
            };
            let interface = FbInterface {
                inputs: names_of(&INPUT_BLOCK),
                outputs: names_of(&OUTPUT_BLOCK),
            };
            result.insert(fb_type, interface);
        }
    }
    result
}
