#![allow(clippy::expect_used)]
use midad_core::analyze;

fn codes(src: &str) -> Vec<(&'static str, usize)> {
    let (_, d) = analyze(src);
    d.iter().map(|d| (d.code, d.line_col(src).0)).collect()
}

const HEAD: &str = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  fs_read: [\"ok.txt\"]\n---\n";

fn with(body: &str) -> String {
    format!("{HEAD}{body}")
}

#[test]
fn reference_example_is_clean() {
    let src = include_str!("../../../examples/greeter.md");
    let (prog, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    let p = prog.is_some_and(|p| p.functions.len() == 2 && p.states.len() == 3 && p.intents.len() == 1);
    assert!(p);
}

#[test]
fn both_version_keys_are_accepted_and_both_at_once_is_an_error() {
    // the spelling every file uses now
    let (p, d) = analyze("---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\nprint(\"x\");\n```\n");
    assert!(d.is_empty(), "{d:?}");
    assert!(p.is_some());
    // the spelling files used before the rename: unchanged behaviour
    let (p, d) = analyze("---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nprint(\"x\");\n```\n");
    assert!(d.is_empty(), "{d:?}");
    assert!(p.is_some());
    // both at once is a mistake to report, not a preference to guess
    let (_, d) = analyze("---\nmidad: \"0.1\"\nmdx: \"0.1\"\nmodule: t\n---\n");
    assert_eq!(d.first().map(|d| d.code), Some("E0006"));
}

#[test]
fn plain_markdown_is_never_executable() {
    let src = include_str!("../../../examples/plain.md");
    let (prog, d) = analyze(src);
    assert!(prog.is_none());
    assert_eq!(d.first().map(|d| d.code), Some("E0001"));
    // also: frontmatter present but without the `midad` key
    let src2 = "---\ntitle: blog\n---\n```exec\nprint(\"x\");\n```\n";
    assert_eq!(codes(src2).first().map(|c| c.0), Some("E0001"));
}

#[test]
fn unknown_frontmatter_key_rejected() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\nbogus: 1\n---\n";
    assert_eq!(codes(src), vec![("E0005", 4)]);
}

#[test]
fn type_mismatch_has_line_number() {
    // HEAD is 6 lines; fence is line 7; first body line is line 8
    let src = with("```exec\nlet x = 1;\nx = \"s\";\n```\n");
    assert_eq!(codes(&src), vec![("E0230", 9)]);
}

#[test]
fn const_reassignment_rejected() {
    let src = with("```exec\nconst x = 1;\nx = 2;\n```\n");
    assert_eq!(codes(&src), vec![("E0234", 9)]);
}

#[test]
fn int_literal_not_float() {
    let src = with("```state\nratio: float = 1;\n```\n```exec\nprint(\"x\");\n```\n");
    assert_eq!(codes(&src), vec![("E0230", 8)]);
}

#[test]
fn missing_permission_detected() {
    let src = with("```exec\nlet a = fs.read(\"secret.txt\");\nlet b = fs.read(\"ok.txt\");\n```\n");
    assert_eq!(codes(&src), vec![("E0300", 8)]);
    let net = with("```exec\nlet a = fs.write(\"x\", \"y\");\n```\n");
    assert_eq!(codes(&net), vec![("E0300", 8)]);
}

#[test]
fn computed_target_needs_wildcard() {
    let src = with("```exec\nlet p = \"ok.txt\";\nlet a = fs.read(p);\n```\n");
    assert_eq!(codes(&src), vec![("E0300", 9)]);
}

#[test]
fn ai_and_ffi_need_permissions() {
    let src = with("```ai:intent\nname: m\noutput: string\nprompt: hi\n```\n```native:c\nlib: libm.so\nsymbol: cos\nsig: (float) -> float\n```\n```exec\nprint(\"x\");\n```\n");
    let c: Vec<_> = codes(&src).into_iter().map(|c| c.0).collect();
    assert_eq!(c, vec!["E0301", "E0302"]);
}

#[test]
fn undefined_names_and_arity() {
    let src = with("```exec\nprint(y);\nfoo(1);\nprint(\"a\", \"b\");\n```\n");
    assert_eq!(codes(&src), vec![("E0241", 8), ("E0242", 9), ("E0243", 10)]);
}

#[test]
fn missing_return_path() {
    let src = with("```fn\nfunction f(n: number): number {\n  if (n > 0) {\n    return 1;\n  }\n}\n```\n```exec\nprint(str(f(1)));\n```\n");
    assert_eq!(codes(&src), vec![("E0210", 8)]);
}

#[test]
fn unterminated_blocks_and_strings() {
    let src = with("```exec\nif (true) {\nprint(\"a\");\n```\n");
    assert_eq!(codes(&src), vec![("E0162", 8)]);
    let s2 = with("```exec\nprint(\"abc)\n```\n");
    assert_eq!(codes(&s2), vec![("E0100", 8)]); // no second "no entry point": the exec block exists
}

#[test]
fn typescript_constructs_name_themselves_and_say_what_to_write() {
    // Each of these reported "unexpected character" and left the reader to work
    // out what the language wanted instead. The message names the construct and
    // the help line says what to write here.
    let check = |body: &str, msg: &str, help: &str| {
        let src = with(body);
        let (_, d) = analyze(&src);
        let e = d.first().unwrap_or_else(|| panic!("no diagnostic for {body}"));
        assert_eq!(e.code, "E0100", "{body}");
        assert!(e.message.contains(msg), "message was {:?}", e.message);
        let h = e.help.as_deref().unwrap_or("");
        assert!(h.contains(help), "help was {h:?} for {body}");
        assert!(e.len > 0, "no span for {body}");
    };
    check("```exec\nlet s = \"a\";\nprint(str(s === \"a\"));\n```\n", "no `===`", "write `==`");
    check("```exec\nlet n = 3;\nprint(`n is 3`);\n```\n", "template literals", "str(x)");
    check("```exec\nlet m = {\"a\": 1};\nprint(str(m?.a));\n```\n", "no `?.`", "unwrap_or");
    check("```exec\nlet f = (x) => x + 1;\n```\n", "arrow functions", "function f(");
}

#[test]
fn compound_assignment_is_sugar_for_the_plain_form() {
    // `x += e` is `x = x + e`, resolved in the parser, so the tree walker, the
    // VM and both native backends see the same statement and cannot disagree.
    for (op, sign) in [("+=", "+"), ("-=", "-"), ("*=", "*")] {
        let src = with(&format!("```exec\nlet x = 8;\nx {op} 2;\nprint(str(x));\n```\n"));
        let (prog, d) = analyze(&src);
        assert!(d.is_empty(), "{op}: {d:?}");
        assert!(prog.is_some(), "{op} did not parse");
        let _ = sign;
    }
    // `x /= 2` is `x = x / 2`, and `/` is real division, so on a `number`
    // variable it is a type error rather than a silent integer divide.
    let src = with("```exec\nlet x = 8;\nx /= 2;\nprint(str(x));\n```\n");
    let (_, d) = analyze(&src);
    assert!(d.iter().any(|d| !d.is_warning()), "`/=` on a number must be refused: {d:?}");
    // The postfix form is a statement, not an expression: `y = i++` stays an
    // error, which is deliberate rather than an oversight.
    for op in ["++", "--"] {
        let src = with(&format!("```exec\nlet i = 8;\ni{op};\nprint(str(i));\n```\n"));
        let (prog, d) = analyze(&src);
        assert!(d.is_empty(), "{op}: {d:?}");
        assert!(prog.is_some(), "{op} did not parse");
    }
    let src = with("```exec\nlet i = 1;\nlet y = i++;\n```\n");
    let (_, d) = analyze(&src);
    assert!(!d.is_empty(), "`y = i++` must stay an error");
}

#[test]
fn a_block_written_on_one_line_parses() {
    // `if (i == 2) { break; }` used to report "needs a condition and an
    // opening brace", pointing at a brace that was already there.
    let src = with("```exec\nlet i = 0;\nwhile (i < 5) {\n  i++;\n  if (i == 2) { break; }\n  if (i == 3) { continue; }\n  print(i);\n}\nlet n = 0;\nwhile (n < 3) { n++; }\nprint(n);\n```\n");
    let (_, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
}

#[test]
fn a_one_line_body_still_reports_a_bad_statement() {
    let src = with("```exec\nlet i = 0;\nif (i == 0) { i+++; }\n```\n");
    let (_, d) = analyze(&src);
    assert!(!d.is_empty(), "a malformed body should still be reported");
}

#[test]
fn entry_point_rules() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\nentry: nope\n---\n```fn\nfunction a() {\n  print(\"x\");\n}\n```\n";
    assert_eq!(codes(src).first().map(|c| c.0), Some("E0220"));
}

#[test]
fn type_declarations_are_recorded() {
    let src = with("```types\ntype UserId = number;\ninterface User {\n  id: number;\n}\n```\n```exec\nprint(\"x\");\n```\n");
    let (prog, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let p = prog.expect("program");
    assert_eq!(p.type_decls.len(), 2);
}

#[test]
fn interface_fields_may_end_with_a_comma() {
    // A row is usually written with commas, the way a map literal is, and the
    // separator used to be `;` only: `when: string,` parsed as the type
    // `string,` and was reported as an unknown type.
    let src = with(
        "```types\ninterface branch {\n  when: string,\n  how: string,\n  rule: string\n}\n```\n```exec\nprint(\"x\");\n```\n",
    );
    let (prog, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let p = prog.expect("program");
    let fields = match &p.type_decls[0].kind {
        midad_core::ast::TypeDeclKind::Interface(f) => f.clone(),
        other => panic!("expected an interface, got {other:?}"),
    };
    assert_eq!(fields.len(), 3, "{fields:?}");
    assert_eq!(fields[0], ("when", midad_core::ast::Type::Str));
    assert_eq!(fields[2], ("rule", midad_core::ast::Type::Str));
}

#[test]
fn never_panics_on_garbage() {
    let mut seed: u64 = 0x9E3779B97F4A7C15;
    let alphabet: Vec<char> = "---\n`:=()[]{}\"\\+*/<>letsifndwhrk0123456789 .\u{0627}é".chars().collect();
    for _ in 0..3000 {
        let mut s = String::from(if seed & 1 == 0 { "---\nmdx: \"0.1\"\nmodule: m\n---\n```exec\n" } else { "" });
        for _ in 0..(seed % 120) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push(alphabet[(seed % alphabet.len() as u64) as usize]);
        }
        let (_, d) = analyze(&s);
        for x in d {
            let _ = x.line_col(&s);
        }
    }
}

#[test]
fn question_mark_rejected_on_non_option() {
    let src = with("```fn\nfunction bad(): string? {\n  return Some(len(\"abc\")?);\n}\n```\n```exec\nprint(\"x\");\n```\n");
    let c = codes(&src);
    assert!(c.iter().any(|(code, _)| *code == "E0245"), "{c:?}");
}

#[test]
fn question_mark_rejected_in_non_option_function() {
    let src = with("```fn\nfunction bad(): string {\n  let v = read_file(\"/definitely/missing-midad-file\")?;\n  return v;\n}\n```\n```exec\nprint(\"x\");\n```\n");
    let c = codes(&src);
    assert!(c.iter().any(|(code, _)| *code == "E0246"), "{c:?}");
}

#[test]
fn file_and_net_builtins_need_permission() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nprint(unwrap_or(read_file(\"/etc/passwd\"), \"x\"));\nprint(str(write_file(\"/tmp/x\", \"y\")));\nprint(unwrap_or(http_get(\"https://example.com\"), \"x\"));\n```\n";
    let c = codes(src);
    let n = c.iter().filter(|(code, _)| *code == "E0300").count();
    assert_eq!(n, 3, "{c:?}");
}

#[test]
fn computed_file_target_needs_wildcard() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  fs_read: [\"ok.txt\"]\n---\n```fn\nfunction f(p: string): string? {\n  return read_file(p);\n}\n```\n```exec\nprint(\"x\");\n```\n";
    let c = codes(src);
    assert!(c.iter().any(|(code, _)| *code == "E0300"), "{c:?}");
}

#[test]
fn net_grant_covers_paths_under_the_host() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"https://example.com\"]\n---\n```exec\nprint(unwrap_or(http_get(\"https://example.com/a/b\"), \"x\"));\n```\n";
    let c = codes(src);
    assert!(c.is_empty(), "{c:?}");
}

#[test]
fn net_grant_does_not_cover_another_host() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"https://example.com\"]\n---\n```exec\nprint(unwrap_or(http_get(\"https://evil.test/a\"), \"x\"));\n```\n";
    let c = codes(src);
    assert!(c.iter().any(|(code, _)| *code == "E0300"), "{c:?}");
}

// The tests below check what the analyzer records, not only which codes it
// reports. A checker that stays quiet on a valid program while dropping the
// declaration it just accepted would pass every error-code test and still be
// useless to every backend, so the program the analyzer returns is asserted
// too.

#[test]
fn state_declarations_are_recorded_with_their_initial_values() {
    let src = with("```state\ncount: number = 0\nlabel: string = \"none\"\n```\n```exec\nprint(label);\n```\n");
    let (p, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let p = p.expect("program");
    let names: Vec<&str> = p.states.iter().map(|s| s.name).collect();
    assert_eq!(names, ["count", "label"]);
}

#[test]
fn native_bridge_signature_is_recorded() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  ffi: [\"libm.so.6\"]\n---\n```native:cos\nlib: libm.so.6\nsymbol: cos\nsig: (float) -> float\n```\n```exec\nprint(str(cos(0.0)));\n```\n";
    let (p, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    let p = p.expect("program");
    assert_eq!(p.natives.len(), 1);
    let n = &p.natives[0];
    assert_eq!((n.name, n.lib, n.symbol), ("cos", "libm.so.6", "cos"));
    assert_eq!(n.params.len(), 1);
}

#[test]
fn intent_records_its_output_type_and_fallback() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  ai: true\n---\n```ai:intent\nname: mood\ninput: text: string\noutput: string\nprompt: say the mood\nfallback: \"neutral\"\n```\n```exec\nprint(mood(\"hi\"));\n```\n";
    let (p, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    let p = p.expect("program");
    assert_eq!(p.intents.len(), 1);
    let i = &p.intents[0];
    assert_eq!(i.name, "mood");
    assert_eq!(i.params.len(), 1);
    assert_eq!(i.prompt, "say the mood");
    assert!(i.fallback.is_some());
}

#[test]
fn routes_and_commands_are_recorded() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  listen: [\"127.0.0.1:8080\"]\n---\n```route:GET /items/:id\nreturn respond(200, \"x\");\n```\n```command:hello\nprint(\"hi\");\n```\n";
    let (p, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    let p = p.expect("program");
    assert_eq!(p.routes.len(), 1);
    assert_eq!((p.routes[0].method, p.routes[0].path), ("GET", "/items/:id"));
    assert_eq!(p.commands.len(), 1);
    assert_eq!(p.commands[0].name, "hello");
}

#[test]
fn html_template_is_recorded_with_its_nodes() {
    let src = with("```html:row\nli.item static text\n```\n```exec\nprint(html(\"row\"));\n```\n");
    let (p, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let p = p.expect("program");
    assert_eq!(p.html.len(), 1);
    assert_eq!(p.html[0].name, "row");
    assert!(!p.html[0].nodes.is_empty(), "template parsed to no nodes");
}

#[test]
fn analysis_of_the_same_source_is_deterministic() {
    // A checker that carries state between runs reports different codes the
    // second time; this is cheap to assert and would be silent otherwise.
    let src = with("```exec\nlet x = 1;\nif x {\n  print(\"a\");\n}\nlet y = undefined_name;\n```\n");
    let first: Vec<&'static str> = codes(&src).into_iter().map(|(c, _)| c).collect();
    let second: Vec<&'static str> = codes(&src).into_iter().map(|(c, _)| c).collect();
    assert_eq!(first, second);
    assert!(!first.is_empty());
}

#[test]
fn a_valid_program_that_uses_several_features_reports_nothing() {
    let src = with("```state\ncount: number = 0\n```\n```fn\nfunction add(a: number, b: number): number {\n  return a + b;\n}\n```\n```html:row\nli {{ v }}\n```\n```exec\nlet xs = [1, 2, 3];\nlet total = 0;\nlet i = 0;\nwhile (i < len(xs)) {\n  total = add(total, at(xs, i));\n  i = i + 1;\n}\nlet m = {\"k\": \"v\"};\nlet j = json.parse(\"{{\\\"a\\\":1}}\");\nlet v = \"x\";\nlet row = html(\"row\");\nprint(str(total) + get(m, \"k\") + row + str(j));\n```\n");
    let (p, d) = analyze(&src);
    assert!(d.is_empty(), "a valid program reported {d:?}");
    assert!(p.is_some());
}

#[test]
fn the_reported_line_is_the_offending_statement() {
    // HEAD is 6 lines and the fence is line 7, so the offending statement is
    // file line 10: not the line of the block, not the first line of the body.
    let src = with("```exec\nlet a = 1;\nlet b = \"two\";\nlet c = a + b;\n```\n");
    let found = codes(&src);
    let mismatch = found
        .iter()
        .find(|(code, _)| *code == "E0230")
        .unwrap_or_else(|| panic!("no arithmetic error reported: {found:?}"));
    assert_eq!(mismatch.1, 10, "reported line {} for {found:?}", mismatch.1);
}

#[test]
fn parameterised_result_and_option_keep_their_kind() {
    // `Result<number, string>` used to resolve to `any`, which turned off the
    // `?` check inside the very function that declared it. The payload types
    // are not tracked, but the kind has to survive.
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```fn\nfunction f(s: string): Result<number, string> {\n  let n = int.parse(s)?;\n  return Ok(n);\n}\nfunction g(s: string): Option<number> {\n  let n = int.parse(s)?;\n  return Some(n);\n}\n```\n```exec\nif let Ok(n) = f(\"1\") {\n  print(str(n));\n}\nif let Some(m) = g(\"2\") {\n  print(str(m));\n}\n```\n";
    let (p, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    assert!(p.is_some());
}

/// A parameter declared `any` accepts a value of any type. Argument checking
/// used to compare types for equality, so `function ok(body: any)` accepted a
/// literal `any` and refused a list: the one thing `any` exists to allow. A
/// framework helper cannot be written without this.
#[test]
fn an_any_parameter_accepts_every_type() {
    let src = with(
        "```fn\nfunction wrap(x: any): map {\n  return respond(200, x);\n}\n```\n```exec\nprint(str(wrap([1, 2])));\nprint(str(wrap({\"a\": 1})));\nprint(str(wrap(\"s\")));\n```\n",
    );
    let (_, diags) = analyze(&src);
    assert!(diags.is_empty(), "an `any` parameter must accept a value of any type: {diags:?}");
}

// ---- functions as arguments (`fn` parameters) ----

const HOF_FUNCS: &str = "```fn\nfunction double(n: number): number {\n  return n * 2;\n}\n\nfunction twice(f: fn, x: number): number {\n  return f(f(x));\n}\n```\n";

fn hof(exec: &str) -> String {
    with(&format!("{HOF_FUNCS}\n```exec\n{exec}\n```\n"))
}

#[test]
fn a_function_name_can_be_passed_to_an_fn_parameter() {
    let src = hof("print(str(twice(double, 3)));");
    let (p, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let p = p.expect("program");
    // the generic is gone and one specialized copy took its place
    assert!(p.functions.iter().all(|f| f.params.iter().all(|x| x.1 != midad_core::ast::Type::Func)));
    assert!(p.functions.iter().any(|f| f.name == "twice__double"));
    assert!(!p.functions.iter().any(|f| f.name == "twice"));
}

#[test]
fn each_distinct_function_gets_one_copy() {
    let src = with(&format!(
        "{HOF_FUNCS}\n```fn\nfunction inc(n: number): number {{\n  return n + 1;\n}}\n```\n\n```exec\nprint(str(twice(double, 1)));\nprint(str(twice(double, 2)));\nprint(str(twice(inc, 2)));\n```\n"
    ));
    let (p, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let names: Vec<&str> = p.expect("program").functions.iter().map(|f| f.name).filter(|n| n.starts_with("twice")).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn a_computed_argument_for_an_fn_parameter_is_refused() {
    let src = hof("print(str(twice(1 + 2, 3)));");
    assert!(codes(&src).iter().any(|(c, _)| *c == "E0342"), "{:?}", codes(&src));
}

#[test]
fn a_function_name_is_not_a_value() {
    let src = hof("let g = double;\nprint(str(g));");
    assert!(codes(&src).iter().any(|(c, _)| *c == "E0341"), "{:?}", codes(&src));
}

#[test]
fn fn_is_only_a_parameter_type() {
    let src = with("```fn\nfunction pick(n: number): fn {\n  return n;\n}\n```\n\n```exec\nprint(\"x\");\n```\n");
    assert!(codes(&src).iter().any(|(c, _)| *c == "E0343"), "{:?}", codes(&src));
}

#[test]
fn the_wrong_number_of_arguments_to_a_generic_is_named() {
    let src = hof("print(str(twice(double)));");
    assert!(codes(&src).iter().any(|(c, _)| *c == "E0344"), "{:?}", codes(&src));
}

#[test]
fn a_generic_that_is_never_called_is_reported_not_silently_unchecked() {
    let src = with(&format!("{HOF_FUNCS}\n```exec\nprint(\"x\");\n```\n"));
    assert!(codes(&src).iter().any(|(c, _)| *c == "W009"), "{:?}", codes(&src));
}

#[test]
fn a_type_error_in_the_copy_is_reported_where_the_body_is() {
    // `shout` returns a string, so `f(f(x)) ` in a number context fails once
    // `twice` is instantiated with it.
    let src = with(&format!(
        "{HOF_FUNCS}\n```fn\nfunction shout(s: string): string {{\n  return s + \"!\";\n}}\n```\n\n```exec\nprint(str(twice(shout, 3)));\n```\n"
    ));
    let (_, d) = analyze(&src);
    let e = d.iter().find(|d| d.code == "E0230").expect("a type error");
    let help = e.help.clone().unwrap_or_default();
    assert!(help.contains("`f` = `shout`"), "{help}");
}

#[test]
fn calling_a_function_passed_by_name_cannot_exceed_the_programs_permissions() {
    // The permission grant is program-wide and the copy is ordinary code, so a
    // `read_file` reached through an `fn` argument is checked like any other.
    let src = with(
        "```fn\nfunction slurp(p: string): string {\n  return read_file(p);\n}\n\nfunction apply(f: fn, p: string): string {\n  return f(p);\n}\n```\n\n```exec\nprint(apply(slurp, \"secret.txt\"));\n```\n",
    );
    let c = codes(&src);
    assert!(c.iter().any(|(code, _)| *code == "E0300"), "{c:?}");
}

#[test]
fn a_fn_parameter_cannot_be_shadowed_or_reassigned() {
    let src = with("```fn\nfunction bad(f: fn, x: number): number {\n  let f = 3;\n  return x;\n}\n```\n\n```fn\nfunction one(n: number): number {\n  return n;\n}\n```\n\n```exec\nprint(str(bad(one, 1)));\n```\n");
    assert!(codes(&src).iter().any(|(c, _)| *c == "E0345"), "{:?}", codes(&src));
}

#[test]
fn a_variable_named_like_a_function_is_not_silently_taken_for_it() {
    let src = hof("let double = 5;\nprint(str(twice(double, 3)));");
    assert!(codes(&src).iter().any(|(c, _)| *c == "E0346"), "{:?}", codes(&src));
}

#[test]
fn a_template_can_pass_a_function_name_too() {
    let src = with("```fn\nfunction double(n: number): number {\n  return n * 2;\n}\n\nfunction twice(f: fn, x: number): number {\n  return f(f(x));\n}\n```\n\n```html:page\np {{ str(twice(double, 2)) }}\n```\n\n```exec\nprint(html(\"page\"));\n```\n");
    assert!(codes(&src).is_empty(), "{:?}", codes(&src));
}

// ---- diagnostics for constructs midad does not have ----

fn exec(body: &str) -> String {
    with(&format!("```exec\n{body}\n```\n"))
}

fn first_help(src: &str, code: &str) -> String {
    let (_, d) = analyze(src);
    d.iter().find(|d| d.code == code).and_then(|d| d.help.clone()).unwrap_or_default()
}

#[test]
fn a_ternary_is_named_not_reported_as_a_stray_token() {
    let src = exec("let x = 5;\nlet y = x > 0 ? 1 : 2;\nprint(str(y));");
    let (_, d) = analyze(&src);
    assert!(d.iter().any(|d| d.message.contains("no `?:`")), "{d:?}");
}

#[test]
fn a_failed_let_does_not_report_every_later_use_as_unknown() {
    let src = exec("let x = 5;\nlet y = x > 0 ? 1 : 2;\nprint(str(y));\nprint(str(y));");
    let (_, d) = analyze(&src);
    assert_eq!(d.len(), 1, "one root cause, one error: {d:?}");
}

#[test]
fn a_bad_statement_in_exec_does_not_also_claim_there_is_no_entry_point() {
    let src = exec("for (let i = 0; i < 3; i = i + 1) {\n  print(str(i));\n}");
    let (_, d) = analyze(&src);
    assert!(!d.iter().any(|d| d.code == "E0222"), "{d:?}");
    assert!(d.iter().any(|d| d.code == "E0166"), "{d:?}");
}

#[test]
fn a_let_whose_value_is_wrong_still_binds_its_name() {
    let src = exec("let y = len(3);\nprint(str(y));");
    let (_, d) = analyze(&src);
    assert!(!d.iter().any(|d| d.code == "E0241"), "{d:?}");
}

#[test]
fn for_diagnostics_say_what_to_write() {
    assert!(first_help(&exec("let xs = [1];\nfor x of xs {\n  print(str(x));\n}"), "E0166").contains("`in`"));
    assert!(first_help(&exec("for i in 0..3 {\n  print(str(i));\n}"), "E0166").contains("while"));
    assert!(first_help(&exec("let xs = [1];\nfor (x in xs) {\n  print(str(x));\n}"), "E0166").contains("parentheses"));
    let (_, d) = analyze(&exec("for x in 3 {\n  print(str(x));\n}"));
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(d[0].message.contains("`for` loops over a list"), "{d:?}");
}

#[test]
fn exponent_literal_gets_a_clear_message() {
    for lit in ["1e21", "2.5E-3", "1e+9"] {
        let (_, d) = analyze(&exec(&format!("let x = {lit};\nprint(str(x));")));
        assert_eq!(d.len(), 1, "{lit}: {d:?}");
        assert!(d[0].message.contains("exponent notation"), "{lit}: {d:?}");
    }
    // an identifier that merely starts with e after a number is not an exponent
    let (_, d) = analyze(&exec("let x = 1 + 2;\nprint(str(x));"));
    assert!(d.is_empty(), "{d:?}");
}

#[test]
fn mixing_number_and_float_is_refused_with_the_fix() {
    for op in ["==", "+", "<"] {
        let (_, d) = analyze(&exec(&format!("let a = 1;\nlet b = 1.0;\nprint(str(a {op} b));")));
        assert_eq!(d.iter().filter(|d| d.code == "E0230").count(), 1, "{op}: {d:?}");
        assert!(d.iter().any(|d| d.help.as_deref().is_some_and(|h| h.contains("float(a)"))), "{op}: {d:?}");
    }
}

#[test]
fn a_misspelled_block_tag_is_named_instead_of_vanishing() {
    let bad = "---\nmidad: \"0.1\"\nmodule: t\n---\n\n```fnx\nfunction nope(): int { return 1; }\n```\n\n```exec\nprint(\"ran\");\n```\n";
    let (_, d) = midad_core::analyze(bad);
    let w = d.iter().find(|x| x.code == "W010").unwrap_or_else(|| panic!("a misspelled tag must be named: {d:?}"));
    assert!(w.message.contains("fnx"), "{:?}", w.message);
    assert!(w.help.as_deref().is_some_and(|h| h.contains("`fn`")), "{:?}", w.help);

    // The two shapes the issue named: the old command spelling and a colon in
    // the wrong place.
    for (tag, want) in [("cmd:hello", "command"), ("fn:x", "fn")] {
        let src = format!("---\nmidad: \"0.1\"\nmodule: t\n---\n\n```{tag}\nprint(\"x\");\n```\n\n```exec\nprint(\"ran\");\n```\n");
        let (_, d) = midad_core::analyze(&src);
        let w = d.iter().find(|x| x.code == "W010").unwrap_or_else(|| panic!("{tag}: {d:?}"));
        assert!(w.help.as_deref().is_some_and(|h| h.contains(want)), "{tag}: {:?}", w.help);
    }

    // Documentation fences are not typos, and neither is a block kind.
    for tag in ["sh", "json", "text", "html", "python", "output", "requests", "midad"] {
        let src = format!("---\nmidad: \"0.1\"\nmodule: t\n---\n\n```{tag}\nexample\n```\n\n```exec\nprint(\"ran\");\n```\n");
        let (_, d) = midad_core::analyze(&src);
        assert!(d.iter().all(|x| x.code != "W010"), "{tag}: {d:?}");
    }
}

#[test]
fn a_hole_on_an_option_or_a_result_is_a_static_error() {
    // `str(o)` on an option prints `Some(1)` or `None`, which is why it warns.
    // A hole in a string is the same surprise with no call in sight, so there it
    // is an error: the program says what it wants printed, or it does not build.
    let opt = with("```exec\nlet o = Some(1);\nprint(\"v {o}\");\n```\n");
    assert_eq!(codes(&opt), vec![("E0262", 9)]);
    let res = with("```exec\nlet r = int.parse(\"x\");\nprint(\"v {r}\");\n```\n");
    assert_eq!(codes(&res), vec![("E0262", 9)]);
    // An explicit `str(o)` is a call the program wrote, so it keeps the warning.
    let explicit = with("```exec\nlet o = Some(1);\nprint(str(o));\n```\n");
    assert_eq!(codes(&explicit), vec![("W011", 9)]);
}
