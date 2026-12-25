//! `KeyValsArgumentParser` over the public API: random inputs, unusual configurations, and
//! lists in combination with other constructs. The reading rules one by one are tested
//! beside the parser.
//!
//! Every tree goes through [`run`]: `validate_tree`, a contiguity check of the sibling
//! spans, the shape rules of a list, and byte-for-byte re-emission by the preset's source
//! recomposer.

use std::any::Any;
use std::sync::Arc;

use techy::core::constructs::{
    ArgumentParser, KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup,
    MarkerArgumentParser, OptionalGroupArgumentParser,
};
use techy::core::node::{validate_tree, NodeKind, NodeRef};
use techy::core::specs::{ArgumentSpec, Package, StandaloneArgumentsSpec};
use techy::core::token::{GroupOverrides, GroupRule, TokenRulesOverrides};
use techy::core::{Language, ParseResult, ParsingState, ParsingStateDelta, StdDescentGuardInit};
use techy::error::{ParseError, Recovery};
use techy::latexlike::minidefs::minilatex_package;
use techy::latexlike::{
    argument_specs, source_recomposer, standalone_arguments_form, CallableType, EnvironmentSpec,
    GroupType, Latexlike, LatexlikeDriver, MacroSpec,
};
use techy::recompose::TreeRecomposer;

type KeyVals = KeyValsArgumentParser<Latexlike>;
type Syntax = KeyValsSyntax<Latexlike>;
type ValueGroup = KeyValsValueGroup<Latexlike>;
type Spec = Arc<ArgumentSpec<Latexlike>>;

// --- the harness -------------------------------------------------------------------------

fn pair(open: &str, close: &str) -> Arc<GroupRule<Latexlike>> {
    Arc::new(GroupRule {
        group_type: GroupType::Content,
        open: open.into(),
        close: close.into(),
    })
}

fn own() -> ValueGroup {
    ValueGroup::Rules(vec![pair("{", "}")])
}

fn class() -> ValueGroup {
    ValueGroup::Class(GroupType::Content)
}

fn list_with(syntax: Syntax) -> KeyVals {
    KeyVals::any_of([pair("[", "]")], syntax)
        .with_standalone_arguments_form(standalone_arguments_form())
}

fn list() -> KeyVals {
    list_with(Syntax::new(own()))
}

fn braces() -> KeyVals {
    KeyVals::new(GroupType::Content, Syntax::new(own()))
        .with_standalone_arguments_form(standalone_arguments_form())
}

fn flags(key: bool, value: bool) -> KeyVals {
    list_with(Syntax {
        trim_key_whitespace: key,
        trim_value_whitespace: value,
        ..Syntax::new(own())
    })
}

fn separators(entry: char, key_value: Option<char>) -> KeyVals {
    list_with(Syntax {
        entry_separator: entry,
        key_value_separator: key_value,
        ..Syntax::new(own())
    })
}

fn spec(parser: impl ArgumentParser<Latexlike> + 'static) -> Spec {
    Arc::new(ArgumentSpec::new_unnamed(parser))
}

fn code(code: &str) -> Spec {
    argument_specs(&[code]).unwrap().remove(0)
}

/// `\kv` takes the argument under test; `\b{m}`, `\o[o]`, `\n`, `env`, and `kve` whose
/// argument is the one under test.
fn package(argument: Spec) -> Package<Latexlike> {
    let mut package = Package::new("probe");
    let mut define = |name: &str, args: Vec<Spec>| {
        package.insert(CallableType::Macro, name, Arc::new(MacroSpec::new(args)));
    };
    define("kv", vec![Arc::clone(&argument)]);
    define("b", argument_specs(&["m"]).unwrap());
    define("o", argument_specs(&["o"]).unwrap());
    define("n", vec![]);
    package.insert(CallableType::Environment, "env", EnvironmentSpec::new(vec![]));
    package.insert(CallableType::Environment, "kve", EnvironmentSpec::new(vec![argument]));
    package
}

