#![allow(clippy::expect_used)]
//! One test per bug that was found and fixed, written as a table.
//!
//! `docs/REVIEW.md` and `docs/friction-log.md` record what was broken. A fix
//! that is not in here is a fix nobody will notice breaking: these rows are the
//! behaviour each entry was about, stated as the output or the code a program
//! produces today. Each row names its entry so the two documents stay linked.
use midad_core::analyze;
use midad_core::runtime::Runtime;

const HEAD: &str = "---\nmdx: \"0.1\"\nmodule: t\n---\n";

fn run(body: &str) -> Result<String, String> {
    // A row may bring its own frontmatter (to declare permissions); otherwise
    // it gets the shared one.
    let src = if body.starts_with("---\n") { body.to_string() } else { format!("{HEAD}{body}") };
    let (prog, d) = analyze(&src);
    assert!(d.is_empty(), "static errors: {d:?}");
    let prog = prog.ok_or("no program")?;
    let mut rt = Runtime::new(&prog).map_err(|e| e.message)?;
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    rt.run_main().map_err(|e| e.message)?;
    Ok(rt.capture.unwrap_or_default())
}

fn codes(src: &str) -> Vec<&'static str> {
    let (_p, d) = analyze(src);
    d.iter().map(|d| d.code).collect()
}

/// A program that must print exactly this, and nothing else.
macro_rules! prints {
    ($( $name:ident : $src:expr => $want:expr ; )*) => {
        $(
            #[test]
            fn $name() {
                match run($src) {
                    Ok(got) => assert_eq!(got, $want, "output of:\n{}", $src),
                    Err(e) => panic!("expected output {:?}, got error {:?} for:\n{}", $want, e, $src),
                }
            }
        )*
    };
}

/// A program that must be refused with this code before it runs.
macro_rules! refused {
    ($( $name:ident : $src:expr => $code:expr ; )*) => {
        $(
            #[test]
            fn $name() {
                let got = codes($src);
                assert!(got.contains(&$code), "expected {}, got {:?} for:\n{}", $code, got, $src);
            }
        )*
    };
}

refused! {
    // The offset is optional, so one argument is a call and three are not.
    time_iso_with_three_arguments:
        "---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nprint(time.iso(0, \"+02:00\", \"x\"));\n```\n" => "E0243";
}

prints! {
    // #36: a string literal inside a hole in an attribute made the value scan
    // stop at the literal's own quote, and the template was refused as an
    // unclosed `{{`.
    a_string_in_an_attribute_hole_parses:
        "```html:page\ndiv(data-id=\"{{ get(p, \"id\") }}\") hi\n```\n```exec\nprint(html(\"page\", {\"p\": {\"id\": \"7\"}}));\n```\n"
        => "<div data-id=\"7\">hi</div>\n";

    // friction-log 2: json_get re-parsed the document on every call; json.at
    // walks an already-parsed value instead.
    json_at_walks_a_parsed_path:
        "```exec\nlet doc = json.parse(\"{{\\\"a\\\":{{\\\"b\\\":[10,20]}}}}\");\nprint(str(json.at(doc, \"a.b.1\")));\n```\n"
        => "20\n";

    // friction-log 3: json_get returned a string for every value, so a number
    // arrived as text and arithmetic on it failed at the next step.
    json_get_keeps_the_value_type:
        "```exec\nlet text = \"{{\\\"title\\\": \\\"Dune\\\", \\\"pages\\\": 412}}\";\nif let Some(n) = json_get(text, \"pages\") {\n  print(str(n));\n}\n```\n"
        => "412\n";

    // friction-log 1: no date or time functions at all.
    time_iso_of_the_epoch:
        "```exec\nprint(time.iso(0));\n```\n" => "1970-01-01T00:00:00.000Z\n";

    time_date_of_the_epoch:
        "```exec\nprint(time.date(0));\n```\n" => "1970-01-01\n";

    // The two renderings take an optional fixed offset, so a page can show a
    // local time without doing the arithmetic itself.
    time_iso_with_an_offset:
        "```exec\nprint(time.iso(0, \"+02:00\"));\n```\n" => "1970-01-01T02:00:00.000+02:00\n";

    time_date_with_an_offset_crosses_the_day:
        "```exec\nprint(time.date(0, \"-05:00\"));\n```\n" => "1969-12-31\n";

    // friction-log 1: time.parse returns an option and never aborts.
    time_parse_of_garbage_is_none:
        "```exec\nprint(str(is_some(time.parse(\"not a date\"))));\n```\n" => "false\n";

    // friction-log 10: int()/float() aborted on bad input. The parse form
    // returns None; int() itself still aborts, which is the documented split.
    int_parse_of_text_is_none:
        "```exec\nprint(str(is_some(int.parse(\"abc\"))));\n```\n" => "false\n";

    int_parse_of_a_number_is_some:
        "```exec\nif let Some(n) = int.parse(\"12\") {\n  print(str(n));\n}\n```\n" => "12\n";

    int_or_gives_a_fallback:
        "```exec\nprint(str(int_or(\"abc\", 7)));\n```\n" => "7\n";

    // The parse forms must behave the same in every backend; this is the
    // interpreter half, and bench/examples_parity.py is the other.
    split_keeps_every_field:
        "```exec\nlet xs = split(\"a,b,c\", \",\");\nprint(join(xs, \"-\"));\n```\n" => "a-b-c\n";

    // The three-value shapes people write constantly: option in, option out.
    unwrap_or_of_none_is_the_default:
        "```exec\nprint(unwrap_or(None, \"none\"));\n```\n" => "none\n";

    some_prints_with_its_payload:
        "```exec\nif let Some(n) = Some(3) {\n  print(str(n));\n}\n```\n" => "3\n";

    // checker: Result<T,E> used to resolve to `any`, which turned off `?`
    // inside the function that declared it.
    question_mark_inside_a_parameterised_result:
        "```fn\nfunction f(s: string): Result<number, string> {\n  let n = int.parse(s)?;\n  return Ok(n);\n}\n```\n```exec\nif let Ok(n) = f(\"4\") {\n  print(str(n));\n}\n```\n"
        => "4\n";

    // C1 in docs/REVIEW.md: read_file, write_file and http_get ignored the
    // permission system entirely, so any program could touch any file.
    a_granted_read_of_a_missing_file_is_none:
        "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  fs_read: [\"/definitely/not/here\"]\n---\n```exec\nif let Some(t) = read_file(\"/definitely/not/here\") {\n  print(t);\n} else {\n  print(\"none\");\n}\n```\n"
        => "none\n";

    // State is process-wide, and a value set in one block is visible in the
    // next; it used to be reset per block in the interpreter.
    state_is_visible_to_every_block:
        "```state\nn: number = 0\n```\n```exec\nn = n + 5;\nprint(str(n));\n```\n" => "5\n";
}

