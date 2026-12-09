//! Builtin calls: their result types, their C lowering, and the `html` ops.
use super::*;

impl<'a> Emitter<'a> {
    /// Result type of a builtin, or `None` when `name` is not a builtin we cover.
    pub(super) fn builtin_ty(&self, name: &str, args: &[Expr<'a>]) -> Result<Option<Cty>, NativeError> {
        let t = match (name, args.len()) {
            ("Some", 1) | ("Ok", 1) | ("Err", 1) => Cty::Val,
            ("is_some", 1) | ("is_none", 1) | ("is_ok", 1) | ("is_err", 1) | ("is_null", 1) => Cty::Bool,
            ("print", _) => return Ok(None),
            ("len", 1) => Cty::Int,
            ("str", 1) => Cty::Str,
            ("int", 1) => Cty::Int,
            ("int.parse", 1) | ("float.parse", 1) => Cty::Val,
            ("read_file", 1) => Cty::Val,
            ("write_file", 2) => Cty::Val,
            ("db.open", 1) | ("db.exec", 3) => Cty::Int,
            ("db.query", 3) => Cty::List,
            ("db.close", 1) | ("db.begin", 1) | ("db.commit", 1) | ("db.rollback", 1) => Cty::Val,
            ("int_or", 2) => Cty::Int,
            ("idiv", 2) => Cty::Int,
            ("float_or", 2) => Cty::Float,
            ("float", 1) => Cty::Float,
            ("float.fixed", 2) => Cty::Str,
            ("html", 1) | ("html", 2) => Cty::Str,
            ("split", 2) => Cty::List,
            ("join", 2) => Cty::Str,
            ("push", 2) | ("set_at", 3) | ("remove_at", 2) => Cty::Val,
            ("at", 2) | ("at_or", 3) => Cty::Val,
            ("put", 3) => Cty::Map,
            ("del", 2) => Cty::Map,
            ("substr", 3) => Cty::Str,
            ("get", 2) => Cty::Val,
            ("keys", 1) => Cty::List,
            ("json_get", 2) => Cty::Val,
            ("json.stringify", 1) => Cty::Str,
            ("has", 2) => Cty::Bool,
            ("respond", 2) | ("respond", 3) | ("respond_html", 2) => Cty::Map,
            ("type_of", 1) => Cty::Str,
            ("upper", 1) | ("lower", 1) => Cty::Str,
            ("replace", 3) => Cty::Str,
            ("contains", 2) | ("starts_with", 2) | ("ends_with", 2) => Cty::Bool,
            ("lines", 1) => Cty::List,
            ("url_encode", 1) | ("url_decode", 1) => Cty::Str,
            ("chars", 1) => Cty::List,
            ("trim", 1) => Cty::Str,
            ("crypto.sha256", 1) | ("hex.encode", 1) | ("random.hex", 1) => Cty::Str,
            ("crypto.hmac_sha256", 2) => Cty::Str,
            ("hex.decode", 1) => Cty::Val,
            ("abs", 1) => match self.ty(&args[0])? {
                Cty::Float => Cty::Float,
                _ => Cty::Int,
            },
            ("min", 2) | ("max", 2) => {
                let a = self.ty(&args[0])?;
                let b = self.ty(&args[1])?;
                if a == Cty::Float && b == Cty::Float {
                    Cty::Float
                } else {
                    Cty::Int
                }
            }
            ("round", 1) | ("floor", 1) | ("ceil", 1) => Cty::Int,
            ("unwrap_or", 2) => self.ty(&args[1])?,
            _ => return Ok(None),
        };
        Ok(Some(t))
    }

    pub(super) fn builtin_expr(&mut self, name: &str, args: &[Expr<'a>], result: Cty) -> Result<String, NativeError> {
        let _ = result;
        Ok(match name {
            "len" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Str | Cty::List | Cty::Map => format!("({v}->len)"),
                    Cty::Val => format!("mx_len_val({v})"),
                    _ => return Err(refuse("len() of a number")),
                }
            }
            "str" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Str => v,
                    Cty::Bool => format!("mx_of_bool({v})"),
                    Cty::Int => format!("mx_of_long({v})"),
                    Cty::Float => format!("mx_of_double({v})"),
                    // A list or a map used to fall through to `mx_to_str(v)`,
                    // which takes an MxVal while the expression is an MxList *,
                    // so the program died inside cc with a type mismatch and no
                    // explanation. Refuse here with the words the Cranelift
                    // backend uses for the same program.
                    Cty::List | Cty::Map => {
                        return Err(NativeError::Unsupported(
                            "native str() supports number, boolean and string for now".into(),
                        ))
                    }
                    _ => format!("mx_to_str({v})"),
                }
            }
            "int.parse" | "int_or" | "float.parse" | "float_or" => {
                let want_str = self.ty(&args[0])?;
                if want_str != Cty::Str {
                    return Err(refuse(&format!("{name}() needs a string first")));
                }
                let v = self.expr(&args[0])?;
                match name {
                    "int.parse" => format!("mx_parse_long_opt({v})"),
                    "float.parse" => format!("mx_parse_double_opt({v})"),
                    "int_or" => {
                        let f = self.expr(&args[1])?;
                        format!("mx_parse_long_or({v}, {f})")
                    }
                    _ => {
                        let f = self.expr(&args[1])?;
                        format!("mx_parse_double_or({v}, {f})")
                    }
                }
            }
            "int" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Str => format!("mx_parse_long({v})"),
                    Cty::Int | Cty::Bool => v,
                    Cty::Float => format!("mx_double_to_long({v})"),
                    _ => format!("mx_as_long({v})"),
                }
            }
            "float" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Str => format!("mx_parse_double({v})"),
                    Cty::Float => v,
                    Cty::Int | Cty::Bool => format!("((double)({v}))"),
                    _ => format!("mx_as_double({v})"),
                }
            }
            // float.fixed(x, n): the same text the interpreter writes, from the
            // same rounding, so a formatted price agrees on every path.
            "float.fixed" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                let d = self.expr(&args[1])?;
                let dv = match t {
                    Cty::Float => v,
                    Cty::Int | Cty::Bool => format!("((double)({v}))"),
                    _ => return Err(refuse("float.fixed() needs a number")),
                };
                format!("mx_of_fixed({dv}, {d})")
            }
            // html("NAME"): render an `html:NAME` template as one concat chain
            // over its escaped literal text and escaped hole values. The plan
            // comes from crate::html, the same traversal the interpreter and
            // the Cranelift backend use, so all three render the same bytes.
            "html" => {
                let tname = match args.first().map(|a| &a.kind) {
                    Some(ExprKind::Str(t)) => t.to_string(),
                    _ => {
                        return Err(refuse(
                            "`html` with something other than a template name literal, e.g. html(\"page\")",
                        ))
                    }
                };
                let tpl = match self.html.iter().find(|t| t.name == tname) {
                    Some(t) => t,
                    None => return Err(refuse(&format!("`html:{tname}` (no such template block)"))),
                };
                // A native build reads a template's holes from variables of
                // the same name, so the map form is accepted only when every
                // key maps the variable of that name. Anything else would read
                // a different variable, or none, and silently render the wrong
                // thing: refused by name instead.
                if let Some(m) = args.get(1) {
                    let ExprKind::Map(pairs) = &m.kind else {
                        return Err(refuse(
                            "`html` with a map held in a variable: a native build binds a template's holes by name, so write the map out at the call as {\"name\": name}",
                        ));
                    };
                    for (k, v) in pairs {
                        let ExprKind::Str(key) = &k.kind else {
                            return Err(refuse("`html` with a computed hole name"));
                        };
                        if !matches!(&v.kind, ExprKind::Ident(n) if *n == key.as_str()) {
                            return Err(refuse(&format!(
                                "`html` mapping `{key}` to something other than the variable `{key}`: a native build reads a template's holes by name"
                            )));
                        }
                    }
                }
                // Every template goes out as its instruction list, flat or
                // not: one growable buffer takes the literals and the holes,
                // so a render allocates one string and nothing per piece.
                let (ops, sites) = midad_core::html::program(&tpl.nodes);
                return self.html_ops(&tname, &ops, &sites);
            }
            "split" => {
                self.require(args, 0, Cty::Str, "split")?;
                self.require(args, 1, Cty::Str, "split")?;
                format!("mx_split({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "idiv" => {
                self.require(args, 0, Cty::Int, "idiv")?;
                self.require(args, 1, Cty::Int, "idiv")?;
                format!("mx_idiv({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "read_file" => {
                self.require(args, 0, Cty::Str, "read_file")?;
                format!("mx_read_file({})", self.expr(&args[0])?)
            }
            "write_file" => {
                self.require(args, 0, Cty::Str, "write_file")?;
                self.require(args, 1, Cty::Str, "write_file")?;
                format!("mx_write_file({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            // `db.*` is the same fifteen SQLite calls the interpreter binds,
            // loaded with dlopen at run time (see c_runtime.h). Values are only
            // ever bound, so a parameter cannot become SQL.
            "db.open" => {
                self.require(args, 0, Cty::Str, "db.open")?;
                format!("mx_db_open({})", self.expr(&args[0])?)
            }
            "db.close" => {
                self.require(args, 0, Cty::Int, "db.close")?;
                format!("mx_db_close({})", self.expr(&args[0])?)
            }
            "db.query" => {
                self.require(args, 0, Cty::Int, "db.query")?;
                self.require(args, 1, Cty::Str, "db.query")?;
                self.require(args, 2, Cty::List, "db.query")?;
                format!("mx_db_query({}, {}, {})", self.expr(&args[0])?, self.expr(&args[1])?, self.expr(&args[2])?)
            }
            "db.exec" => {
                self.require(args, 0, Cty::Int, "db.exec")?;
                self.require(args, 1, Cty::Str, "db.exec")?;
                self.require(args, 2, Cty::List, "db.exec")?;
                format!("mx_db_exec({}, {}, {})", self.expr(&args[0])?, self.expr(&args[1])?, self.expr(&args[2])?)
            }
            "db.begin" | "db.commit" | "db.rollback" => {
                self.require(args, 0, Cty::Int, name)?;
                let f = match name {
                    "db.begin" => "mx_db_begin",
                    "db.commit" => "mx_db_commit",
                    _ => "mx_db_rollback",
                };
                format!("{f}({})", self.expr(&args[0])?)
            }
            "join" => {
                self.require(args, 0, Cty::List, "join")?;
                self.require(args, 1, Cty::Str, "join")?;
                format!("mx_join({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "push" => {
                self.require(args, 0, Cty::List, "push")?;
                let vt = self.ty(&args[1])?;
                let v = self.expr(&args[1])?;
                // `push` changes the list in place and answers nothing: the
                // comma expression runs the call and then yields unit.
                format!("(mx_push({}, {}), mx_none())", self.expr(&args[0])?, to_val(vt, &v))
            }
            "at" => {
                self.require(args, 0, Cty::List, "at")?;
                format!("mx_at({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "at_or" => {
                self.require(args, 0, Cty::List, "at_or")?;
                self.require(args, 1, Cty::Int, "at_or")?;
                let dt = self.ty(&args[2])?;
                let d = self.expr(&args[2])?;
                format!("mx_at_or({}, {}, {})", self.expr(&args[0])?, self.expr(&args[1])?, to_val(dt, &d))
            }
            // The list and map builtins the interpreter covers and this backend
            // did not: the same calls in the same order, so a program that
            // edits a list or drops a key runs here too.
            "set_at" => {
                self.require(args, 0, Cty::List, "set_at")?;
                self.require(args, 1, Cty::Int, "set_at")?;
                let vt = self.ty(&args[2])?;
                let v = self.expr(&args[2])?;
                format!("(mx_set_at({}, {}, {}), mx_none())", self.expr(&args[0])?, self.expr(&args[1])?, to_val(vt, &v))
            }
            "remove_at" => {
                self.require(args, 0, Cty::List, "remove_at")?;
                self.require(args, 1, Cty::Int, "remove_at")?;
                format!("mx_remove_at({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "del" => {
                // A map taken out of a list or another map is a dynamic value, and
                // `mx_as_map` is the same runtime check the interpreter makes, as
                // `get` does above.
                let t = self.ty(&args[0])?;
                let m = self.expr(&args[0])?;
                let m = match t {
                    Cty::Map => m,
                    Cty::Val => format!("mx_as_map({m})"),
                    _ => return Err(refuse("del() of something that is not a map")),
                };
                self.require(args, 1, Cty::Str, "del")?;
                // A map value is copied on del: mx_del changes the map it is
                // handed, so the copy is made first and the argument is left as
                // the program had it.
                format!("mx_del(mx_map_copy({m}), {})", self.expr(&args[1])?)
            }
            "substr" => {
                self.require(args, 0, Cty::Str, "substr")?;
                self.require(args, 1, Cty::Int, "substr")?;
                self.require(args, 2, Cty::Int, "substr")?;
                format!("mx_substr({}, {}, {})", self.expr(&args[0])?, self.expr(&args[1])?, self.expr(&args[2])?)
            }
            "put" => {
                let t = self.ty(&args[0])?;
                let m = self.expr(&args[0])?;
                let m = match t {
                    Cty::Map => m,
                    Cty::Val => format!("mx_as_map({m})"),
                    _ => return Err(refuse("put() of something that is not a map")),
                };
                self.require(args, 1, Cty::Str, "put")?;
                let vt = self.ty(&args[2])?;
                let v = self.expr(&args[2])?;
                // Same as del: mx_put grows the map it is given, so the copy is
                // made first and the argument keeps the map it had.
                format!("mx_put(mx_map_copy({m}), {}, {})", self.expr(&args[1])?, to_val(vt, &v))
            }
            "get" => {
                self.require(args, 1, Cty::Str, "get")?;
                // A map taken out of another map or a list is a dynamic value,
                // and the interpreter indexes it when it holds a map (a route
                // handler reads `req["params"]` that way). `mx_as_map` is the
                // same runtime check the interpreter makes.
                let t = self.ty(&args[0])?;
                let m = self.expr(&args[0])?;
                let m = match t {
                    Cty::Map => m,
                    Cty::Val => format!("mx_as_map({m})"),
                    _ => return Err(refuse("get() of something that is not a map")),
                };
                format!("mx_get({m}, {})", self.expr(&args[1])?)
            }
            "keys" => {
                let t = self.ty(&args[0])?;
                let m = self.expr(&args[0])?;
                let m = match t {
                    Cty::Map => m,
                    Cty::Val => format!("mx_as_map({m})"),
                    _ => return Err(refuse("keys() of something that is not a map")),
                };
                format!("mx_keys({m})")
            }
            // The interpreter maps the whole of Unicode here (Rust's
            // to_uppercase and to_lowercase). The C runtime carries no case
            // tables, so this refuses instead of mapping ASCII and quietly
            // disagreeing on every other script.
            "upper" | "lower" => {
                return Err(NativeError::Unsupported(format!(
                    "native {name}() is not supported yet: Unicode case mapping needs tables the C runtime does not carry; the interpreter has it"
                )))
            }
            "replace" => {
                self.require(args, 0, Cty::Str, "replace")?;
                self.require(args, 1, Cty::Str, "replace")?;
                self.require(args, 2, Cty::Str, "replace")?;
                format!(
                    "mx_replace({}, {}, {})",
                    self.expr(&args[0])?,
                    self.expr(&args[1])?,
                    self.expr(&args[2])?
                )
            }
            "contains" => {
                self.require(args, 0, Cty::Str, "contains")?;
                self.require(args, 1, Cty::Str, "contains")?;
                format!("mx_contains({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            // `starts_with(s, p)`: a byte prefix, the same answer the
            // interpreter gives (`str::starts_with` on the UTF-8 bytes).
            "starts_with" => {
                self.require(args, 0, Cty::Str, "starts_with")?;
                self.require(args, 1, Cty::Str, "starts_with")?;
                format!("mx_starts_with({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            // `ends_with(s, p)`: a byte suffix test, the other half of the
            // prefix test above and the same answer the interpreter gives.
            "ends_with" => {
                self.require(args, 0, Cty::Str, "ends_with")?;
                self.require(args, 1, Cty::Str, "ends_with")?;
                format!("mx_ends_with({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "lines" => {
                self.require(args, 0, Cty::Str, "lines")?;
                format!("mx_lines({})", self.expr(&args[0])?)
            }
            "url_encode" => {
                self.require(args, 0, Cty::Str, "url_encode")?;
                format!("mx_url_encode({})", self.expr(&args[0])?)
            }
            "url_decode" => {
                self.require(args, 0, Cty::Str, "url_decode")?;
                format!("mx_url_decode({})", self.expr(&args[0])?)
            }
            // `respond(status, body)`: the map a route answers with, the same
            // shape the interpreter builds ({"status": n, "body": v}).
            "respond" => {
                self.require(args, 0, Cty::Int, "respond")?;
                let st = self.expr(&args[0])?;
                let bt = self.ty(&args[1])?;
                let b = self.expr(&args[1])?;
                if args.len() == 3 {
                    self.require(args, 2, Cty::Map, "respond")?;
                    let hs = self.expr(&args[2])?;
                    format!("mx_respond3({st}, {}, {hs})", to_val(bt, &b))
                } else {
                    format!("mx_respond({st}, {})", to_val(bt, &b))
                }
            }
            // like `respond`, with the body sent as HTML: the interpreter's map
            // is {"status", "body", "content_type"}. Only a string body is
            // covered; the interpreter's display of any other value is not.
            "respond_html" => {
                self.require(args, 0, Cty::Int, "respond_html")?;
                self.require(args, 1, Cty::Str, "respond_html")?;
                let st = self.expr(&args[0])?;
                let b = self.expr(&args[1])?;
                format!("mx_respond_html({st}, {b})")
            }
            // `abs` keeps the type it was given; a call on something that is
            // not a number is refused by name rather than guessed at.
            "abs" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Int => format!("mx_abs_long({v})"),
                    Cty::Float => format!("mx_abs_double({v})"),
                    _ => return Err(refuse("abs() of something that is not a number")),
                }
            }
            // `min`/`max` need two of one type: the interpreter refuses a mix
            // too, and a silent widening here would answer a different type on
            // this path than on that one.
            "min" | "max" => {
                let ta = self.ty(&args[0])?;
                let tb = self.ty(&args[1])?;
                let a = self.expr(&args[0])?;
                let b = self.expr(&args[1])?;
                match (ta, tb) {
                    (Cty::Int, Cty::Int) => format!("mx_{name}_long({a}, {b})"),
                    (Cty::Float, Cty::Float) => format!("mx_{name}_double({a}, {b})"),
                    _ => {
                        return Err(refuse(
                            "min()/max() need two ints or two floats: convert one side with int() or float()",
                        ))
                    }
                }
            }
            "round" | "floor" | "ceil" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Int => v,
                    Cty::Float => format!("mx_{name}_long({v})"),
                    _ => return Err(refuse("round()/floor()/ceil() of something that is not a number")),
                }
            }
            "type_of" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                let as_val = to_val(t, &v);
                format!("mx_type_of({as_val})")
            }
            "has" => {
                self.require(args, 1, Cty::Str, "has")?;
                let t = self.ty(&args[0])?;
                let m = self.expr(&args[0])?;
                let m = match t {
                    Cty::Map => m,
                    Cty::Val => format!("mx_as_map({m})"),
                    _ => return Err(refuse("has() of something that is not a map")),
                };
                format!("mx_has({m}, {})", self.expr(&args[1])?)
            }
            "chars" => {
                self.require(args, 0, Cty::Str, "chars")?;
                format!("mx_chars({})", self.expr(&args[0])?)
            }
            "trim" => {
                self.require(args, 0, Cty::Str, "trim")?;
                format!("mx_trim({})", self.expr(&args[0])?)
            }
            "crypto.sha256" => {
                self.require(args, 0, Cty::Str, "crypto.sha256")?;
                format!("mx_sha256_hex({})", self.expr(&args[0])?)
            }
            "crypto.hmac_sha256" => {
                self.require(args, 0, Cty::Str, "crypto.hmac_sha256")?;
                self.require(args, 1, Cty::Str, "crypto.hmac_sha256")?;
                format!("mx_hmac_sha256_hex({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "hex.encode" => {
                self.require(args, 0, Cty::Str, "hex.encode")?;
                format!("mx_hex_encode({})", self.expr(&args[0])?)
            }
            "hex.decode" => {
                self.require(args, 0, Cty::Str, "hex.decode")?;
                format!("mx_hex_decode({})", self.expr(&args[0])?)
            }
            "random.hex" => {
                self.require(args, 0, Cty::Int, "random.hex")?;
                format!("mx_random_hex({})", self.expr(&args[0])?)
            }
            "json.stringify" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                match t {
                    Cty::Str => format!("mx_of_json_str({v})"),
                    Cty::Int => format!("mx_of_long({v})"),
                    Cty::Bool => format!("mx_of_bool({v})"),
                    Cty::Float => format!("mx_of_json_double({v})"),
                    Cty::List => format!("mx_of_json_list({v})"),
                    Cty::Map => format!("mx_of_json_map({v})"),
                    Cty::Val => format!("mx_of_json_val({v})"),
                }
            }
            "json_get" => {
                self.require(args, 0, Cty::Str, "json_get")?;
                self.require(args, 1, Cty::Str, "json_get")?;
                format!("mx_json_get({}, {})", self.expr(&args[0])?, self.expr(&args[1])?)
            }
            "Some" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                format!("mx_some({})", to_val(t, &v))
            }
            "Ok" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                to_val(t, &v)
            }
            "Err" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                format!("mx_err({})", to_val(t, &v))
            }
            // `is_null` asks about the one value that is not an option: a SQL
            // null out of `db.query`. The interpreter answers `a[0] == Value::Null`.
            "is_null" => {
                let t = self.ty(&args[0])?;
                let v = self.expr(&args[0])?;
                format!("mx_is_null({})", to_val(t, &v))
            }
            "is_some" => {
                self.require(args, 0, Cty::Val, "is_some")?;
                format!("({}.tag == MX_SOME)", self.expr(&args[0])?)
            }
            "is_none" => {
                self.require(args, 0, Cty::Val, "is_none")?;
                format!("({}.tag != MX_SOME)", self.expr(&args[0])?)
            }
            "is_ok" => {
                self.require(args, 0, Cty::Val, "is_ok")?;
                format!("({}.tag != MX_ERR)", self.expr(&args[0])?)
            }
            "is_err" => {
                self.require(args, 0, Cty::Val, "is_err")?;
                format!("({}.tag == MX_ERR)", self.expr(&args[0])?)
            }
            "unwrap_or" => {
                let t = self.ty(&args[1])?;
                let (a, b) = (self.expr(&args[0])?, self.expr(&args[1])?);
                match t {
                    Cty::Str => format!("mx_unwrap_str({a}, {b})"),
                    Cty::Int | Cty::Bool => format!("mx_unwrap_long({a}, {b})"),
                    Cty::Float => format!("mx_unwrap_double({a}, {b})"),
                    _ => return Err(refuse("unwrap_or with a collection default")),
                }
            }
            other => return Err(refuse(&format!("builtin `{other}`"))),
        })
    }

    pub(super) fn require(&self, args: &[Expr<'a>], idx: usize, want: Cty, what: &str) -> Result<(), NativeError> {
        let got = self.ty(&args[idx])?;
        if got != want {
            return Err(refuse(&format!("argument {} of `{what}` has the wrong type", idx + 1)));
        }
        Ok(())
    }

    /// Emit a template's instruction list as C statements.
    ///
    /// One buffer holds the output and is appended in place (`mx_concat_own`
    /// checks the refcount, and only this local holds it), a branch is a real
    /// `if`, and a loop is a `for` over the list's items with the loop variable
    /// declared in a block of its own, so two loops may bind the same name.
    /// Jump targets are C labels, which keeps the emission a flat walk over the
    /// ops instead of a recursive tree walk that could drift from the list.
    pub(super) fn html_ops(
        &mut self,
        tname: &str,
        ops: &[midad_core::html::Op<'a>],
        sites: &[midad_core::html::Site<'a, 'a>],
    ) -> Result<String, NativeError> {
        self.temps += 1;
        // Labels are function-scoped in C, so the id is part of every one of
        // them: two calls to the same template in one function would otherwise
        // emit the same labels twice.
        let id = self.temps;
        let buf = format!("mx_h{id}");
        // Pre-sized from the template's static text: a render of a page this
        // shape then never grows the buffer, and every literal and hole is
        // copied straight into it instead of allocating a string per piece.
        let hint: usize = ops
            .iter()
            .map(|op| match op {
                midad_core::html::Op::Lit(t) => t.len(),
                _ => 8,
            })
            .sum();
        let _ = writeln!(self.out, "  MxBuf {buf}; mx_buf_init(&{buf}, {hint});");
        // One frame per open loop: its C list, its C index, and the type the
        // name had before the loop bound it, so shadowing can be undone.
        let mut open: Vec<(&'a str, String, String, Option<Cty>)> = Vec::new();
        // A loop binds its variable where the body starts, not where the list is
        // checked: the back edge jumps to the body's first label, so the
        // assignment is written just after that label.
        let mut pending: Option<String> = None;
        for (i, op) in ops.iter().enumerate() {
            let _ = writeln!(self.out, "  mx_l{id}_{i}:;");
            if let Some(assign) = pending.take() {
                let _ = writeln!(self.out, "  {assign}");
            }
            match op {
                midad_core::html::Op::Lit(text) => {
                    let idx = self.lits.get(text.as_str()).ok_or_else(|| {
                        NativeError::Backend(format!("`html:{tname}`: a literal missing from the table"))
                    })?;
                    let _ = writeln!(
                        self.out,
                        "  mx_buf_put(&{buf}, mx_lit_{idx}.p, mx_lit_{idx}.len);"
                    );
                }
                midad_core::html::Op::Hole { site } => {
                    let s = sites.get(*site).ok_or_else(|| {
                        NativeError::Backend(format!("`html:{tname}`: a hole site out of range"))
                    })?;
                    let put = self.hole_put(&buf, s.expr, s.raw)?;
                    let _ = writeln!(self.out, "  {put}");
                }
                midad_core::html::Op::JumpIfFalse { site, target } => {
                    let s = sites.get(*site).ok_or_else(|| {
                        NativeError::Backend(format!("`html:{tname}`: a condition site out of range"))
                    })?;
                    let c = self.expr(s.expr)?;
                    let _ = writeln!(self.out, "  if (!({c})) goto mx_l{id}_{target};");
                }
                midad_core::html::Op::Jump(target) => {
                    let _ = writeln!(self.out, "  goto mx_l{id}_{target};");
                }
                midad_core::html::Op::Iter { site, var, end } => {
                    let s = sites.get(*site).ok_or_else(|| {
                        NativeError::Backend(format!("`html:{tname}`: a loop site out of range"))
                    })?;
                    let t = self.ty(s.expr)?;
                    let v = self.expr(s.expr)?;
                    let list = if t == Cty::List { v } else { format!("mx_as_list({})", to_val(t, &v)) };
                    self.temps += 1;
                    let k = self.temps;
                    let (it, ix) = (format!("mx_it{k}"), format!("mx_ix{k}"));
                    let _ = writeln!(self.out, "  {{ MxList *{it} = {list}; long {ix} = 0; MxVal {var};");
                    let _ = writeln!(self.out, "  if ({it}->len == 0) goto mx_l{id}_{end};");
                    let prev = self.vars.insert(var, Cty::Val);
                    pending = Some(format!("{var} = {it}->items[{ix}];"));
                    open.push((var, it, ix, prev));
                }
                midad_core::html::Op::Next { var, start } => {
                    let (_, it, ix, prev) = match open.pop() {
                        Some(f) if f.0 == *var => f,
                        _ => {
                            return Err(NativeError::Backend(format!(
                                "`html:{tname}`: a `for` ended without starting"
                            )))
                        }
                    };
                    let _ = writeln!(self.out, "  {ix} += 1; if ({ix} < {it}->len) goto mx_l{id}_{start}; }}");
                    match prev {
                        Some(t) => {
                            self.vars.insert(var, t);
                        }
                        None => {
                            self.vars.remove(var);
                        }
                    }
                }
            }
        }
        let _ = writeln!(self.out, "  mx_l{id}_{}:;", ops.len());
        if !open.is_empty() {
            return Err(NativeError::Backend(format!("`html:{tname}`: a `for` never ended")));
        }
        let _ = writeln!(self.out, "  MxStr *mx_out{id} = mx_buf_finish(&{buf});");
        Ok(format!("mx_out{id}"))
    }

    /// The statement that appends a hole to the render buffer: the value goes
    /// in place, escaped unless the hole is raw, with no string in between.
    pub(super) fn hole_put(&mut self, buf: &str, expr: &'a Expr<'a>, raw: bool) -> Result<String, NativeError> {
        let t = self.ty(expr)?;
        let v = self.expr(expr)?;
        Ok(match (t, raw) {
            (Cty::Str, true) => format!("mx_buf_put_str(&{buf}, {v});"),
            (Cty::Str, false) => format!("mx_buf_put_escaped(&{buf}, {v});"),
            (other, true) => format!("mx_buf_put_val(&{buf}, {});", to_val(other, &v)),
            (other, false) => format!("mx_buf_put_val_escaped(&{buf}, {});", to_val(other, &v)),
        })
    }
}