fn language(recovery: Recovery, packages: Vec<Arc<Package<Latexlike>>>) -> Language<Latexlike> {
    Language::new(
        LatexlikeDriver::new(recovery),
        ParsingState::lang_initial_with_packages(packages).expect("seed state"),
    )
    .with_descent_guard_init(StdDescentGuardInit::depth_limit(200))
}

fn run(language: &Language<Latexlike>, input: &str) -> Result<ParseResult<Latexlike>, ParseError> {
    let result = language.parse(input)?;
    validate_tree(&result.tree).unwrap();
    for node in result.tree.root().descendants() {
        check_node(node, input);
    }
    let text: String =
        TreeRecomposer::new(&mut source_recomposer()).recompose(&result.tree, ()).unwrap();
    assert_eq!(text, input, "re-emission");
    Ok(result)
}

fn is_value(node: NodeRef<'_, Latexlike>) -> bool {
    node.spec().is_some_and(|spec| {
        let spec: &dyn Any = &**spec;
        spec.is::<StandaloneArgumentsSpec<Latexlike>>()
    })
}

fn is_wrapper(node: NodeRef<'_, Latexlike>) -> bool {
    matches!(node.kind(), NodeKind::Group(data) if data.group_type.is_none())
}

fn check_node(node: NodeRef<'_, Latexlike>, input: &str) {
    let children: Vec<_> = node.children().iter().collect();
    for two in children.windows(2) {
        assert_eq!(two[0].span().end(), two[1].span().start(), "{input:?}: a gap: {two:?}");
    }
    if is_wrapper(node) || is_value(node) {
        if let (Some(first), Some(last)) = (children.first(), children.last()) {
            let expected = first.span().start()..last.span().end();
            assert_eq!(node.span().range(), expected, "{input:?}: the span of a wrapper");
        } else {
            assert!(node.span().is_empty(), "{input:?}");
        }
    }
    if let NodeKind::Chars { .. } = node.kind() {
        assert_eq!(node.chars().unwrap(), node.span().content(), "{input:?}");
        assert!(!node.span().is_empty(), "{input:?}: an empty characters node");
    }
}

fn dump_all(node: NodeRef<'_, Latexlike>) -> String {
    node.children().iter().map(dump).collect::<Vec<_>>().join(" ")
}

/// Characters as `'text'`, a comment as `%`, a group as its delimiters around its
/// children, an entry or a key as `(…)`, a callable as `name<…>`, a value as `=<…>` with
/// `*` before each content node, `=absent` for an absent value.
fn dump(node: NodeRef<'_, Latexlike>) -> String {
    match node.kind() {
        NodeKind::Chars { .. } => format!("'{}'", node.chars().unwrap()),
        NodeKind::Comment { .. } => "%".into(),
        NodeKind::Group(data) if data.group_type.is_none() => format!("({})", dump_all(node)),
        NodeKind::Group(_) => {
            let (open, close) = node.group_delimiters().unwrap();
            format!("{open}{}{close}", dump_all(node))
        }
        NodeKind::Callable(_) if is_value(node) => {
            if !node.arguments().unwrap().get(0).unwrap().is_provided() {
                return "=absent".into();
            }
            let content: Vec<_> =
                node.argument_content_nodes(0).unwrap().iter().map(|n| n.id()).collect();
            let mark = |n: NodeRef<'_, Latexlike>| {
                let star = if content.contains(&n.id()) { "*" } else { "" };
                format!("{star}{}", dump(n))
            };
            let children: Vec<_> = node
                .children()
                .iter()
                .map(|child| {
                    if child.children().iter().any(|n| content.contains(&n.id())) {
                        let (open, close) = child.group_delimiters().unwrap();
                        let inner: Vec<_> = child.children().iter().map(mark).collect();
                        format!("{open}{}{close}", inner.join(" "))
                    } else {
                        mark(child)
                    }
                })
                .collect();
            format!("=<{}>", children.join(" "))
        }
        NodeKind::Callable(data) => format!("{}<{}>", data.name, dump_all(node)),
        NodeKind::List => format!("List({})", dump_all(node)),
    }
}

