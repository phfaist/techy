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
    ArgumentParser, GroupArgumentParser, KeyValsArgumentParser, KeyValsSyntax,
    KeyValsValueGroup, MarkerArgumentParser, OptionalGroupArgumentParser,
};
use techy::core::node::{validate_tree, NodeKind, NodeRef, NodeSlice};
use techy::core::specs::{ArgumentSpec, Package, ScopeOp, StandaloneArgumentsSpec};
use techy::core::token::{
    CommandOverrides, CommentOverrides, GroupOverrides, GroupRule, ParagraphOverrides,
    SpecialsOverrides, TokenRulesOverrides, WhitespaceOverrides,
};
use techy::core::{Language, ParseResult, ParsingState, ParsingStateDelta, StdDescentGuardInit};
use techy::error::{ParseError, Recovery};
use techy::extract::{keyvals_argument, KeyValsArgument, ParsedKeyVals};
use techy::latexlike::minidefs::minilatex_package;
use techy::latexlike::{
    argument_specs, source_recomposer, standalone_arguments_form, CallableType, EnvironmentSpec,
    Event, GroupType, Latexlike, LatexlikeDriver, MacroSpec, Mode,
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

fn is_classless(node: NodeRef<'_, Latexlike>) -> bool {
    matches!(node.kind(), NodeKind::Group(data) if data.group_type.is_none())
}

/// Whether `node` is the group of a list. No other construct of these tests makes a group
/// without a class and with an opening delimiter.
fn is_list(node: NodeRef<'_, Latexlike>) -> bool {
    is_classless(node) && node.group_delimiters().is_some_and(|(open, _)| !open.is_empty())
}

/// Checks that the children of a list are entry groups, which tile the list: every one ends
/// with the same separator of one character, except the last, which may end without one and
/// then holds something.
fn check_list(list: NodeRef<'_, Latexlike>, input: &str) {
    let entries: Vec<_> = list.children().iter().collect();
    let mut separators = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        assert!(is_classless(*entry), "{input:?}: a stray child {}", dump(*entry));
        let (open, close) = entry.group_delimiters().unwrap();
        assert_eq!(open, "", "{input:?}");
        if close.is_empty() {
            assert_eq!(i + 1, entries.len(), "{input:?}: only the last entry has no separator");
            assert!(!entry.children().is_empty(), "{input:?}: an empty last entry");
        } else {
            assert_eq!(close.chars().count(), 1, "{input:?}");
            separators.push(close);
        }
    }
    separators.dedup();
    assert!(separators.len() <= 1, "{input:?}: {separators:?}");
    for entry in &entries {
        check_entry(*entry, input);
    }
    let (open, _) = list.group_delimiters().unwrap();
    if let Some(first) = entries.first() {
        assert_eq!(first.span().start(), list.span().start() + open.len(), "{input:?}");
    }
}

/// Checks the nodes of an entry: noise, then the key, then noise alone or a value right after
/// the key. An entry of noise alone has no key. In the region of the value, the first node
/// besides noise is the key-value separator, and the content comes after it.
fn check_entry(entry: NodeRef<'_, Latexlike>, input: &str) {
    let nodes: Vec<_> = entry.children().iter().collect();
    let Some(at) = nodes.iter().position(|node| !is_noise(*node)) else { return };
    assert!(is_classless(nodes[at]), "{input:?}: no key first: {}", dump(entry));
    assert_eq!(nodes[at].group_delimiters(), Some(("", "")), "{input:?}");
    let rest = &nodes[at + 1..];
    let Some(value) = rest.first().copied().filter(|node| is_value(*node)) else {
        assert!(rest.iter().all(|n| is_noise(*n)), "{input:?}: content after a bare key");
        assert!(!nodes[at].children().is_empty(), "{input:?}: an empty bare key");
        return;
    };
    let region: Vec<_> = value.children().iter().collect();
    assert_eq!(value.argument_nodes(0).unwrap().len(), region.len(), "{input:?}");
    let separator = region.iter().position(|node| !is_noise(*node)).unwrap();
    assert_eq!(region[separator].chars().map(|c| c.chars().count()), Some(1), "{input:?}");
    for content in value.argument_content_nodes(0).unwrap().iter() {
        let before = region[..=separator].iter().any(|node| node.id() == content.id());
        assert!(!before, "{input:?}: the separator is content");
    }
}

/// A comment, or characters that are all whitespace.
fn is_noise(node: NodeRef<'_, Latexlike>) -> bool {
    matches!(node.kind(), NodeKind::Comment { .. })
        || node.chars().is_some_and(|text| text.chars().all(char::is_whitespace))
}

