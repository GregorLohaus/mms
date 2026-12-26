//! Luau (`source`, as Roblox releases it under the MIT licence), for scripts in mms: a checker that
//! says what is wrong in one and what may be written where, and a machine that runs one with
//! no way out of it: no files, no clock, no chance, and only so much memory and time.

use std::ffi::{CString, c_char, c_int, c_void};
use std::ops::Range;

/// Something wrong in a script, and where, by its bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub at: Range<usize>,
    /// Its line, from 1.
    pub line: usize,
    pub text: String,
}

/// What a suggestion is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Something of its own: a function, a value, a variable of the script.
    Binding,
    Keyword,
    /// A member of what stands before it.
    Member,
    /// An option of the table it is in.
    Option,
}

/// What may be written somewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub kind: Kind,
    pub name: String,
    /// The type it is a member or an option of, where that has a name.
    pub owner: String,
    /// Its type, as Luau writes it.
    pub of: String,
}

/// What may be written at a place in a script.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suggestions {
    /// The part of the word there that is written already.
    pub word: Range<usize>,
    /// The type of what goes there, where something says it.
    pub wanted: Option<String>,
    pub list: Vec<Suggestion>,
}

/// What stands for the word being written while what may go there is looked for.
const HERE: &str = "mms_here";

/// What scripts don't get of what Luau comes with: what reaches out of them, differs from run to run,
/// catches the error that stops one, or is no use to one.
const WITHOUT: [&str; 23] = [
    "require", "getfenv", "setfenv", "loadstring", "newproxy", "collectgarbage", "gcinfo", "print", "pcall", "xpcall", "coroutine", "debug", "os", "string", "utf8", "bit32", "buffer", "vector", "getmetatable", "setmetatable", "rawset", "_G", "_VERSION",
];

/// The names `WITHOUT` as the other side reads them.
fn without() -> Vec<u8> {
    WITHOUT.iter().flat_map(|name| name.bytes().chain([0])).chain([0]).collect()
}

#[repr(C)]
struct Raw {
    _opaque: [u8; 0],
}

type OnProblem = extern "C" fn(*mut c_void, u32, u32, u32, u32, *const c_char, usize);
type OnSuggestion = extern "C" fn(*mut c_void, c_int, *const c_char, usize, *const c_char, usize, *const c_char, usize);
type OnText = extern "C" fn(*mut c_void, *const c_char, usize);

unsafe extern "C" {
    fn luau_checker(definitions: *const c_char, len: usize, without: *const c_char, to: *mut c_void, problem: OnProblem) -> *mut Raw;
    fn luau_checker_free(checker: *mut Raw);
    fn luau_check(checker: *mut Raw, script: *const c_char, len: usize, to: *mut c_void, problem: OnProblem);
    fn luau_complete(checker: *mut Raw, script: *const c_char, len: usize, line: u32, column: u32, here: *const c_char, to: *mut c_void, suggestion: OnSuggestion);
    fn luau_run(prelude: *const c_char, prelude_len: usize, script: *const c_char, len: usize, without: *const c_char, memory: usize, milliseconds: u32, to: *mut c_void, text: OnText, error: OnText);
}

fn text(at: *const c_char, len: usize) -> String {
    if len == 0 {
        return String::new();
    }
    // SAFETY: the other side gives as many bytes as it says, which stay for the call.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(at.cast::<u8>(), len) }).into_owned()
}

/// Where lines start in a text, to find places in it by line and column and the other way round.
struct Lines<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, starts: std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect() }
    }

    fn at(&self, line: usize, column: usize) -> usize {
        let at = self.starts.get(line).map_or(self.text.len(), |s| s + column).min(self.text.len());
        (0..=at).rev().find(|i| self.text.is_char_boundary(*i)).unwrap_or(0)
    }

    fn place(&self, at: usize) -> (u32, u32) {
        let line = self.starts.partition_point(|s| *s <= at) - 1;
        (line as u32, (at - self.starts[line]) as u32)
    }

    /// A line without the blanks around it, for a problem that says no more than its line.
    fn line(&self, line: usize) -> Range<usize> {
        let (from, to) = (self.at(line, 0), self.starts.get(line + 1).map_or(self.text.len(), |s| s - 1));
        let whole = &self.text[from..to.max(from)];
        let from = from + whole.len() - whole.trim_start().len();
        from..from + whole.trim().len()
    }
}

/// Problems as they come in, and the text they are in.
struct Found<'a> {
    lines: Lines<'a>,
    problems: Vec<Problem>,
}

extern "C" fn on_problem(to: *mut c_void, line: u32, column: u32, end_line: u32, end_column: u32, said: *const c_char, len: usize) {
    // SAFETY: `to` is the `Found` given with this function, for as long as the call takes.
    let found = unsafe { &mut *to.cast::<Found>() };
    let from = found.lines.at(line as usize, column as usize);
    let at = from..found.lines.at(end_line as usize, end_column as usize).max(from);
    found.problems.push(Problem { at, line: line as usize + 1, text: text(said, len) });
}