/// `id @text` per diagnostic, ids without their prefix.
fn diagnostics(result: &ParseResult<Latexlike>) -> Vec<String> {
    result
        .diagnostics
        .iter()
        .map(|d| {
            let id = d.identifier().rsplit('.').next().unwrap().to_string();
            format!("{id} @{}", d.span().content())
        })
        .collect()
}

/// A tolerant parse of the whole `input`: the dump of the root and the diagnostics. A
/// strict parse must agree: the same tree without an error, else it aborts at the first.
fn probe_in(packages: Vec<Arc<Package<Latexlike>>>, input: &str) -> (String, Vec<String>) {
    let tolerant = run(&language(Recovery::Tolerant, packages.clone()), input).unwrap();
    let strict = run(&language(Recovery::Strict, packages), input);
    let error =
        tolerant.diagnostics.iter().find(|d| d.severity() == techy::error::Severity::Error);
    match (strict, error) {
        (Ok(strict), None) => {
            assert_eq!(dump(strict.tree.root()), dump(tolerant.tree.root()), "{input:?}")
        }
        // A strict parse aborts at the first error. One exception, common to all argument
        // parsers: a token that cannot be read is an error of its own in a strict parse,
        // while a tolerant parse reports the missing argument before it.
        (Err(strict), Some(first)) if !strict.identifier().starts_with("core.token.") => {
            assert_eq!(strict.identifier(), first.identifier(), "{input:?}");
            assert_eq!(strict.span().range(), first.span().range(), "{input:?}");
        }
        (Err(_), Some(_)) => {}
        (Ok(_), Some(first)) => panic!("{input:?}: strict accepts, tolerant reports {first}"),
        (Err(strict), None) => panic!("{input:?}: only strict reports {strict}"),
    }
    (dump_all(tolerant.tree.root()), diagnostics(&tolerant))
}

fn probe(parser: KeyVals, input: &str) -> (String, Vec<String>) {
    probe_in(vec![Arc::new(package(spec(parser)))], input)
}

#[track_caller]
fn expect(parser: KeyVals, input: &str, tree: &str, diagnostics: &[&str]) {
    let (actual, found) = probe(parser, &format!(r"\kv{input}"));
    assert_eq!(actual, format!("kv<{tree}>"), "{input:?}");
    assert_eq!(found, diagnostics, "{input:?}");
}

fn plain() -> KeyVals {
    list().optional().with_plain_form(Some(GroupType::Content))
}

// --- absence, and lists beside other arguments -------------------------------------------------

#[test]
fn absent_values_and_an_absent_argument() {
    let star = || list().optional().with_key("s", spec(MarkerArgumentParser::new("*")));
    expect(
        star(),
        "[s,s=,s=*,s= *]",
        "[(('s')) ',' (('s') '=' =absent) ',' (('s') '=' =<*'*'>) ',' (('s') '=' =<' ' *'*'>)]",
        &[],
    );
    // The noise before an absent value goes to the list, as noise after a value.
    expect(star(), "[s= ,t]", "[(('s') '=' =absent) ' ' ',' (('t'))]", &[]);
    expect(
        star(),
        "[s=x,t]",
        "[(('s') '=' =absent 'x') ',' (('t'))]",
        &["unexpected-content-after-value @x"],
    );
    for input in [r"\kv", r"\kv x", r"\kv{}", "\\kv% c\n", "\\kv\n\n[a]"] {
        let (tree, found) = probe(list().optional(), input);
        assert!(tree.starts_with("kv<>") && found.is_empty(), "{input:?}: {tree} {found:?}");
        let (tree, found) = probe(list(), input);
        assert!(tree.starts_with("kv<>") && found.len() == 1, "{input:?}: {tree} {found:?}");
        assert!(found[0].starts_with("missing-"), "{found:?}");
    }
    // Two lists in a row, and the environment form.
    let args = vec![spec(list().optional()), spec(braces())];
    let mut package = package(spec(list()));
    package.insert(CallableType::Macro, "two", Arc::new(MacroSpec::new(args)));
    let package = Arc::new(package);
    assert_eq!(
        probe_in(vec![Arc::clone(&package)], r"\two[a]{b=c}\two {b}").0,
        "two<[(('a'))] {(('b') '=' =<*'c'>)}> two<{(('b'))}>"
    );
    let (tree, found) = probe_in(vec![package], r"\begin{kve}[a=1,b]x,y\end{kve}");
    assert!(found.is_empty() && tree.contains("(('a') '=' =<*'1'>)"), "{tree}");
}