fn check_node(node: NodeRef<'_, Latexlike>, input: &str) {
    let children: Vec<_> = node.children().iter().collect();
    for two in children.windows(2) {
        assert_eq!(two[0].span().end(), two[1].span().start(), "{input:?}: a gap: {two:?}");
    }
    if is_list(node) {
        check_list(node, input);
    } else if is_classless(node) || is_value(node) {
        // The span is that of the children, and for an entry also of the separator after them.
        let (_, close) = node.group_delimiters().unwrap_or_default();
        let end = node.span().end() - close.len();
        assert_eq!(&input[end..node.span().end()], close, "{input:?}");
        if let (Some(first), Some(last)) = (children.first(), children.last()) {
            let expected = first.span().start()..last.span().end();
            assert_eq!(node.span().start()..end, expected, "{input:?}: the span of a wrapper");
        } else {
            assert_eq!(node.span().start(), end, "{input:?}");
        }
    }
    if is_value(node) {
        let argument = node.arguments().unwrap().get(0).unwrap();
        assert!(argument.is_provided(), "{input:?}: a value is always provided");
    }
    if let NodeKind::Chars { .. } = node.kind() {
        assert_eq!(node.chars().unwrap(), node.span().content(), "{input:?}");
        assert!(!node.span().is_empty(), "{input:?}: an empty characters node");
    }
}

fn dump_all(node: NodeRef<'_, Latexlike>) -> String {
    node.children().iter().map(dump).collect::<Vec<_>>().join(" ")
}

/// Characters as `'text'`, a comment as `%`, a group as its children between its delimiters.
/// A group without a class is `(…)` with its closing delimiter behind it, `(…),` for an entry,
/// and `~[…]` if it has an opening delimiter, as a list. A callable is `name<…>`, and a value,
/// whose name is empty, is `<…>` with `*` before each content node.
fn dump(node: NodeRef<'_, Latexlike>) -> String {
    match node.kind() {
        NodeKind::Chars { .. } => format!("'{}'", node.chars().unwrap()),
        NodeKind::Comment { .. } => "%".into(),
        NodeKind::Group(_) => delimited(node, &dump_all(node)),
        NodeKind::Callable(_) if is_value(node) => {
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
                        let inner: Vec<_> = child.children().iter().map(mark).collect();
                        delimited(child, &inner.join(" "))
                    } else {
                        mark(child)
                    }
                })
                .collect();
            format!("<{}>", children.join(" "))
        }
        NodeKind::Callable(data) => format!("{}<{}>", data.name, dump_all(node)),
        NodeKind::List => format!("List({})", dump_all(node)),
    }
}

