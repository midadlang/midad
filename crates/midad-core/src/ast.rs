use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Int,
    Float,
    Str,
    Bool,
    List,
    Map,
    Opt,
    Res,
    Any,
    Void,
    /// Parameter-only: the name of a function (see `hof`). Gone before checking.
    Func,
    /// `list<T>`. A bare `list` stays `List` and means `list<any>`.
    ListOf(Box<Type>),
    /// `map<K, V>`. A bare `map` stays `Map` and means `map<any, any>`.
    MapOf(Box<Type>, Box<Type>),
}

impl Type {
    pub fn parse(s: &str) -> Option<Type> {
        // `T?` is sugar for the flat option type (payload tracked dynamically)
        if let Some(base) = s.strip_suffix('?') {
            return match Type::parse(base) {
                Some(Type::Void) | Some(Type::Func) | None => None,
                Some(_) => Some(Type::Opt),
            };
        }
        // `list<T>` and `map<K, V>`: the parameter is written inside angle
        // brackets, so split on the first `<` and require the matching `>` at the
        // end. A bare `list` or `map` keeps meaning the untyped collection.
        if let Some(rest) = s.strip_prefix("list<") {
            let inner = rest.strip_suffix('>')?;
            if inner.contains('<') || inner.contains(',') {
                return None;
            }
            let elem = Type::parse(inner)?;
            return match elem {
                Type::Void | Type::Func | Type::ListOf(_) | Type::MapOf(_, _) => None,
                _ => Some(Type::ListOf(Box::new(elem))),
            };
        }
        if let Some(rest) = s.strip_prefix("map<") {
            let inner = rest.strip_suffix('>')?;
            let (k, v) = inner.split_once(',')?;
            let k = Type::parse(k.trim())?;
            let v = Type::parse(v.trim())?;
            return match (k, v) {
                (Type::Void, _) | (Type::Func, _) | (_, Type::Void) | (_, Type::Func) => None,
                (k, v) => Some(Type::MapOf(Box::new(k), Box::new(v))),
            };
        }
        Some(match s {
            "number" | "int" => Type::Int,
            "float" => Type::Float,
            "string" => Type::Str,
            "boolean" | "bool" => Type::Bool,
            "list" => Type::List,
            "map" => Type::Map,
            "option" => Type::Opt,
            "result" => Type::Res,
            "any" => Type::Any,
            "void" => Type::Void,
            "fn" => Type::Func,
            _ => return None,
        })
    }
    /// The type as a reader writes it, element types included: a diagnostic
    /// that says `expected list, found list` tells nobody anything.
    pub fn shown(&self) -> String {
        match self {
            Type::ListOf(t) => format!("list<{}>", t.shown()),
            Type::MapOf(k, v) => format!("map<{}, {}>", k.shown(), v.shown()),
            other => other.name().to_string(),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Type::ListOf(_) => "list",
            Type::MapOf(_, _) => "map",
            Type::Int => "number",
            Type::Float => "float",
            Type::Str => "string",
            Type::Bool => "boolean",
            Type::List => "list",
            Type::Map => "map",
            Type::Opt => "option",
            Type::Res => "result",
            Type::Any => "any",
            Type::Void => "void",
            Type::Func => "fn",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BinOp { Add, Sub, Mul, Div, Rem, Eq, Ne, Lt, Le, Gt, Ge, And, Or }

#[derive(Debug, Clone, PartialEq)]
pub enum UnOp { Neg, Not }

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind<'a> {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    /// The `None` literal: an empty Option value.
    OptNone,
    /// `null`: the null value (type `null`), which `is_null` asks about. Not
    /// the empty option: that is `None`.
    Null,
    Ident(&'a str),
    List(Vec<Expr<'a>>),
    Map(Vec<(Expr<'a>, Expr<'a>)>),
    Unary(UnOp, Box<Expr<'a>>),
    Binary(BinOp, Box<Expr<'a>>, Box<Expr<'a>>),
    Call(&'a str, Vec<Expr<'a>>),
    /// A value hole in a string, `{name}`: stringify what the inner expression
    /// evaluates to. It is not a `str(...)` call the program wrote, so a hole
    /// over an option or a result is a static error (E0262) rather than the
    /// warning `str` carries: a hole has no visible call to explain the
    /// `Some(1)` it would print.
    Hole(Box<Expr<'a>>),
    /// Postfix `?`: unwrap a Some, or return None from the enclosing function.
    Try(Box<Expr<'a>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr<'a> {
    pub kind: ExprKind<'a>,
    pub span: Span,
}

/// `ControlFlow` nodes are `If` and `While`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IfLetPat {
    Some,
    Ok,
    Err,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt<'a> {
    Let { name: &'a str, expr: Expr<'a>, mutable: bool, span: Span, ty: Option<Type> },
    Set { name: &'a str, expr: Expr<'a>, span: Span },
    Return { expr: Option<Expr<'a>>, span: Span },
    If { cond: Expr<'a>, then: Vec<Stmt<'a>>, els: Vec<Stmt<'a>>, span: Span },
    /// `if let Some(name) = expr { then } else { els }`: destructures an option.
    IfLet { pat: IfLetPat, name: &'a str, expr: Expr<'a>, then: Vec<Stmt<'a>>, els: Vec<Stmt<'a>>, span: Span },
    While { cond: Expr<'a>, body: Vec<Stmt<'a>>, span: Span },
    /// `par i in A..B with total { ... }`: independent iterations, run on worker
    /// threads by the native backend. `total` is a number the body only ever
    /// adds to (`total = total + x`); each worker keeps its own copy and the
    /// copies are summed at the end. The body may use `i`, the accumulator and
    /// its own locals, and nothing else, so iterations cannot interfere.
    Par { var: &'a str, lo: Expr<'a>, hi: Expr<'a>, acc: &'a str, body: Vec<Stmt<'a>>, span: Span },
    Call { expr: Expr<'a>, span: Span },
    /// `break;`: leave the innermost `while` loop.
    Break { span: Span },
    /// `continue;`: skip to the next test of the innermost `while` loop.
    Continue { span: Span },
}

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Permissions {
    pub fs_read: Vec<String>,
    pub fs_write: Vec<String>,
    pub net: Vec<String>,
    pub env: Vec<String>,
    pub ffi: Vec<String>,
    pub listen: Vec<String>,
    /// Connections a program may open: a SQLite path or a DSN.
    pub db: Vec<String>,
    pub ai: bool,
    /// Allow `eval_source`: run another midad program in a sandbox with no
    /// permissions of its own.
    pub eval: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontmatterConfig {
    /// The language version key. Written `midad:` now; `mdx:` is the spelling
    /// every file used before the rename and stays accepted, so old programs
    /// keep running untouched.
    #[serde(rename = "midad", alias = "mdx")]
    pub version: String,
    pub module: String,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub persist: Option<String>,
    /// Directory served for paths no route matched (`static: "./public"`).
    #[serde(default, rename = "static")]
    pub static_dir: Option<String>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    /// Other `.md` files this program imports, relative to this file. Their
    /// declarations join this program; their `exec`, routes and commands do
    /// not run, and their `permissions` are ignored: the importing program's
    /// frontmatter is the only grant.
    #[serde(default)]
    pub imports: Vec<String>,
    #[serde(default)]
    pub permissions: Permissions,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateDeclaration<'a> {
    pub name: &'a str,
    pub ty: Type,
    pub init: Expr<'a>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionBlock<'a> {
    pub name: &'a str,
    pub params: Vec<(&'a str, Type)>,
    pub ret: Type,
    pub body: Vec<Stmt<'a>>,
    pub span: Span,
    /// For a copy made from a function with `fn` parameters: which function
    /// each of them was given (`parameter`, `function`). Empty otherwise.
    pub with: Vec<(&'a str, &'a str)>,
}

/// Declares a foreign function; requires the `ffi` permission for `lib`.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeBridge<'a> {
    pub name: &'a str,
    /// The library a `native:` block names, or empty for an `extern "C" fn`,
    /// whose symbol is linked into the program by the build.
    pub lib: &'a str,
    pub symbol: &'a str,
    pub params: Vec<Type>,
    pub ret: Type,
    pub span: Span,
}

/// `ai:intent` directive. Requires `permissions.ai: true`.
#[derive(Debug, Clone, PartialEq)]
pub struct AiIntent<'a> {
    pub name: &'a str,
    pub params: Vec<(&'a str, Type)>,
    pub output: Type,
    pub prompt: &'a str,
    pub fallback: Option<Expr<'a>>,
    pub span: Span,
}

/// Middleware: ```before```. Runs on every matched request, in the same scope
/// the route body then runs in, so what it declares is the request's state.
#[derive(Debug, Clone, PartialEq)]
pub struct BeforeBlock<'a> {
    pub body: Vec<Stmt<'a>>,
    pub span: Span,
}

/// HTTP route: ```route:GET /items/:id```. Body runs with `req: map` in scope.
///
/// A route may instead name a handler function, ```route:GET /items api.list```,
/// which is how a library offers routes without serving any: the entry file
/// decides what is served, and mounts a handler it names.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteBlock<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub handler: Option<&'a str>,
    pub body: Vec<Stmt<'a>>,
    pub span: Span,
}

/// CLI command: ```command:NAME```. Body runs with `args: list` in scope.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandBlock<'a> {
    pub name: &'a str,
    pub body: Vec<Stmt<'a>>,
    pub span: Span,
}

/// A test: ```test:NAME```. The body is statements `midad test` runs, one
/// fresh runtime per test, with the program's functions and its states as they
/// are initialized. `midad run` never runs a test block and no backend compiles
/// one: a test is a statement about a program, not part of it.
#[derive(Debug, Clone, PartialEq)]
pub struct TestBlock<'a> {
    pub name: &'a str,
    pub body: Vec<Stmt<'a>>,
    pub span: Span,
}

/// HTML template: ```html:NAME```, rendered to a string by `html("NAME")`.
/// The template language itself lives in `crate::html`.
#[derive(Debug, Clone, PartialEq)]
pub struct HtmlTemplate<'a> {
    pub name: &'a str,
    pub nodes: Vec<crate::html::Node<'a>>,
    pub span: Span,
}

/// A declaration from a ```types block. Preliminary: recorded for tooling
/// and documentation; the checker does not yet resolve named types.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl<'a> {
    pub name: &'a str,
    pub kind: TypeDeclKind<'a>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeDeclKind<'a> {
    Alias(Type),
    Interface(Vec<(&'a str, Type)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program<'a> {
    /// Directory of the `.md` file this program came from. Relative permission
    /// grants and relative file paths resolve against it, so a program means the
    /// same files wherever the process was started. Empty when the source did not
    /// come from a file, which means the working directory.
    pub dir: std::path::PathBuf,
    pub front: FrontmatterConfig,
    pub front_span: Span,
    pub states: Vec<StateDeclaration<'a>>,
    pub type_decls: Vec<TypeDecl<'a>>,
    pub functions: Vec<FunctionBlock<'a>>,
    pub natives: Vec<NativeBridge<'a>>,
    pub intents: Vec<AiIntent<'a>>,
    pub exec: Vec<Stmt<'a>>,
    pub before: Vec<BeforeBlock<'a>>,
    pub routes: Vec<RouteBlock<'a>>,
    pub commands: Vec<CommandBlock<'a>>,
    pub html: Vec<HtmlTemplate<'a>>,
    /// `test:` blocks, from this file and from every file it imports: a
    /// library ships its tests with its code.
    ///
    /// The checker does not type-check these bodies yet. When it does, the walk
    /// belongs in `check.rs` beside the one over `commands`, and the two names
    /// a test body may call are declared in `testrun::test_builtin`.
    pub tests: Vec<TestBlock<'a>>,
    /// Names of `let`/`const` declarations that did not parse. The checker
    /// does not report their later uses as unknown variables: the parse error
    /// already said what is wrong, and a second error per use is noise.
    pub failed: Vec<&'a str>,
    /// An `exec` block was present, even if every statement in it failed to
    /// parse, so a bad line does not also report "no entry point".
    pub exec_seen: bool,
}