extern "C" fn on_suggestion(to: *mut c_void, kind: c_int, name: *const c_char, name_len: usize, owner: *const c_char, owner_len: usize, of: *const c_char, of_len: usize) {
    // SAFETY: as above, with a `Suggestions`.
    let found = unsafe { &mut *to.cast::<Suggestions>() };
    let kind = match kind {
        0 => Kind::Binding,
        1 => Kind::Keyword,
        2 => Kind::Member,
        3 => Kind::Option,
        _ => {
            found.wanted = Some(text(of, of_len));
            return;
        }
    };
    found.list.push(Suggestion { kind, name: text(name, name_len), owner: text(owner, owner_len), of: text(of, of_len) });
}

extern "C" fn on_text(to: *mut c_void, said: *const c_char, len: usize) {
    // SAFETY: as above, with the two texts of `run`.
    let answers = unsafe { &mut *to.cast::<[Option<String>; 2]>() };
    answers[0] = Some(text(said, len));
}

extern "C" fn on_error(to: *mut c_void, said: *const c_char, len: usize) {
    // SAFETY: as above.
    let answers = unsafe { &mut *to.cast::<[Option<String>; 2]>() };
    answers[1] = Some(text(said, len));
}

/// Checks scripts against the definitions of what they may use.
pub struct Checker(*mut Raw);

// SAFETY: it keeps nothing of the thread it is used on; one at a time uses it, as `&mut` has it.
unsafe impl Send for Checker {}

impl Checker {
    /// One for scripts that may use what `definitions` declares, or what is wrong in those.
    pub fn new(definitions: &str) -> Result<Self, Vec<Problem>> {
        let mut found = Found { lines: Lines::new(definitions), problems: Vec::new() };
        let without = without();
        // SAFETY: the texts and `found` outlive the call.
        let raw = unsafe { luau_checker(definitions.as_ptr().cast(), definitions.len(), without.as_ptr().cast(), (&raw mut found).cast(), on_problem) };
        let checker = Self(raw);
        if raw.is_null() || !found.problems.is_empty() { Err(found.problems) } else { Ok(checker) }
    }

    /// All that is wrong in `script`, from its start.
    pub fn check(&mut self, script: &str) -> Vec<Problem> {
        let mut found = Found { lines: Lines::new(script), problems: Vec::new() };
        // SAFETY: as above, and the checker is there until it is dropped.
        unsafe { luau_check(self.0, script.as_ptr().cast(), script.len(), (&raw mut found).cast(), on_problem) };
        found.problems.sort_by_key(|p| p.at.start);
        found.problems
    }

    /// What may be written at the byte `caret` of `script`, in place of the word before it.
    pub fn complete(&mut self, script: &str, caret: usize) -> Suggestions {
        let part = |c: char| c.is_alphanumeric() || c == '_';
        let start = script[..caret].rfind(|c| !part(c)).map_or(0, |i| i + script[i..].chars().next().map_or(1, char::len_utf8));
        let end = script[caret..].find(|c| !part(c)).map_or(script.len(), |i| caret + i);
        let mut found = Suggestions { word: start..caret, ..Default::default() };
        let whole = format!("{}{HERE}{}", &script[..start], &script[end..]);
        let (line, column) = Lines::new(&whole).place(start + HERE.len());
        let here = CString::new(HERE).expect("no zero in it");
        // SAFETY: as above.
        unsafe { luau_complete(self.0, whole.as_ptr().cast(), whole.len(), line, column, here.as_ptr(), (&raw mut found).cast(), on_suggestion) };
        found
    }
}

impl Drop for Checker {
    fn drop(&mut self) {
        // SAFETY: made by `luau_checker` and freed once.
        unsafe { luau_checker_free(self.0) };
    }
}

/// The most memory a script gets, in bytes, and time, in milliseconds.
const MEMORY: usize = 32 << 20;
const TIME: u32 = 250;