/// The dump of a group around that of its children.
fn delimited(group: NodeRef<'_, Latexlike>, children: &str) -> String {
    match (group.group_type(), group.group_delimiters().unwrap()) {
        (None, ("", close)) => format!("({children}){close}"),
        (None, (open, close)) => format!("~{open}{children}{close}"),
        (Some(_), (open, close)) => format!("{open}{children}{close}"),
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
        "~[(('s')), (('s') <'='>), (('s') <'=' *'*'>), (('s') <'=' ' ' *'*'>)]",
        &[],
    );
    // An absent value is provided, without content. The noise before it goes to the entry, as
    // noise after a value.
    expect(star(), "[s= ,t]", "~[(('s') <'='> ' '), (('t'))]", &[]);
    expect(
        star(),
        "[s=x,t]",
        "~[(('s') <'='> 'x'), (('t'))]",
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
        "two<~[(('a'))] ~{(('b') <'=' *'c'>)}> two<~{(('b'))}>"
    );
    let (tree, found) = probe_in(vec![package], r"\begin{kve}[a=1,b]x,y\end{kve}");
    assert!(found.is_empty() && tree.contains("(('a') <'=' *'1'>)"), "{tree}");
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

fn read_back(list: NodeRef<'_, Latexlike>, input: &str, trim_value: bool) -> Vec<ModelEntry> {
    let source = |nodes: Vec<NodeRef<'_, Latexlike>>| -> String {
        nodes.iter().map(|n| n.span().content()).collect()
    };
    let mut entries = Vec::new();
    for entry in list.children().iter() {
        let parts: Vec<_> = entry.children().iter().collect();
        let Some(at) = parts.iter().position(|n| !is_noise(*n)) else { continue };
        let key = parts[at];
        assert!(is_classless(key), "{input:?}: no key first: {}", dump(entry));
        assert_eq!(key.group_delimiters(), Some(("", "")), "{input:?}");
        let value = parts.get(at + 1).copied().filter(|n| is_value(*n));
        let rest = &parts[at + 1 + usize::from(value.is_some())..];
        let unexpected = !rest.iter().all(|n| is_noise(*n))
            // Noise is unexpected as well where the list does not trim it.
            || (!trim_value && value.is_some() && !rest.is_empty());
        let value = value.map(|value| {
            let region: Vec<_> = value.children().iter().collect();
            let content: Vec<_> = value.argument_content_nodes(0).unwrap().iter().collect();
            // Noise and the separator come first, outside the content.
            let separator = region.iter().position(|n| !is_noise(*n)).unwrap();
            assert_eq!(region[separator].chars(), Some("="), "{input:?}");
            assert!(region[..=separator].iter().all(|n| content.iter().all(|c| c.id() != n.id())));
            let braced = region[separator + 1..].iter().any(|n| {
                n.group_delimiters() == Some(("{", "}"))
                    && content.iter().all(|c| c.parent().map(|p| p.id()) == Some(n.id()))
                    && (!content.is_empty() || n.children().is_empty())
            });
            (source(content), braced)
        });
        assert!(value.is_some() || !unexpected, "{input:?}: content after a bare key");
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
            let list = kv.child(0).unwrap();
            assert!(is_list(list), "{input:?}");
            let entries = kv.argument_content_nodes(0).unwrap();
            assert_eq!(entries.len(), list.children().len(), "{input:?}");
            let separators = atoms.iter().filter(|a| **a == Atom::Separator).count();
            let has_last = !matches!(atoms.last(), None | Some(Atom::Separator));
            assert_eq!(entries.len(), separators + usize::from(has_last), "{input:?}");
            let expected = model(&atoms, trim_key, trim_value);
            let actual = read_back(list, &input, trim_value);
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

/// What the reader finds: the source of each key, and of the content of its value.
fn read_view(list: ParsedKeyVals<'_, Latexlike>) -> Vec<(String, Option<String>)> {
    let source = |nodes: NodeSlice<'_, Latexlike>| -> String {
        nodes.iter().map(|n| n.span().content()).collect()
    };
    list.iter()
        .map(|entry| {
            let content = entry.value().map(|value| source(value.content().unwrap()));
            (source(entry.key_nodes()), content)
        })
        .collect()
}

fn list_of<'t>(node: NodeRef<'t, Latexlike>, input: &str) -> ParsedKeyVals<'t, Latexlike> {
    match keyvals_argument(node, 0) {
        Ok(Some(KeyValsArgument::List(list))) => list,
        other => panic!("{input:?}: {other:?}"),
    }
}

/// The reader finds the entries of the model, in the list itself and in a list that is the
/// value of a key.
#[test]
fn the_reader_agrees_with_the_model() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let parser = list().with_key("see", spec(braces()));
    let language = language(Recovery::Tolerant, vec![Arc::new(package(spec(parser)))]);
    for round in 0..600 {
        let mut atoms: Vec<Atom> = Vec::new();
        for _ in 0..rng.below(10) {
            // No line ends: two in a row would make another token.
            let atom = ATOMS[rng.below(ATOMS.len())];
            if !matches!(atom, Atom::Comment | Atom::Space("\n" | "\n\n")) {
                atoms.push(atom);
            }
        }
        let expected: Vec<_> = model(&atoms, true, true)
            .into_iter()
            .map(|entry| (entry.key, entry.value.map(|(content, _)| content)))
            .collect();
        let text = join(&atoms);
        let nested = round % 2 == 1;
        let input = match nested {
            true => format!(r"\kv[z, see = {{{text}}} , y=1]"),
            false => format!(r"\kv[{text}]"),
        };
        let result = run(&language, &input).unwrap();
        let mut list = list_of(result.tree.root().child(0).unwrap(), &input);
        if nested {
            assert_eq!(list.len(), 3, "{input:?}");
            let see = list.get("see").unwrap().value().unwrap();
            list = list_of(see.node(), &input);
        }
        assert_eq!(read_view(list), expected, "{input:?}");
    }
}