refused! {
    // C1: these calls were unchecked. Each must be refused before the program
    // runs, not at the moment it touches the disk or the network.
    read_file_without_the_grant:
        "---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nlet t = read_file(\"a.txt\");\n```\n" => "E0300";

    write_file_without_the_grant:
        "---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nlet ok = write_file(\"a.txt\", \"x\");\n```\n" => "E0300";

    http_get_without_the_grant:
        "---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nlet r = http_get(\"https://example.com\");\n```\n" => "E0300";

    // A computed target needs the wildcard granted explicitly; without it the
    // checker cannot know which path the call will use.
    computed_path_needs_the_wildcard:
        "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  fs_read: [\"a.txt\"]\n---\n```fn\nfunction f(p: string): option {\n  return read_file(p);\n}\n```\n```exec\nprint(str(f(\"a.txt\")));\n```\n" => "E0300";

    // H1 in docs/REVIEW.md: the native runtime enforced no permissions at all.
    // The wildcard refusal lives in the backends (crates/midad-native), so it
    // is asserted there rather than here; what belongs here is that a grant for
    // one host does not cover another.
    a_net_grant_does_not_cover_another_host:
        "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"https://example.com\"]\n---\n```exec\nlet r = http_get(\"https://elsewhere.test/x\");\n```\n" => "E0300";
}

// #41: `str` of an option printed `Some(12)` with nothing to say the page
// would show that. The output stays what it was; the warning is the fix.
#[test]
fn str_of_an_option_warns_and_still_prints() {
    let src = format!("{HEAD}```exec\nprint(str(int.parse(\"12\")));\n```\n");
    let (prog, d) = analyze(&src);
    assert!(d.iter().any(|x| x.code == "W011"), "expected W011, got {d:?}");
    let prog = prog.expect("no program");
    let mut rt = Runtime::new(&prog).expect("runtime");
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    rt.run_main().expect("run");
    assert_eq!(rt.capture.unwrap_or_default(), "Some(12)\n");
}

// #47: `none` is the spelling everyone reaches for, and the error has to say
// what to write instead of sending them looking for a missing import.
#[test]
fn none_says_use_is_none() {
    let src = format!("{HEAD}```exec\nlet r = read_file(\"a.txt\");\nif (r == none) {{\n  print(\"down\");\n}}\n```\n");
    let (_p, d) = analyze(&src);
    let hit = d.iter().find(|x| x.message.contains("`none` is not a value")).expect("a message about `none`");
    assert!(hit.help.as_deref().unwrap_or("").contains("is_none"), "the help should name is_none: {hit:?}");
}

// #45: a granted prefix covers every URL the concatenation can build, because
// the runtime checks the URL it actually requests against the same grant.
#[test]
fn a_granted_prefix_covers_a_computed_url() {
    let ok = "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  net: [\"http://127.0.0.1:8811\"]\n---\n```fn\nfunction get_it(path: string): option {\n  return http_get(\"http://127.0.0.1:8811/\" + path);\n}\n```\n".to_string();
    let d = analyze(&ok).1;
    assert!(!d.iter().any(|x| x.code == "E0300"), "a granted prefix should pass: {d:?}");
    let bad = ok.replace("http://127.0.0.1:8811/\" + path", "http://elsewhere.test/\" + path");
    let d = analyze(&bad).1;
    assert!(d.iter().any(|x| x.code == "E0300"), "a prefix the grant does not cover must still be refused: {d:?}");
    // A prefix that does not close the authority is refused: `"http://h:1" +
    // "@evil.test"` is a different host, and a native build has no net check at
    // run time.
    let open_host = ok.replace("http://127.0.0.1:8811/\" + path", "http://127.0.0.1:8811\" + path");
    let d = analyze(&open_host).1;
    assert!(d.iter().any(|x| x.code == "E0300"), "a prefix without the slash must be refused: {d:?}");
}