/// Runs `script` after `prelude`, which makes what it may use and returns a function that writes what
/// the script returns as text: that text, or what went wrong.
pub fn run(prelude: &str, script: &str) -> Result<String, Problem> {
    let mut said: [Option<String>; 2] = [None, None];
    let without = without();
    // SAFETY: the texts and `said` outlive the call.
    unsafe { luau_run(prelude.as_ptr().cast(), prelude.len(), script.as_ptr().cast(), script.len(), without.as_ptr().cast(), MEMORY, TIME, (&raw mut said).cast(), on_text, on_error) };
    let [text, error] = said;
    match (text, error) {
        (Some(text), None) => Ok(text),
        (_, error) => {
            let error = error.unwrap_or_else(|| "it failed".into());
            // An error in a script says where: `script:3: what`.
            let placed = error.strip_prefix("script:").and_then(|e| e.split_once(':')).and_then(|(line, what)| Some((line.parse::<usize>().ok()?, what.trim())));
            let lines = Lines::new(script);
            let (line, what) = placed.unwrap_or((lines.starts.len(), error.trim()));
            Err(Problem { at: lines.line(line.saturating_sub(1)), line, text: what.to_string() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFINITIONS: &str = "
declare extern type Pitch with
    function up(self, by: number): Pitch
end
declare extern type Length with
end
type Arp = { rate: Length, octaves: number? }
declare extern type Notes with
    function arp(self, options: Arp): Notes
    function below(self, pitch: Pitch): Notes
    function rhythm(self, steps: { Length }): Notes
end
declare Note: { C2: Pitch, C3: Pitch }
declare Length: { Eighth: Length }
declare input: Notes
declare function pattern(of: { step: Length, steps: { Pitch } }): Notes
";

    fn at(script: &str) -> Suggestions {
        let caret = script.find('|').unwrap();
        Checker::new(DEFINITIONS).unwrap().complete(&script.replace('|', ""), caret)
    }

    fn names(found: &Suggestions, kind: Kind) -> Vec<&str> {
        let mut names: Vec<&str> = found.list.iter().filter(|s| s.kind == kind).map(|s| s.name.as_str()).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn it_says_what_is_wrong_and_where() {
        let mut checker = Checker::new(DEFINITIONS).unwrap();
        assert_eq!(checker.check("return input:below(Note.C3):arp { rate = Length.Eighth }"), []);
        for (script, wrong, said) in [
            ("return input:below(Length.Eighth)", "Length.Eighth", "'Pitch'"),
            ("local a = 1\nreturn input:below(Note.C9)", "Note.C9", "C9"),
            ("return input:arp { rate = Length.Eighth, octavs = 2 }", "octavs", "no option 'octavs' here, only octaves, rate"),
            ("return input:arp { rate = \"1/8\" }", "\"1/8\"", "'Length'"),
            ("return input:arp { rate = Length.Eighth", "", "Expected"),
            ("return os.time()", "os", "os"),
        ] {
            let found = checker.check(script);
            assert!(found.iter().any(|p| script[p.at.clone()].contains(wrong) && p.text.contains(said)), "{script}: {found:?}");
        }
        assert_eq!(checker.check("local a = 1\nreturn input:below(Note.C9)")[0].line, 2);
        assert!(Checker::new("declare function").is_err());
    }

    #[test]
    fn it_suggests_what_goes_there() {
        assert_eq!(names(&at("return input:below(Note.|)"), Kind::Member), ["C2", "C3"]);
        let found = at("return input:below(Note.C3):be|");
        assert_eq!((names(&found, Kind::Member), found.word.clone()), (vec!["arp", "below", "rhythm"], 28..30));
        for script in ["return input:arp { | }", "return input:arp {\n    oct|\n}"] {
            let found = at(script);
            assert_eq!(names(&found, Kind::Option), ["octaves", "rate"], "{script}");
            assert!(found.list.iter().filter(|s| s.kind == Kind::Option).all(|s| s.owner == "Arp"), "{found:?}");
        }
        assert_eq!(names(&at("return input:arp { rate = Length.Eighth, | }"), Kind::Option), ["octaves"]);
        for (script, wanted) in [("return input:arp { rate = | }", "Length"), ("return input:below(|)", "Pitch"), ("return pattern { steps = { Note.C2, | } }", "Pitch"), ("return input:rhythm { | }", "Length")] {
            let found = at(script);
            assert_eq!(found.wanted.as_deref(), Some(wanted), "{script}");
            assert_eq!(names(&found, Kind::Option), [""; 0], "{script}");
        }
        assert!(names(&at("local bass = input\nreturn ba|"), Kind::Binding).contains(&"bass"));
    }

    #[test]
    fn a_script_runs_on_a_leash() {
        let prelude = "twice = function(x) if type(x) ~= 'number' then error('no number', 2) end return x * 2 end return function(made) return tostring(made) end";
        assert_eq!(run(prelude, "return twice(21)"), Ok("42".into()));
        let said = |script: &str| run(prelude, script).unwrap_err();
        assert_eq!(said("local a = 1\n  return twice('a')"), Problem { at: 14..31, line: 2, text: "no number".into() });
        assert!(said("while true do end").text.contains("too long"));
        assert!(said("local t = {} while true do t[#t + 1] = table.create(1000, 1) end").text.contains("memory"));
        assert!(said("local function f() return f() + 1 end return f()").text.contains("overflow"));
        for gone in WITHOUT {
            assert_eq!(run(prelude, &format!("return {gone}")), Ok("nil".into()), "{gone}");
        }
        assert!(said("twice = nil math.floor = nil").text.contains("readonly"));
        assert!(said("return (").text.contains("Expected"));
    }
}