/// Lists in lists, closed or not: a long chain ends at the default descent limit under both
/// policies.
#[test]
fn deep_nesting_ends_at_the_descent_limit() {
    let limit = |parser: KeyVals, nests: &[(&str, &str)]| {
        let package = Arc::new(package(spec(parser)));
        for recovery in [Recovery::Tolerant, Recovery::Strict] {
            let language = language(recovery, vec![Arc::clone(&package)])
                .with_descent_guard_init(StdDescentGuardInit::default());
            for (open, close) in nests {
                let input = format!(r"\kv[{}{}]", open.repeat(2000), close.repeat(2000));
                let Err(error) = language.parse(&*input) else { panic!("no limit") };
                assert!(error.identifier().contains("descent"), "{}", error.identifier());
            }
        }
    };
    limit(list(), &[(r"\kv[a=", "]"), (r"\kv[a=", ""), (r"\kv[", "]"), ("{a=", "}")]);
    // Commands are off in the lists, and on again in the braces.
    let reverts = raw(list()).without_content_state_delta_in_nested_groups();
    limit(reverts, &[(r"{\kv[a=", "]}"), (r"a={\kv[", "]}"), (r"a=b{\kv[", "]}")]);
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
        || raw(list()),
        || raw(braces()).without_content_state_delta_in_nested_groups(),
        || raw(list_with(Syntax::new(class()))).without_content_state_delta_in_nested_groups(),
        || {
            plain()
                .with_content_state_delta(rules(TokenRulesOverrides::disable_all()))
                .without_content_state_delta_in_nested_groups()
        },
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

// --- the state of the content --------------------------------------------------------------------

fn rules(rules: TokenRulesOverrides<Latexlike>) -> ParsingStateDelta<Latexlike> {
    ParsingStateDelta::new().rules(rules)
}

/// `parser` with commands and specials off in the content of the list.
fn raw(parser: KeyVals) -> KeyVals {
    parser.with_content_state_delta(rules(TokenRulesOverrides {
        commands: CommandOverrides::disable(),
        specials: SpecialsOverrides::disable(),
        ..TokenRulesOverrides::default()
    }))
}

/// The keys and values that the reader finds in `\kv` + `input`, as [`read_view`] answers
/// them. The parse must be clean.
fn read(parser: KeyVals, input: &str) -> Vec<(String, Option<String>)> {
    let input = format!(r"\kv{input}");
    let language = language(Recovery::Strict, vec![Arc::new(package(spec(parser)))]);
    let result = run(&language, &input).unwrap();
    assert!(result.diagnostics.is_empty(), "{input:?}");
    read_view(list_of(result.tree.root().child(0).unwrap(), &input))
}

#[test]
fn the_reader_reads_a_list_with_a_content_delta_like_any_other() {
    let expected = |entries: &[(&str, Option<&str>)]| -> Vec<(String, Option<String>)> {
        entries.iter().map(|(k, v)| (k.to_string(), v.map(String::from))).collect()
    };
    // Where the delta makes no difference, the answers are those without it.
    let input = "[a, k = 1 ,=x, , g={u,{v}} %c\n, e=, l=p{q,r}]";
    let without = read(list(), input);
    assert_eq!(without.len(), 6);
    assert_eq!(read(raw(list()), input), without);
    let with_both = raw(list()).without_content_state_delta_in_nested_groups();
    assert_eq!(read(with_both, input), without);

    // `\x` is not defined, so a strict parse accepts it as characters only.
    assert_eq!(
        read(raw(list()), r"[\x, k=\x, g={\x}]"),
        expected(&[(r"\x", None), ("k", Some(r"\x")), ("g", Some(r"\x"))])
    );
    let reverts = || raw(list()).without_content_state_delta_in_nested_groups();
    assert_eq!(
        read(reverts(), r"[\x{a}, k=\x{\n}, g={\b{a,b}}]"),
        expected(&[(r"\x{a}", None), ("k", Some(r"\x{\n}")), ("g", Some(r"\b{a,b}"))])
    );
    expect(
        reverts(),
        r"[\x{\n}, k=\x{\n}, g={\b{a,b}}]",
        r"~[(('\x' {n<>})), (' ' ('k') <'=' *'\x' *{n<>}>), (' ' ('g') <'=' {*b<{'a,b'}>}>)]",
        &[],
    );
    // The plain form.
    let language = language(
        Recovery::Strict,
        vec![Arc::new(package(spec(reverts().with_plain_form(Some(GroupType::Content)))))],
    );
    let result = run(&language, r"\kv[{\n}]").unwrap();
    match keyvals_argument(result.tree.root().child(0).unwrap(), 0) {
        Ok(Some(KeyValsArgument::Plain(nodes))) => {
            assert_eq!(nodes.iter().map(dump).collect::<Vec<_>>(), ["n<>"]);
        }
        other => panic!("{other:?}"),
    }
}

/// The delta of the argument's spec covers the search for the list, and the content delta
/// does not.
#[test]
fn the_content_delta_and_the_delta_of_the_argument() {
    let no_comments = || {
        rules(TokenRulesOverrides {
            comments: CommentOverrides::disable(),
            ..TokenRulesOverrides::default()
        })
    };
    let input = "%c\n[%a,b]";
    expect(
        list().with_content_state_delta(no_comments()),
        input,
        "% ~[(('%a')), (('b'))]",
        &[],
    );
    let argument = ArgumentSpec::new_unnamed(list().optional()).with_state_delta(no_comments());
    let package = Arc::new(package(Arc::new(argument)));
    let (tree, _) = probe_in(vec![package], &format!(r"\kv{input}"));
    assert!(tree.starts_with("kv<>"), "{tree}");
}

/// `parser` with `delta` on the spec of the value of every key.
fn with_value_delta(parser: KeyVals, delta: ParsingStateDelta<Latexlike>) -> KeyVals {
    let value = ArgumentSpec::new_unnamed(parser.value_parser()).with_state_delta(delta);
    parser.with_unknown_key_value(Arc::new(value))
}

/// The content of a list encloses its nested groups, also where they are read without the
/// content delta. If this delta leaves math mode, the content is the innermost context that is
/// not math, and an event that leaves math mode returns to it, with the delta.
#[test]
fn leaving_math_mode_in_a_nested_group_returns_to_a_content_state_that_is_not_math() {
    let exit_math = || ParsingStateDelta::new().event(Event::ExitMathContext);
    let parse = |parser: KeyVals, input: &str| {
        let text = ArgumentSpec::new_unnamed(GroupArgumentParser::new(GroupType::Content))
            .with_state_delta(exit_math());
        let mut package = package(spec(parser));
        package.insert(CallableType::Macro, "t", MacroSpec::new(vec![Arc::new(text)]));
        let result = run(&language(Recovery::Strict, vec![Arc::new(package)]), input).unwrap();
        assert!(result.diagnostics.is_empty(), "{input:?}");
        // The macro stands in a nested group, which is in math mode as the list is.
        for node in result.tree.root().descendants().filter(|n| n.macro_name() == Some("t")) {
            assert_eq!(node.parsing_state().mode(), Mode::Math, "{input:?}");
        }
        dump_all(result.tree.root())
    };
    let commands_off = |delta: ParsingStateDelta<Latexlike>| {
        delta.rules(TokenRulesOverrides {
            commands: CommandOverrides::disable(),
            ..TokenRulesOverrides::default()
        })
    };
    let in_value_tree = |n: &str| {
        format!("$kv<~[(('k') <'=' {{*{n}}}>), (('l') <'=' *'a' *{{{n}}} *{{{n}}}>)]>$")
    };
    let in_group_tree = |n: &str| {
        let t = format!("t<{{{n}}}>");
        format!("$kv<~[(({{{t}}})), (('k') <'=' {{*{t}}}>), (('l') <'=' *'a' *{{{t}}}>)]>$")
    };
    type Case<'a> = (&'a dyn Fn() -> KeyVals, &'a str, &'a dyn Fn(&str) -> String);
    let cases: [Case<'_>; 2] = [
        // The event in the delta of a value.
        (
            &|| with_value_delta(list(), exit_math()),
            r"$\kv[k={\n},l=a{\n}{\n}]$",
            &in_value_tree,
        ),
        // The event in the delta of an argument in a nested group.
        (&list, r"$\kv[{\t{\n}},k={\t{\n}},l=a{\t{\n}}]$", &in_group_tree),
    ];
    for (parser, input, tree) in cases {
        let with = |delta| {
            let parser = parser().with_content_state_delta(delta);
            parse(parser.without_content_state_delta_in_nested_groups(), input)
        };
        for to_text in [ParsingStateDelta::new().mode(Mode::Text), exit_math()] {
            assert_eq!(with(commands_off(to_text)), tree(r"'\n'"));
        }
        // A delta that keeps the mode: the event leads to the text around the list.
        assert_eq!(with(commands_off(ParsingStateDelta::new())), tree("n<>"));
        assert_eq!(parse(parser(), input), tree("n<>"));
    }

    // The same where the delta of a value enters math mode, in a list that stands in text.
    let math_value = || with_value_delta(list(), ParsingStateDelta::new().mode(Mode::Math));
    let input = r"\kv[k={\t{\n}}]";
    let tree = |n: &str| format!("kv<~[(('k') <'=' {{*t<{{{n}}}>}}>)]>");
    let parser = math_value().with_content_state_delta(commands_off(ParsingStateDelta::new()));
    assert_eq!(
        parse(parser.without_content_state_delta_in_nested_groups(), input),
        tree(r"'\n'")
    );
    assert_eq!(parse(math_value(), input), tree("n<>"));
}