// --- a model of the reading rules, against random inputs ----------------------------------------

/// One entry as the reading rules describe it: the key, the value's content and whether it is a
/// delimited value, and whether something unexpected follows it.
#[derive(Debug, PartialEq)]
struct ModelEntry {
    key: String,
    value: Option<(String, bool)>,
    unexpected: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Atom {
    Text(&'static str),
    Space(&'static str),
    Comment,
    Group(&'static str),
    Separator,
    Equals,
}

impl Atom {
    fn text(self) -> &'static str {
        match self {
            Atom::Text(s) | Atom::Space(s) | Atom::Group(s) => s,
            Atom::Comment => "%c,=\n",
            Atom::Separator => ",",
            Atom::Equals => "=",
        }
    }
    fn is_noise(self) -> bool {
        matches!(self, Atom::Space(_) | Atom::Comment)
    }
}

const ATOMS: [Atom; 14] = [
    Atom::Text("a"),
    Atom::Text("é𝕏"),
    Atom::Text(r"\b{x,=]}"),
    Atom::Text("$u,v$"),
    Atom::Text(r"\begin{env},=\end{env}"),
    Atom::Space(" "),
    Atom::Space("\n"),
    Atom::Space("\n\n"),
    Atom::Space("\u{2003}"),
    Atom::Comment,
    Atom::Group("{p,q=]}"),
    Atom::Separator,
    Atom::Equals,
    Atom::Group("{}"),
];

fn join(atoms: &[Atom]) -> String {
    atoms.iter().map(|a| a.text()).collect()
}

fn trim(atoms: &[Atom]) -> &[Atom] {
    let start = atoms.iter().position(|a| !a.is_noise()).unwrap_or(atoms.len());
    let end = atoms.iter().rposition(|a| !a.is_noise()).map_or(start, |i| i + 1);
    &atoms[start..end]
}

fn model(atoms: &[Atom], trim_key: bool, trim_value: bool) -> Vec<ModelEntry> {
    let mut entries = Vec::new();
    for segment in atoms.split(|a| *a == Atom::Separator) {
        let equals = segment.iter().position(|a| *a == Atom::Equals);
        let key = &segment[..equals.unwrap_or(segment.len())];
        if equals.is_none() && key.iter().all(|a| a.is_noise()) {
            continue;
        }
        let key = join(if trim_key { trim(key) } else { key });
        let Some(equals) = equals else {
            entries.push(ModelEntry { key, value: None, unexpected: false });
            continue;
        };
        let rest = &segment[equals + 1..];
        let trimmed = if trim_value { trim(rest) } else { rest };
        let (value, unexpected) = match trimmed {
            [Atom::Group(group), after @ ..] => {
                let inner = group[1..group.len() - 1].to_string();
                ((inner, true), !after.is_empty())
            }
            plain => ((join(plain), false), false),
        };
        entries.push(ModelEntry { key, value: Some(value), unexpected });
    }
    entries
}

fn read_back(list: NodeRef<'_, Latexlike>, input: &str) -> Vec<ModelEntry> {
    let source = |nodes: Vec<NodeRef<'_, Latexlike>>| -> String {
        nodes.iter().map(|n| n.span().content()).collect()
    };
    let mut entries = Vec::new();
    for child in list.children().iter() {
        if !is_wrapper(child) {
            let noise = match child.kind() {
                NodeKind::Comment { .. } => true,
                NodeKind::Chars { .. } => {
                    let text = child.chars().unwrap();
                    text == "," || text.chars().all(char::is_whitespace)
                }
                _ => false,
            };
            assert!(noise, "{input:?}: a stray child {}", dump(child));
            continue;
        }
        let key = child.child(0).unwrap();
        assert!(is_wrapper(key), "{input:?}");
        let parts: Vec<_> = child.children().iter().collect();
        let at = parts.iter().position(|n| is_value(*n));
        let value = at.map(|at| {
            assert_eq!(parts[at - 1].chars(), Some("="), "{input:?}");
            let value = parts[at];
            let content: Vec<_> = value.argument_content_nodes(0).unwrap().iter().collect();
            let braced = value.children().iter().any(|n| {
                n.group_delimiters() == Some(("{", "}"))
                    && content.iter().all(|c| c.parent().map(|p| p.id()) == Some(n.id()))
                    && (!content.is_empty() || n.children().is_empty())
            });
            (source(content), braced)
        });
        let unexpected = at.is_some_and(|at| at + 1 < parts.len());
        if at.is_none() {
            assert_eq!(parts.len(), 1, "{input:?}: a bare entry holds its key alone");
        }
        entries.push(ModelEntry { key: source(key.children().iter().collect()), value, unexpected });
    }
    entries
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
}

#[test]
fn random_lists_agree_with_a_model_of_the_reading_rules() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut failures = Vec::new();
    for config in 0..16 {
        let (trim_key, trim_value) = (config & 1 == 0, config & 2 == 0);
        let group = if config & 4 == 0 { own() } else { class() };
        let parser = || {
            let syntax = Syntax {
                trim_key_whitespace: trim_key,
                trim_value_whitespace: trim_value,
                ..Syntax::new(group.clone())
            };
            match config & 8 == 0 {
                true => list_with(syntax),
                false => KeyVals::new(GroupType::Content, syntax)
                    .with_standalone_arguments_form(standalone_arguments_form()),
            }
        };
        let (open, close) = if config & 8 == 0 { ("[", "]") } else { ("{", "}") };
        let package = Arc::new(package(spec(parser())));
        let language = language(Recovery::Tolerant, vec![package]);
        for _ in 0..200 {
            let length = rng.below(9);
            let mut atoms = Vec::new();
            for _ in 0..length {
                let atom = ATOMS[rng.below(ATOMS.len())];
                // Line ends of two atoms in a row would make another token of both: a
                // paragraph break, or a longer one.
                let breaks =
                    |a: &Atom| matches!(a, Atom::Comment | Atom::Space("\n" | "\n\n"));
                let after_break = atoms
                    .iter()
                    .rev()
                    .find(|a| !matches!(a, Atom::Space(" ")))
                    .is_some_and(breaks);
                if matches!(atom, Atom::Space("\n" | "\n\n")) && after_break {
                    continue;
                }
                atoms.push(atom);
            }
            let input = format!(r"\kv{open}{}{close}", join(&atoms));
            let result = run(&language, &input).unwrap();
            let kv = result.tree.root().child(0).unwrap();
            let list = kv.argument_content_nodes(0).unwrap().get(0).unwrap();
            let expected = model(&atoms, trim_key, trim_value);
            let actual = read_back(list, &input);
            let errors = expected.iter().filter(|e| e.unexpected).count();
            if actual != expected || result.diagnostics.len() != errors {
                failures.push(format!(
                    "{trim_key} {trim_value} {input:?}\n  tree     {}\n  expected {expected:?}\n  {:?}",
                    dump(list),
                    diagnostics(&result)
                ));
            }
        }
    }
    failures.sort_by_key(|f| f.len());
    failures.truncate(12);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Any token soup, malformed input included: no panic, a valid tree, every byte
/// re-emitted, and a strict parse that agrees with the tolerant one.
#[test]
fn random_token_soup() {
    const SOUP: [&str; 24] = [
        "a", "é", ",", "=", " ", "\n", "\n\n", "{", "}", "[", "]", "%c\n", "%", "\\", r"\b", r"\o",
        r"\n ", r"\kv", r"\kv[", "$", r"\begin{env}", r"\end{env}", "--", r"\nosuch",
    ];
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    let nested = || {
        list()
            .with_key("a", spec(braces()))
            .with_key("é", code("m"))
            .with_key("aa", code("v"))
    };
    let parsers: Vec<fn() -> KeyVals> = vec![
        || list(),
        || flags(false, false),
        || list_with(Syntax::new(class())).with_keys_as_plain_characters(),
        || separators('-', Some(',')),
        || separators('=', None).with_plain_form(None),
        || braces(),
        || plain(),
    ];
    let mut specs: Vec<Spec> = parsers.iter().map(|p| spec(p())).collect();
    specs.push(spec(nested()));
    for argument in specs {
        let packages = vec![minilatex_package(), Arc::new(package(argument))];
        for _ in 0..150 {
            let length = rng.below(14);
            let soup: String = (0..length).map(|_| SOUP[rng.below(SOUP.len())]).collect();
            let open = ["", "[", "{"][rng.below(3)];
            probe_in(packages.clone(), &format!(r"\kv{open}{soup}"));
        }
    }
}

#[test]
fn a_random_plain_value_equals_the_optional_group_parser() {
    const SOUP: [&str; 20] = [
        "a", " ", "\n\n", "{", "}", "[", "]", "%c\n", "\\", r"\b", r"\o", r"\n ", "$", r"\begin{env}",
        r"\end{env}", "--", r"\nosuch", "{,}", r"\b{=}", "~",
    ];
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let optional = OptionalGroupArgumentParser::new(pair("[", "]"))
        .with_unwrap_lone_group(GroupType::Content);
    let ours = vec![minilatex_package(), Arc::new(package(spec(plain())))];
    let theirs = vec![minilatex_package(), Arc::new(package(spec(optional)))];
    let fingerprint = |language: &Language<Latexlike>, input: &str| {
        let result = run(language, input).unwrap();
        let nodes: Vec<_> = result
            .tree
            .root()
            .descendants()
            .map(|n| {
                let content = n.arguments().is_some_and(|a| !a.is_empty()).then(|| {
                    n.argument_content_nodes(0)
                        .map(|c| c.iter().map(|n| n.span().range()).collect::<Vec<_>>())
                });
                format!("{:?} {} {content:?} {:?}", n.span().range(), n.summary(), n.parsing_state().mode())
            })
            .collect();
        let diagnostics: Vec<_> = result
            .diagnostics
            .iter()
            .map(|d| {
                let frames: Vec<_> = d.frames().iter().map(|f| f.title().to_string()).collect();
                // The suggestions of an unknown command come in no fixed order.
                let message = d.to_string();
                let message = message.split("; did you mean").next().unwrap();
                format!("{message} {:?} {frames:?}", d.span().range())
            })
            .collect();
        (nodes, diagnostics)
    };
    let ours = language(Recovery::Tolerant, ours);
    let theirs = language(Recovery::Tolerant, theirs);
    let mut lists = 0;
    for _ in 0..800 {
        let length = rng.below(12);
        let soup: String = (0..length).map(|_| SOUP[rng.below(SOUP.len())]).collect();
        let input = format!(r"\kv[{soup}");
        // An unbalanced or escaped brace can expose a separator: then this is a list.
        let ours = fingerprint(&ours, &input);
        if ours.0.iter().any(|node| node.contains("group(?")) {
            lists += 1;
            continue;
        }
        assert_eq!(ours, fingerprint(&theirs, &input), "{input:?}");
    }
    assert!(lists < 400, "{lists}");
}

// --- hidden separators -----------------------------------------------------------------------------------

#[test]
fn specials_that_begin_with_a_separator() {
    let run = |parser: KeyVals, input: &str| {
        probe_in(vec![minilatex_package(), Arc::new(package(spec(parser)))], input)
    };
    let warning = |s: &str| format!("separator-read-as-specials @{s}");
    let dash = || separators('-', Some('='));
    assert_eq!(run(dash(), r"\kv[a-b]"), ("kv<[(('a')) '-' (('b'))]>".into(), vec![]));
    assert_eq!(
        run(dash(), r"\kv[a--b]"),
        ("kv<[(('a' --<> 'b'))]>".into(), vec![warning("--")])
    );
    assert_eq!(run(dash(), r"\kv[a---b-c]").1, [warning("---")]);
    assert_eq!(run(dash(), r"\kv[k=a--b-c]").1, [warning("--")]);
    assert_eq!(run(dash(), r"\kv[k=--b-c]").1, [warning("--")]);
    assert_eq!(run(dash(), r"\kv[--]").1, [warning("--")]);
    // Protected, a delimited value, a plain value: none.
    assert!(run(dash(), r"\kv[{a--b}-k={a--b}]").1.is_empty());
    assert!(run(dash().with_plain_form(None), r"\kv[a--b]").1.is_empty());
    // The plain form with a separator elsewhere.
    assert_eq!(run(dash().with_plain_form(None), r"\kv[a--b-c]").1, [warning("--")]);
    // As the key-value separator: in a key only.
    let value_dash = || separators(',', Some('-'));
    assert_eq!(run(value_dash(), r"\kv[a--b,c-d--e]").1, [warning("--")]);
    // `---` read where the first `-` could have been the separator.
    assert_eq!(run(value_dash(), r"\kv[a---b]").1, [warning("---")]);
}

/// Separators that the state reads as syntax: there is no separator then, and what is
/// reported is what the syntax itself deserves.
#[test]
fn separators_that_are_syntax() {
    for (separator, tree, found) in [
        ('{', "kv<[(('a') '=' =<*'1' *{'b]'>)>", &["unclosed-group @{", "unclosed-group @["][..]),
        (']', "kv<[(('a') '=' =<*'1'>)]> 'b]'", &[]),
        ('[', "kv<[(('a') '=' =<*'1' *['b']>)>", &["unclosed-group @["]),
        ('\\', "kv<[(('a') '=' =<*'1' *b<>>)]>", &["missing-mandatory-argument @]"]),
        ('%', "kv<[(('a') '=' =<*'1' %>)>", &["unclosed-group @["]),
    ] {
        let input = format!(r"\kv[a=1{separator}b]");
        let (actual, diagnostics) = probe(separators(separator, Some('=')), &input);
        assert_eq!(actual, tree, "{separator:?}");
        assert_eq!(diagnostics, found, "{separator:?}");
    }
}

// --- other delimiters and separators -----------------------------------------------------------------------------

#[test]
fn other_delimiters_and_separators() {
    // Separators of several bytes, next to characters of several bytes.
    expect(
        separators('→', Some('é')),
        "[ 𝕏é𝕐 → {→é}é {𝕏→} →ü]",
        "[' ' (('𝕏') 'é' =<*'𝕐' ' '>) '→' ' ' (({'→é'}) 'é' =<' ' {*'𝕏→'}>) ' ' '→' (('ü'))]",
        &[],
    );
    // Several pairs, one of several characters. An opened pair closes by its own closer.
    let several = || {
        KeyVals::any_of(
            [pair("[", "]"), pair("<<", ">>"), pair("(", ")")],
            Syntax::new(ValueGroup::Rules(vec![pair("{", "}"), pair("|<", ">|")])),
        )
        .with_standalone_arguments_form(standalone_arguments_form())
    };
    expect(several(), "[a=1>>,b)]", "[(('a') '=' =<*'1>>'>) ',' (('b)'))]", &[]);
    expect(several(), "<<a=|<x,>>>|,b]>>", "<<(('a') '=' =<|<*'x,>>'>|>) ',' (('b]'))>>", &[]);
    expect(several(), "(a={)},b=x|<,)>|)", "((('a') '=' =<{*')'}>) ',' (('b') '=' =<*'x' *|<',)'>|>))", &[]);
    // The delimiters of the list also protect a value.
    let same = || list_with(Syntax::new(ValueGroup::Rules(vec![pair("[", "]")])));
    expect(same(), "[a=[x,y],b=u[,]v]", "[(('a') '=' =<[*'x,y']>) ',' (('b') '=' =<*'u' *[','] *'v'>)]", &[]);
}

fn without_groups(overrides: GroupOverrides<Latexlike>) -> ParsingStateDelta<Latexlike> {
    ParsingStateDelta::new()
        .rules(TokenRulesOverrides { groups: overrides, ..TokenRulesOverrides::default() })
}

/// The whole list under a state without a group rule: the parser's own pairs still work.
/// (With the groups feature switched off, the list does not open at all: the rule-form
/// argument parsers have that in common, see the second half.)
#[test]
fn a_list_under_a_state_without_groups() {
    let no_rules = || GroupOverrides { rules: Some(vec![]), ..GroupOverrides::default() };
    let argument = ArgumentSpec::new_unnamed(list().optional())
        .with_state_delta(without_groups(no_rules()));
    let (tree, found) = probe_in(
        vec![Arc::new(package(Arc::new(argument)))],
        r"\kv[a={x,]y},{b=u{,]}v] {t}",
    );
    assert_eq!(
        tree,
        "kv<[(('a') '=' =<{*'x,]y'}>) ',' (('{b') '=' =<*'u' *{',]'} *'v'>)]> ' ' {'t'}"
    );
    assert!(found.is_empty(), "{found:?}");

    let off = || GroupOverrides { enabled: Some(false), ..GroupOverrides::default() };
    let optional = OptionalGroupArgumentParser::new(pair("[", "]"));
    for argument in
        [ArgumentSpec::new_unnamed(list().optional()), ArgumentSpec::new_unnamed(optional)]
    {
        let argument = Arc::new(argument.with_state_delta(without_groups(off())));
        let (tree, _) = probe_in(vec![Arc::new(package(argument))], r"\kv[a]");
        assert_eq!(tree, "kv<> '[a]'");
    }
    // A value under such a state.
    let base = list();
    let raw = ArgumentSpec::new(base.value_parser(), "raw").with_state_delta(without_groups(off()));
    expect(
        base.with_key("raw", Arc::new(raw)),
        "[raw={a],b},raw= u{v,]}w ,raw=x]",
        "[(('raw') '=' =<{*'a],b'}>) ',' (('raw') '=' =<' ' *'u' *{'v,]'} *'w' ' '>) ',' (('raw') '=' =<*'x'>)]",
        &[],
    );
}

/// An identity restage keeps the tree of a list.
#[test]
fn a_list_can_be_restaged() {
    use std::convert::Infallible;
    use techy::transform::{Restage, RestageContext, TreeRestager};
    let language = language(Recovery::Strict, vec![Arc::new(package(spec(list())))]);
    let input = r"\kv[a = {x} , b=y{z} ,c=,=%c
 d, e]";
    let result = run(&language, input).unwrap();
    let copy = TreeRestager::new(
        &mut |_: NodeRef<'_, Latexlike>, _: &mut RestageContext<'_, Latexlike, (), ()>| {
            Ok::<_, Infallible>(Restage::Descend(()))
        },
    )
    .restage(&result.tree)
    .unwrap();
    validate_tree(&copy).unwrap();
    assert_eq!(dump(copy.root()), dump(result.tree.root()));
}
