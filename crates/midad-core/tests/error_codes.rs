//! One test per diagnostic code: a program that must produce that code.
//!
//! These are the codes that had no test asserting them (bench/score.py counts
//! exactly this). Each case is a source string and the code it must report;
//! the test fails if the code does not appear, so a check that stops firing is
//! caught here rather than in a user's program.
use midad_core::analyze;

fn codes(src: &str) -> Vec<&'static str> {
    let (_prog, diags) = analyze(src);
    diags.iter().map(|d| d.code).collect()
}

fn expect(code: &str, src: &str) {
    let got = codes(src);
    assert!(
        got.contains(&code),
        "expected {code}, got {got:?} for source:\n{src}"
    );
}

const HEAD: &str = "---\nmidad: \"0.1\"\nmodule: t\n---\n";

#[test]
fn e0002_frontmatter_never_closed() {
    expect("E0002", "---\nmidad: \"0.1\"\nmodule: t\n\n```exec\nprint(1);\n```\n");
}

#[test]
fn e0003_unsupported_version() {
    expect("E0003", "---\nmidad: \"9.9\"\nmodule: t\n---\n\n```exec\nprint(1);\n```\n");
}

#[test]
fn e0004_invalid_module_name() {
    expect("E0004", "---\nmidad: \"0.1\"\nmodule: \"not a name\"\n---\n\n```exec\nprint(1);\n```\n");
}

/// A midad string is a reference-counted object, not a `char *`, and there is
/// no conversion yet: a string in an extern signature is refused by name rather
/// than passed as a pointer that would be wrong.
#[test]
fn e0306_a_string_cannot_cross_into_c() {
    expect(
        "E0306",
        &format!("{HEAD}```fn\nextern \"C\" fn strlen(s: string): number;\n```\n```exec\nprint(1);\n```\n"),
    );
}

#[test]
fn e0306_a_string_cannot_cross_back_from_c() {
    expect(
        "E0306",
        &format!("{HEAD}```fn\nextern \"C\" fn getenv(name: number): string;\n```\n```exec\nprint(1);\n```\n"),
    );
}

#[test]
fn e0120_state_without_initial_value() {
    expect("E0120", &format!("{HEAD}\n```state\ncount: number;\n```\n"));
}

#[test]
fn e0121_unknown_type() {
    expect("E0121", &format!("{HEAD}\n```state\ncount: wat = 1;\n```\n"));
}

#[test]
fn e0161_if_without_condition() {
    expect("E0161", &format!("{HEAD}\n```exec\nif {{\n  print(1);\n}}\n```\n"));
}

#[test]
fn e0164_bad_if_let_pattern() {
    expect("E0164", &format!("{HEAD}\n```exec\nif let Nope(x) = none() {{\n  print(1);\n}}\n```\n"));
}

#[test]
fn e0170_unknown_http_method() {
    expect("E0170", &format!("{HEAD}\n```route:FETCH /x\nreturn respond(200, {{}});\n```\n"));
}

#[test]
fn e0171_route_path_without_slash() {
    expect("E0171", &format!("{HEAD}\n```route:GET x\nreturn respond(200, {{}});\n```\n"));
}

#[test]
fn e0200_duplicate_definition() {
    expect(
        "E0200",
        &format!("{HEAD}\n```fn\nfunction f(): number {{\n  return 1;\n}}\nfunction f(): number {{\n  return 2;\n}}\n```\n"),
    );
}

#[test]
fn e0201_state_declared_twice() {
    expect("E0201", &format!("{HEAD}\n```state\ncount: number = 0;\ncount: number = 1;\n```\n"));
}

#[test]
fn e0202_state_initializer_not_literal() {
    expect("E0202", &format!("{HEAD}\n```fn\nfunction f(): number {{ return 1; }}\n```\n\n```state\ncount: number = f();\n```\n"));
}

#[test]
fn e0203_redeclared_local() {
    expect("E0203", &format!("{HEAD}\n```exec\nlet a = 1;\nlet a = 2;\nprint(str(a));\n```\n"));
}

#[test]
fn e0204_duplicate_route() {
    expect(
        "E0204",
        &format!("{HEAD}\npermissions:\n  listen: [\"127.0.0.1:8788\"]\n\n```route:GET /x\nreturn respond(200, {{}});\n```\n\n```route:GET /x\nreturn respond(200, {{}});\n```\n"),
    );
}