/// The state of the groups in a value is not derived for a value without a group: here, this
/// derivation would fail, because the delta of the value needs the content delta.
#[test]
fn a_value_without_groups_does_not_need_the_state_of_its_groups() {
    let extra = Arc::new(Package::<Latexlike>::new("extra"));
    let push = ParsingStateDelta::new().scope_op(ScopeOp::Push(extra));
    let unload = ParsingStateDelta::new().scope_op(ScopeOp::Unload { name: "extra".into() });
    let parser = || {
        with_value_delta(list(), unload.clone())
            .with_content_state_delta(push.clone())
            .without_content_state_delta_in_nested_groups()
    };
    expect(parser(), r"[k=\b{a},l=]", "~[(('k') <'=' *b<{'a'}>>), (('l') <'='>)]", &[]);
    for (input, tree) in [
        ("[k={a}]", "~[(('k') <'=' {*'a'}>)]"),
        ("[k=a{b}{c}]", "~[(('k') <'=' *'a' *{'b'} *{'c'}>)]"),
    ] {
        expect(parser(), input, tree, &["scope-op-failed @"]);
    }
}

/// Content deltas of every kind, by name.
fn content_deltas() -> Vec<(&'static str, ParsingStateDelta<Latexlike>)> {
    let off = TokenRulesOverrides::<Latexlike>::default;
    let groups = |groups| rules(TokenRulesOverrides { groups, ..off() });
    let pairs = |pairs| groups(GroupOverrides { rules: Some(pairs), ..GroupOverrides::default() });
    let commands = CommandOverrides::disable;
    vec![
        ("nothing", ParsingStateDelta::new()),
        ("commands", rules(TokenRulesOverrides { commands: commands(), ..off() })),
        ("groups", groups(GroupOverrides::disable())),
        ("angles", pairs(vec![pair("<", ">")])),
        ("brackets", pairs(vec![pair("{", "}"), pair("[", "]")])),
        (
            "temporary",
            groups(GroupOverrides {
                temporary: Some(vec![pair("<", ">")]),
                ..GroupOverrides::default()
            }),
        ),
        ("comments", rules(TokenRulesOverrides { comments: CommentOverrides::disable(), ..off() })),
        (
            "whitespace",
            rules(TokenRulesOverrides { whitespace: WhitespaceOverrides::disable(), ..off() }),
        ),
        (
            "paragraphs",
            rules(TokenRulesOverrides { paragraphs: ParagraphOverrides::disable(), ..off() }),
        ),
        ("all", rules(TokenRulesOverrides::disable_all())),
        ("math", ParsingStateDelta::new().mode(Mode::Math)),
        (
            "text",
            rules(TokenRulesOverrides { commands: commands(), ..off() }).mode(Mode::Text),
        ),
        (
            "failing",
            ParsingStateDelta::new().scope_op(ScopeOp::Unload { name: "nowhere".into() }),
        ),
    ]
}

/// Lists in brackets and in braces, with both brace pairs for values.
fn lists_of_every_form() -> Vec<KeyVals> {
    let on = rules(TokenRulesOverrides {
        commands: CommandOverrides { enabled: Some(true), ..CommandOverrides::default() },
        ..TokenRulesOverrides::default()
    });
    let mut lists = Vec::new();
    for group in [own(), class()] {
        for trim in [true, false] {
            let syntax = || Syntax {
                trim_key_whitespace: trim,
                trim_value_whitespace: trim,
                ..Syntax::new(group.clone())
            };
            let in_braces = KeyVals::new(GroupType::Content, syntax())
                .with_standalone_arguments_form(standalone_arguments_form());
            for form in [list_with(syntax()), in_braces] {
                let value = ArgumentSpec::new_unnamed(form.value_parser());
                let nested = raw(braces()).without_content_state_delta_in_nested_groups();
                let form = form
                    .with_key("a", spec(nested))
                    .with_key("b", Arc::new(value.with_state_delta(on.clone())))
                    .with_key("é", code("m"));
                lists.push(match trim {
                    true => form.with_plain_form(Some(GroupType::Content)),
                    false => form.require_adjacent(),
                });
            }
        }
    }
    lists
}

/// `\kv` with a random argument, at times in math or in braces.
fn random_argument(rng: &mut Rng) -> String {
    const SOUP: [&str; 25] = [
        "a", "b", "é", ",", "=", "=", ",", " ", "\n", "\n\n", "{", "}", "[", "]", "<", ">", "%c\n",
        "\\", r"\b", r"\o", r"\n ", r"\kv", "$", "{x}", r"{\n}",
    ];
    let length = rng.below(16);
    let soup: String = (0..length).map(|_| SOUP[rng.below(SOUP.len())]).collect();
    let before = ["", "$", "{"][rng.below(3)];
    let open = ["[", "{", ""][rng.below(3)];
    let after = ["]", "}", "", "]$", "}}"][rng.below(5)];
    format!(r"{before}\kv{open}{soup}{after}")
}