#[test]
fn e0210_function_missing_return() {
    expect("E0210", &format!("{HEAD}\n```fn\nfunction f(n: number): number {{\n  if (n > 0) {{\n    return 1;\n  }}\n}}\n```\n"));
}

#[test]
fn e0220_entry_point_undefined() {
    expect("E0220", "---\nmidad: \"0.1\"\nmodule: t\nentry: missing\n---\n\n```fn\nfunction other() { print(1); }\n```\n");
}

#[test]
fn e0222_no_entry_point() {
    expect("E0222", &format!("{HEAD}\n```fn\nfunction helper(): number {{ return 1; }}\n```\n"));
}

#[test]
fn e0231_binding_a_void_value() {
    expect(
        "E0231",
        &format!("{HEAD}\n```fn\nfunction f() {{\n  print(1);\n}}\n```\n\n```exec\nlet x = f();\n```\n"),
    );
}

#[test]
fn e0232_return_needs_a_value() {
    expect("E0232", &format!("{HEAD}\n```fn\nfunction f(): number {{\n  return;\n}}\n```\n"));
}

#[test]
fn e0234_assign_to_const() {
    expect("E0234", &format!("{HEAD}\n```exec\nconst a = 1;\na = 2;\nprint(str(a));\n```\n"));
}

#[test]
fn e0240_assign_to_undeclared() {
    expect("E0240", &format!("{HEAD}\n```exec\nnope = 1;\n```\n"));
}

#[test]
fn e0241_unknown_variable() {
    expect("E0241", &format!("{HEAD}\n```exec\nprint(str(missing));\n```\n"));
}

#[test]
fn e0242_unknown_function() {
    expect("E0242", &format!("{HEAD}\n```exec\nprint(str(nope(1)));\n```\n"));
}

#[test]
fn e0243_wrong_argument_count() {
    expect(
        "E0243",
        &format!("{HEAD}\n```fn\nfunction f(a: number): number {{\n  return a;\n}}\n```\n\n```exec\nprint(str(f(1, 2)));\n```\n"),
    );
}

#[test]
fn e0251_empty_html_block() {
    expect("E0251", &format!("{HEAD}\n```html:page\n```\n"));
}

#[test]
fn e0303_route_without_listen_permission() {
    expect("E0303", &format!("{HEAD}\n```route:GET /x\nreturn respond(200, {{}});\n```\n"));
}

#[test]
fn e0304_persist_without_fs_permissions() {
    expect(
        "E0304",
        "---\nmidad: \"0.1\"\nmodule: t\npersist: \"state.json\"\n---\n\n```exec\nprint(1);\n```\n",
    );
}

#[test]
fn e0305_static_without_fs_read() {
    // `static:` publishes a directory, so it is a read the permission block has
    // to name: the audit's A4 was a program that served `/` with no fs grant.
    expect(
        "E0305",
        "---\nmidad: \"0.1\"\nmodule: t\nstatic: \"/\"\npermissions:\n  listen: [\"127.0.0.1:8899\"]\n---\n\n```route:GET /ping\nreturn respond(200, {});\n```\n",
    );
}

#[test]
fn e0110_invalid_command_name() {
    expect("E0110", &format!("{HEAD}\n```command:1bad\nprint(1);\n```\n"));
}

#[test]
fn e0249_return_inside_par() {
    expect(
        "E0249",
        &format!("{HEAD}\n```exec\nlet total = 0;\npar i in 0..2 with total {{\n  return;\n}}\nprint(str(total));\n```\n"),
    );
}

#[test]
fn e0252_html_block_defined_twice() {
    expect(
        "E0252",
        &format!("{HEAD}\n```html:page\np a\n```\n\n```html:page\np b\n```\n"),
    );
}

#[test]
fn e0254_missing_html_template() {
    expect("E0254", &format!("{HEAD}\n```exec\nprint(html(\"nope\"));\n```\n"));
}

#[test]
fn e0172_par_without_a_range() {
    expect(
        "E0172",
        &format!("{HEAD}\n```exec\nlet total = 0;\npar i in 3 with total {{\n  total = total + 1;\n}}\nprint(str(total));\n```\n"),
    );
}

#[test]
fn e0250_par_inside_par() {
    expect(
        "E0250",
        &format!("{HEAD}\n```exec\nlet total = 0;\npar i in 0..2 with total {{\n  par j in 0..2 with total {{\n    total = total + 1;\n  }}\n}}\nprint(str(total));\n```\n"),
    );
}