/// The laws of [`random_token_soup`] hold under every content delta.
#[test]
fn random_lists_under_every_content_delta() {
    let mut rng = Rng(0xabcd_ef01_2345_6789);
    for (name, delta) in content_deltas() {
        for (i, parser) in lists_of_every_form().into_iter().enumerate() {
            let mut parser = parser.with_content_state_delta(delta.clone());
            if i % 3 != 0 {
                parser = parser.without_content_state_delta_in_nested_groups();
            }
            let packages = vec![minilatex_package(), Arc::new(package(spec(parser)))];
            for _ in 0..40 {
                let input = random_argument(&mut rng);
                println!("{name} {i} {input:?}"); // shown if the test fails
                probe_in(packages.clone(), &input);
            }
        }
    }
}

/// A tolerant parser for `\kv` with the argument `parser`. If `bare`, the language does not
/// declare the braces.
fn tolerant(parser: KeyVals, bare: bool) -> Language<Latexlike> {
    let packages = vec![minilatex_package(), Arc::new(package(spec(parser)))];
    if !bare {
        return language(Recovery::Tolerant, packages);
    }
    let parentheses = rules(TokenRulesOverrides {
        groups: GroupOverrides {
            rules: Some(vec![pair("(", ")")]),
            ..GroupOverrides::default()
        },
        ..TokenRulesOverrides::default()
    });
    let state = ParsingState::lang_initial_with_packages(packages).unwrap();
    let state = state.derived(&parentheses).unwrap();
    Language::new(LatexlikeDriver::new(Recovery::Tolerant), state)
        .with_descent_guard_init(StdDescentGuardInit::depth_limit(200))
}

/// The nodes below `node`, each with its mode and its token rules, except for groups.
fn states_below(node: NodeRef<'_, Latexlike>) -> Vec<String> {
    node.descendants()
        .map(|n| match n.kind() {
            NodeKind::Group(_) => dump(n),
            _ => {
                let state = n.parsing_state();
                format!("{} {:?} {:?}", dump(n), state.mode(), state.rules())
            }
        })
        .collect()
}

/// Without a content delta, the setting for nested groups changes nothing; nor does it with
/// a delta that changes nothing.
#[test]
fn the_setting_for_nested_groups_alone_changes_nothing() {
    let mut rng = Rng(0x1357_9bdf_0246_8ace);
    let count = lists_of_every_form().len();
    for (i, bare) in (0..count).flat_map(|i| [(i, false), (i, true)]) {
        let parser = || lists_of_every_form().remove(i);
        let nothing = || parser().with_content_state_delta(ParsingStateDelta::new());
        let languages = [
            parser(),
            parser().without_content_state_delta_in_nested_groups(),
            nothing(),
            nothing().without_content_state_delta_in_nested_groups(),
        ]
        .map(|parser| tolerant(parser, bare));
        for _ in 0..100 {
            let input = random_argument(&mut rng);
            let [expected, others @ ..] = languages.each_ref().map(|language| {
                let result = run(language, &input).unwrap();
                (states_below(result.tree.root()), diagnostics(&result))
            });
            for other in others {
                assert_eq!(other, expected, "{i} {bare} {input:?}");
            }
        }
    }
}

/// A nested group that is read without the content delta is the group of a list without
/// this delta, down to the states of its nodes.
///
/// One combination is excluded: a list in math whose content delta leaves math mode, and a
/// group in a value whose own delta has the event that leaves math mode. The event then returns
/// to the content of the list, with the content delta, and without this delta to the text
/// around the list. (No group here has such an event inside it, which would do the same.)
#[test]
fn a_nested_group_without_the_content_delta_is_that_of_a_list_without_it() {
    const INNER: [&str; 17] = [
        "a", ",", "=", " ", "\n\n", "%c]}\n", "[", "]", "(", ")", "<", ">", r"\n ", r"\b{x]}",
        "{y]}", "$u$", r"\o[,]",
    ];
    let values: [fn() -> ParsingStateDelta<Latexlike>; 4] = [
        ParsingStateDelta::new,
        || ParsingStateDelta::new().event(Event::ExitMathContext),
        || ParsingStateDelta::new().mode(Mode::Math),
        || {
            rules(TokenRulesOverrides {
                comments: CommentOverrides::disable(),
                ..TokenRulesOverrides::default()
            })
        },
    ];
    let mut rng = Rng(0x7777_1234_5678_9abc);
    let mut compared = 0;
    for (name, delta) in content_deltas() {
        for (value, group, bare) in values.iter().flat_map(|value| {
            [(value, own(), false), (value, own(), true), (value, class(), false)]
        }) {
            let without = || {
                let list = list_with(Syntax::new(group.clone()));
                with_value_delta(list.with_plain_form(Some(GroupType::Content)), value())
            };
            let with = without()
                .with_content_state_delta(delta.clone())
                .without_content_state_delta_in_nested_groups();
            let languages = [tolerant(with, bare), tolerant(without(), bare)];
            for shape in ["k#", "k=#", "k=a#", "#", "k={a}x#", "k=a{b}#"] {
                let inner: String =
                    (0..rng.below(7)).map(|_| INNER[rng.below(INNER.len())]).collect();
                for math in ["", "$"] {
                    let content_leaves_math = math == "$" && delta.mode == Some(Mode::Text);
                    let in_value = ["k=#", "k=a#", "k=a{b}#"].contains(&shape);
                    if content_leaves_math && in_value && !value().events.is_empty() {
                        continue;
                    }
                    let before = format!(r"{math}\kv[{}", shape.trim_end_matches('#'));
                    let input = format!("{before}{{{inner}}}]{math}");
                    let [with, without] = languages.each_ref().map(|language| {
                        let result = run(language, &input).unwrap();
                        let group = result.tree.root().descendants().find(|n| {
                            n.span().start() == before.len()
                                && n.group_delimiters().is_some_and(|(open, _)| open == "{")
                        });
                        group.map(|group| (dump(group), states_below(group)))
                    });
                    // Under some deltas, or without a declaration, a brace is a character.
                    if let (Some(with), Some(without)) = (with, without) {
                        compared += 1;
                        assert_eq!(with, without, "{name} {bare} {input:?}");
                    }
                }
            }
        }
    }
    assert!(compared > 1000, "{compared}");
}

// --- hidden separators -----------------------------------------------------------------------------------

#[test]
fn specials_that_begin_with_a_separator() {
    let run = |parser: KeyVals, input: &str| {
        probe_in(vec![minilatex_package(), Arc::new(package(spec(parser)))], input)
    };
    let warning = |s: &str| format!("separator-read-as-specials @{s}");
    let dash = || separators('-', Some('='));
    assert_eq!(run(dash(), r"\kv[a-b]"), ("kv<~[(('a'))- (('b'))]>".into(), vec![]));
    assert_eq!(
        run(dash(), r"\kv[a--b]"),
        ("kv<~[(('a' --<> 'b'))]>".into(), vec![warning("--")])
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
        ('{', "kv<~[(('a') <'=' *'1' *{'b]'>)>", &["unclosed-group @{", "unclosed-group @["][..]),
        (']', "kv<~[(('a') <'=' *'1'>)]> 'b]'", &[]),
        ('[', "kv<~[(('a') <'=' *'1' *['b']>)>", &["unclosed-group @["]),
        ('\\', "kv<~[(('a') <'=' *'1' *b<>>)]>", &["missing-mandatory-argument @]"]),
        ('%', "kv<~[(('a') <'=' *'1' %>)>", &["unclosed-group @["]),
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
        "~[(' ' ('𝕏') <'é' *'𝕐' ' '>)→ (' ' ({'→é'}) <'é' ' ' {*'𝕏→'}> ' ')→ \
         (('ü'))]",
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
    expect(several(), "[a=1>>,b)]", "~[(('a') <'=' *'1>>'>), (('b)'))]", &[]);
    expect(several(), "<<a=|<x,>>>|,b]>>", "~<<(('a') <'=' |<*'x,>>'>|>), (('b]'))>>", &[]);
    expect(
        several(),
        "(a={)},b=x|<,)>|)",
        "~((('a') <'=' {*')'}>), (('b') <'=' *'x' *|<',)'>|>))",
        &[],
    );
    // The delimiters of the list also protect a value.
    let same = || list_with(Syntax::new(ValueGroup::Rules(vec![pair("[", "]")])));
    expect(
        same(),
        "[a=[x,y],b=u[,]v]",
        "~[(('a') <'=' [*'x,y']>), (('b') <'=' *'u' *[','] *'v'>)]",
        &[],
    );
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
        "kv<~[(('a') <'=' {*'x,]y'}>), (('{b') <'=' *'u' *{',]'} *'v'>)]> ' ' {'t'}"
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
        "~[(('raw') <'=' {*'a],b'}>), (('raw') <'=' ' ' *'u' *{'v,]'} *'w' ' '>), \
         (('raw') <'=' *'x'>)]",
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