#[test]
fn e0246_try_outside_an_option_function() {
    expect(
        "E0246",
        &format!("{HEAD}\n```fn\nfunction f(): number {{\n  let v = int.parse(\"1\")?;\n  return v;\n}}\n```\n"),
    );
}

#[test]
fn e0302_intent_without_ai_permission() {
    expect(
        "E0302",
        &format!("{HEAD}\n```ai:intent\nname: mood\ninput: text: string\noutput: string\nprompt: say the mood\nfallback: \"neutral\"\n```\n"),
    );
}

#[test]
fn e0221_entry_point_with_parameters() {
    expect(
        "E0221",
        "---\nmidad: \"0.1\"\nmodule: t\nentry: main\n---\n\n```fn\nfunction main(a: number) {\n  print(str(a));\n}\n```\n",
    );
}


#[test]
fn e0111_fn_block_with_a_statement() {
    expect(
        "E0111",
        &format!("{HEAD}\n```fn\nlet x = 1;\n```\n"),
    );
}

#[test]
fn e0130_parameter_without_a_type() {
    expect(
        "E0130",
        &format!("{HEAD}\n```fn\nfunction f(a): number {{\n  return 1;\n}}\n```\n"),
    );
}

#[test]
fn e0140_signature_that_is_not_a_type_list() {
    expect(
        "E0140",
        &format!("{HEAD}\n```native:cos\nlib: libm.so.6\nsymbol: cos\nsig: float\n```\n"),
    );
}

#[test]
fn e0141_unknown_native_field() {
    expect(
        "E0141",
        &format!("{HEAD}\n```native:cos\nlib: libm.so.6\nsymbol: cos\nsignature: (float) -> float\n```\n"),
    );
}

#[test]
fn e0142_native_block_without_a_symbol() {
    expect(
        "E0142",
        &format!("{HEAD}\n```native:cos\nlib: libm.so.6\nsig: (float) -> float\n```\n"),
    );
}

#[test]
fn e0150_unknown_intent_field() {
    expect(
        "E0150",
        &format!("{HEAD}\n```ai:intent\nname: mood\noutput: string\nprompt: say the mood\nmodel: big\n```\n"),
    );
}

#[test]
fn e0151_intent_without_a_prompt() {
    expect(
        "E0151",
        &format!("{HEAD}\n```ai:intent\nname: mood\noutput: string\n```\n"),
    );
}

#[test]
fn e0160_invalid_variable_name() {
    expect(
        "E0160",
        &format!("{HEAD}\n```exec\nlet 1x = 1;\nprint(str(1x));\n```\n"),
    );
}

#[test]
fn e0163_text_after_a_block_close() {
    expect(
        "E0163",
        &format!("{HEAD}\n```exec\nlet x = 1;\nif x > 0 {{\n  print(\"a\");\n}} else nonsense\n```\n"),
    );
}

#[test]
fn e0165_statement_without_a_semicolon() {
    expect(
        "E0165",
        &format!("{HEAD}\n```exec\nlet x = 1\nprint(str(x));\n```\n"),
    );
}

#[test]
fn e0180_type_alias_without_a_body() {
    expect(
        "E0180",
        &format!("{HEAD}\n```types\ntype Name number;\n```\n"),
    );
}

#[test]
fn e0181_interface_field_without_a_type() {
    expect(
        "E0181",
        &format!("{HEAD}\n```types\ninterface Point {{\n  x;\n}}\n```\n"),
    );
}

#[test]
fn e0182_types_block_with_a_statement() {
    expect(
        "E0182",
        &format!("{HEAD}\n```types\nlet x = 1;\n```\n"),
    );
}

#[test]
fn e0233_return_value_in_a_block_that_returns_nothing() {
    expect(
        "E0233",
        &format!("{HEAD}\n```exec\nfunction f() {{\n  return 1;\n}}\nf();\n```\n"),
    );
}

#[test]
fn e0247_par_accumulator_is_not_a_number() {
    expect(
        "E0247",
        &format!("{HEAD}\n```exec\nlet total = \"x\";\npar i in 0..2 with total {{\n  total = total + i;\n}}\nprint(total);\n```\n"),
    );
}

#[test]
fn e0248_par_accumulator_updated_in_a_non_additive_way() {
    expect(
        "E0248",
        &format!("{HEAD}\n```exec\nlet total = 0;\npar i in 0..2 with total {{\n  total = i;\n}}\nprint(str(total));\n```\n"),
    );
}

#[test]
fn e0244_result_is_ignored() {
    expect("E0244", &format!("{HEAD}\n```exec\nOk(1);\n```\n"));
}
