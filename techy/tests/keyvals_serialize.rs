//! The serialization of key-value arguments, over the public API only: a tree is parsed,
//! written, turned into JSON text, read in a fresh session over the same packages, and
//! compared; then altered data and other packages.

#![cfg(feature = "serde")]

use std::sync::Arc;

use serde_json::{json, Value};
use techy::core::constructs::{
    ArgumentParser, KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup, MarkerArgumentParser,
    TackOnFieldsArgumentParser,
};
use techy::core::node::{validate_tree, NodeKind, NodeRef};
use techy::core::specs::{ArgumentSpec, CallableSpec, Package, SpecsProvider, StandaloneArgumentsSpec};
use techy::core::token::{CommandOverrides, GroupRule, TokenRulesOverrides};
use techy::core::{Language, ParseResult, ParsingState, ParsingStateDelta, StdDescentGuardInit};
use techy::error::Recovery;
use techy::extract::{keyvals_argument, parsed_keyvals, KeyValsArgument};
use techy::latexlike::minidefs::{self, minilatex_package};
use techy::latexlike::serialize::{register, register_package_recipes};
use techy::latexlike::{
    argument_specs, source_recomposer, standalone_arguments_form, CallableType, EnvironmentSpec,
    GroupType, Latexlike, LatexlikeDriver, MacroSpec, SpecialsSpec,
};
use techy::recompose::TreeRecomposer;
use techy::serialize::{
    DeserializeError, KnownProviders, ParseResultSerialization, SerdeSession, Segment,
    StandardTableInterning, StandardTableReading, TableId,
};

type KeyVals = KeyValsArgumentParser<Latexlike>;
type Spec = Arc<ArgumentSpec<Latexlike>>;
type Pack = Arc<Package<Latexlike>>;
type Provider = Arc<dyn SpecsProvider<Latexlike>>;
type Lang = Language<Latexlike>;
type Parsed = Arc<ParseResult<Latexlike>>;

// --- fixtures ----------------------------------------------------------------------------

fn pair(open: &str, close: &str) -> Arc<GroupRule<Latexlike>> {
    Arc::new(GroupRule { group_type: GroupType::Content, open: open.into(), close: close.into() })
}

fn list() -> KeyVals {
    let syntax = KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")]));
    KeyVals::any_of([pair("[", "]")], syntax)
        .with_standalone_arguments_form(standalone_arguments_form())
}

fn braces() -> KeyVals {
    let syntax = KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")]));
    KeyVals::new(GroupType::Content, syntax)
        .with_standalone_arguments_form(standalone_arguments_form())
}

fn spec(parser: impl ArgumentParser<Latexlike> + 'static) -> Spec {
    Arc::new(ArgumentSpec::new_unnamed(parser))
}

fn star() -> Spec {
    spec(MarkerArgumentParser::new("*"))
}

fn code(code: &str) -> Spec {
    argument_specs(&[code]).unwrap().remove(0)
}

enum Def {
    Macro(&'static str, Vec<Spec>),
    Env(&'static str, Vec<Spec>),
    Specials(&'static str, Vec<Spec>),
}

fn package(definitions: Vec<Def>) -> Pack {
    Package::new_shared("kv", |package| {
        for definition in definitions {
            match definition {
                Def::Macro(name, args) => {
                    let p = package.provenance_for(CallableType::Macro, name).unwrap();
                    package.insert(CallableType::Macro, name, MacroSpec::new(args).with_provenance(p));
                }
                Def::Env(name, args) => {
                    let p = package.provenance_for(CallableType::Environment, name).unwrap();
                    let env = EnvironmentSpec::new(args).with_provenance(p);
                    package.insert(CallableType::Environment, name, env);
                }
                Def::Specials(name, args) => {
                    let p = package.provenance_for(CallableType::Specials, name).unwrap();
                    let specials = SpecialsSpec::new(args).with_provenance(p);
                    package.insert(CallableType::Specials, name, specials);
                }
            }
        }
    })
}

fn language(recovery: Recovery, pack: &Pack) -> Lang {
    let packages: Vec<Provider> = vec![minilatex_package(), Arc::clone(pack) as Provider];
    Language::new(
        LatexlikeDriver::new(recovery),
        ParsingState::lang_initial_with_packages(packages).unwrap(),
    )
    .with_descent_guard_init(StdDescentGuardInit::depth_limit(200))
}

fn session(language: &Lang) -> SerdeSession<Latexlike> {
    let mut session = SerdeSession::<Latexlike>::new();
    let mut known = KnownProviders::<Latexlike>::new();
    for provider in language.initial_state().scopes().providers() {
        known.insert(Arc::clone(provider));
    }
    register_package_recipes(&mut known);
    minidefs::register_package_recipes(&mut known);
    session.set_user_data(known);
    register(&mut session).unwrap();
    session
}

fn emit(writer: &mut SerdeSession<Latexlike>, result: &Parsed) -> String {
    let position = writer.serialize_parse_result(result).unwrap();
    serde_json::to_string(&writer.take_segment_with_main(position).unwrap()).unwrap()
}

fn absorb(reader: &mut SerdeSession<Latexlike>, json: &str) -> Result<Parsed, String> {
    absorb_unless_refused(reader, json).unwrap_or_else(Err)
}

/// As [`absorb`], with a refused segment as the outer error. The inner error is that of a
/// segment that the reader took, but whose main entry is no parse result.
fn absorb_unless_refused(
    reader: &mut SerdeSession<Latexlike>,
    json: &str,
) -> Result<Result<Parsed, String>, String> {
    let segment: Segment = serde_json::from_str(json).map_err(|e| format!("json: {e}"))?;
    let main = reader.push_segment(segment).map_err(|e| format!("{e:?}"))?;
    Ok(main_parse_result(reader, main))
}

fn main_parse_result(
    reader: &mut SerdeSession<Latexlike>,
    main: Option<(TableId, u32)>,
) -> Result<Parsed, String> {
    let (table, index) = main.ok_or("no main entry")?;
    let results = reader.standard_tables().unwrap().parse_results;
    if table != results.id() {
        return Err("another main entry".into());
    }
    reader.parse_result(results.position(index)).map_err(|e| format!("{e:?}"))
}

fn standalone<'t>(node: NodeRef<'t, Latexlike>) -> Option<&'t StandaloneArgumentsSpec<Latexlike>> {
    (&**node.spec()? as &dyn std::any::Any).downcast_ref()
}

/// Every node with all that a consumer can see of it, with the sharing of states and
/// callable specs (numbered in order of appearance).
fn fingerprint(root: NodeRef<'_, Latexlike>) -> Vec<String> {
    let order: std::collections::HashMap<_, usize> =
        root.descendants().enumerate().map(|(i, n)| (n.id(), i)).collect();
    let mut states: Vec<*const ()> = Vec::new();
    let mut specs: Vec<*const ()> = Vec::new();
    fn number(seen: &mut Vec<*const ()>, p: *const ()) -> usize {
        seen.iter().position(|q| *q == p).unwrap_or_else(|| {
            seen.push(p);
            seen.len() - 1
        })
    }
    root.descendants()
        .map(|n| {
            let state = number(&mut states, Arc::as_ptr(n.parsing_state()).cast());
            let callable = n.spec().map(|s| number(&mut specs, Arc::as_ptr(s).cast()));
            let kind = match n.kind() {
                NodeKind::Chars { .. } => format!("chars {:?}", n.chars()),
                NodeKind::Comment { .. } => format!("comment {}", n.summary()),
                NodeKind::Group(g) => format!("group {:?} {:?}", g.group_type, n.group_delimiters()),
                NodeKind::Callable(c) => {
                    // A span inside the syntax record is read back as owned text; the
                    // re-emission compares it.
                    let syntax = format!("{:?}", c.invocation_syntax);
                    let syntax = syntax.split('{').next().unwrap();
                    format!("callable {:?} {:?} {syntax}", c.callable_type, c.name)
                }
                NodeKind::List => "list".to_string(),
            };
            let args: Vec<_> = n.arguments().map_or(vec![], |args| {
                args.iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let ids = |s: Option<techy::core::node::NodeSlice<'_, Latexlike>>| {
                            s.map(|s| s.iter().map(|n| order[&n.id()]).collect::<Vec<_>>())
                        };
                        let content = ids(n.argument_content_nodes(i));
                        format!("{:?} {} {content:?}", Arc::as_ptr(&a.spec), a.is_provided())
                    })
                    .collect()
            });
            format!(
                "{:?} {kind} {:?} st{state} {:?} sp{callable:?} {args:?} parent {:?}",
                order[&n.id()],
                n.span().range(),
                n.parsing_state().mode(),
                n.parent().map(|p| order.get(&p.id()).copied()),
            )
        })
        .collect()
}

fn source_of(result: &ParseResult<Latexlike>) -> String {
    TreeRecomposer::new(&mut source_recomposer()).recompose(&result.tree, ()).unwrap()
}

/// What the reader of `techy::extract` returns for every list of the tree.
fn all_lists(root: NodeRef<'_, Latexlike>) -> Vec<String> {
    let order: std::collections::HashMap<_, usize> =
        root.descendants().enumerate().map(|(i, n)| (n.id(), i)).collect();
    let mut out = Vec::new();
    let mut describe = |l: techy::extract::ParsedKeyVals<'_, Latexlike>| {
        for e in l.iter() {
            let value = e.value().map(|v| {
                let ids = |s: Option<techy::core::node::NodeSlice<'_, Latexlike>>| {
                    s.map(|s| s.iter().map(|n| order[&n.id()]).collect::<Vec<_>>())
                };
                format!("{:?} {} {:?} {:?}", Arc::as_ptr(v.spec()), v.nodes().is_some(), ids(v.nodes()), ids(v.content()))
            });
            let key = e.key().map_err(|x| x.to_string());
            out.push(format!("{:?} {key:?} {value:?}", order[&e.node().id()]));
        }
        out.push(format!("len {}", l.len()));
    };
    for node in root.descendants() {
        if let Some(arguments) = node.arguments() {
            for i in 0..arguments.len() {
                if let Ok(Some(KeyValsArgument::List(l))) = keyvals_argument(node, i) {
                    describe(l);
                }
            }
        }
        if let Ok(l) = parsed_keyvals(node) {
            describe(l);
        }
    }
    out
}

fn assert_same(original: &ParseResult<Latexlike>, back: &ParseResult<Latexlike>, input: &str) {
    validate_tree(&back.tree).unwrap();
    let (a, b) = (fingerprint(original.tree.root()), fingerprint(back.tree.root()));
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(a, b, "{input:?}");
    }
    assert_eq!(a.len(), b.len(), "{input:?}");
    assert_eq!(source_of(back), input);
    assert_eq!(all_lists(original.tree.root()), all_lists(back.tree.root()), "{input:?}");
    assert_eq!(original.diagnostics.render_all(), back.diagnostics.render_all(), "{input:?}");
    assert_eq!(original.diagnostics.len(), back.diagnostics.len());
    for (a, b) in original.diagnostics.iter().zip(back.diagnostics.iter()) {
        assert_eq!(a.identifier(), b.identifier());
        assert_eq!(a.severity(), b.severity());
        assert_eq!(a.span().range(), b.span().range());
        assert_eq!(a.frames().len(), b.frames().len());
    }
    // The owner of a value read back is a live spec as well.
    for (a, b) in original.tree.root().descendants().zip(back.tree.root().descendants()) {
        if let Some(a) = standalone(a) {
            let b = standalone(b).expect("a standalone-arguments spec");
            assert!(Arc::ptr_eq(a.owner().unwrap(), b.owner().unwrap()), "{input:?}: the owner");
        }
    }
}

/// Returns the JSON text and the tree read back.
fn round_trip(language: &Lang, input: &str) -> (Parsed, String, Parsed) {
    let result = Arc::new(language.parse(input).unwrap_or_else(|e| panic!("{input:?}: {e}")));
    let text = emit(&mut session(language), &result);
    let back = absorb(&mut session(language), &text).unwrap_or_else(|e| panic!("{input:?}: {e}"));
    assert_same(&result, &back, input);
    // Writing what was read gives the same text.
    assert_eq!(emit(&mut session(language), &back), text, "{input:?}: written again");
    (result, text, back)
}

fn value_specs(root: NodeRef<'_, Latexlike>) -> Vec<Spec> {
    let mut out = Vec::new();
    for n in root.descendants() {
        if standalone(n).is_some() {
            out.push(Arc::clone(&n.arguments().unwrap().get(0).unwrap().spec));
        }
    }
    out
}

/// The entries of the specs table that hold a standalone-arguments spec.
fn standalone_entries(text: &str) -> Vec<Value> {
    let value: Value = serde_json::from_str(text).unwrap();
    let tables = value["tables"].as_array().unwrap();
    let specs = tables.iter().find(|t| t["name"] == "specs").unwrap();
    let entries = specs["entries"].as_array().unwrap().iter();
    entries.filter(|e| e["identifier"] == "core.standalone-arguments-spec").cloned().collect()
}

/// A package with everything: `\kv` (lists in lists), `\pl` (the plain form), `\two` and
/// `\shared` (one parser), an environment, a specials, a tack-on field.
fn rich() -> Pack {
    let c = list().with_key("d", star()).with_key("w", code("m"));
    let b = braces().with_key("c", spec(c)).with_unknown_key_value(code("m"));
    let a = list()
        .with_key("s", star())
        .with_key("b", spec(b))
        .with_key("v", code("v"))
        .with_key("", star());
    let shared: Arc<dyn ArgumentParser<Latexlike>> = Arc::new(list().optional().with_key("s", star()));
    let sh = || Arc::new(ArgumentSpec::new_unnamed(Arc::clone(&shared)));
    let plain = || spec(list().optional().with_plain_form(Some(GroupType::Content)).with_key("s", star()));
    package(vec![
        Def::Macro("kv", vec![spec(a)]),
        Def::Macro("pl", vec![plain()]),
        Def::Macro("two", vec![sh(), code("m"), sh()]),
        Def::Macro("shared", vec![sh()]),
        Def::Macro("br", vec![spec(braces())]),
        Def::Env("kve", vec![spec(list().with_key("s", star()))]),
        Def::Specials("!!", vec![spec(list().with_key("s", star()))]),
    ])
}

const INPUTS: &[&str] = &[
    r"\kv[]", r"\kv[a]", r"\kv[a=]", r"\kv[a= ]", r"\kv[a=x]", r"\kv[a={x, y}]", r"\kv[a={}]",
    r"\kv[a={x}y z,b={c=1}]", r"\kv[=x]", r"\kv[=]", r"\kv[=,=*]", r"\kv[s=]", r"\kv[s=*,s=x,s= ,s]",
    r"\kv[,,a,, ,b=1,]", "\\kv[ a = 1 %c,=\n , {k} = 2 , \\emph{x} = 3]", r"\kv[v=|x,]=y|,z]",
    r"\kv[b={c=[d=*,w={u},q=r,d]}]", r"\kv[b={c=[d=*],z=1,z={2}},b=x]", r"\kv[a=\kv[a=\kv[s=*]]]",
    r"\kv[\kv[a=3]=4]", "\\kv[a=x\n\ny]", r"\kv[é𝕏=𝕏,a=$x,y$]", r"\kv[a=\begin{kve}[s=*,z=1]i,j\end{kve}]",
    r"\pl[x]", r"\pl[{x}]", r"\pl[a=1]", r"\pl[a,b=1,s=*]", r"\pl", r"\pl[]", r"\pl[a=b=c]",
    r"\two[s=*,x=1]{m}[s=*,x=2]\shared[s=*,x=1]\two{m}", r"\br{a=1,b={2}}",
    r"\begin{kve}[s=*,a=1,b]x,y=z\end{kve}", r"!![s=*,b=2]", r"\emph{\kv[a=1]}\textbf{\pl[a=\br{q=2}]}",
    r"\emph\kv", r"\emph a", "",
];

// --- round trips ----------------------------------------------------------------------------

#[test]
fn every_shape_round_trips() {
    let pack = rich();
    for recovery in [Recovery::Tolerant, Recovery::Strict] {
        let language = language(recovery, &pack);
        for input in INPUTS {
            if language.parse(*input).is_err() {
                continue;
            }
            round_trip(&language, input);
        }
    }
    let language = language(Recovery::Tolerant, &pack);
    for input in [
        r"\kv[a=", r"\kv[a={x", r"\kv[b={c=[d=*", r"\kv[a=1}", r"\kv x", r"\kv[a=\nosuch[x=1],\end{q}]",
        r"\begin{kve}[a=1", r"\begin{kve}[a=1]", r"\kv[a=\", r"\two[s=*,x=", r"\kv[b=[c]", r"{\kv[a=1}",
    ] {
        let (result, ..) = round_trip(&language, input);
        assert!(!result.diagnostics.is_empty(), "{input:?}");
    }
}

#[test]
fn a_tack_on_field_and_an_unwrapped_owner() {
    // A field spec stamped by the package that also defines it as a macro.
    let fields = package(vec![Def::Macro("lab", vec![spec(list().with_key("s", star()))])]);
    let lab = Arc::clone(fields.get(CallableType::Macro, "lab").unwrap());
    let outer = Package::<Latexlike>::new_shared("outer", |p| {
        let provenance = p.provenance_for(CallableType::Macro, "sec").unwrap();
        let tack = TackOnFieldsArgumentParser::new(CallableType::Macro).with_repeatable_field("lab", lab);
        let sec = MacroSpec::new(vec![spec(list()), spec(tack)]).with_provenance(provenance);
        p.insert(CallableType::Macro, "sec", sec);
    });
    let packages: Vec<Provider> = vec![minilatex_package(), fields, outer];
    let language: Lang = Language::new(
        LatexlikeDriver::new(Recovery::Strict),
        ParsingState::lang_initial_with_packages(packages).unwrap(),
    );
    round_trip(&language, r"\sec[a=1]\lab[s=*,b=2]\lab[c]\lab[c=3]");
}

#[test]
fn a_tree_without_lists_holds_no_entry_of_the_new_form() {
    let language = language(Recovery::Tolerant, &rich());
    for input in ["", "x", r"\emph{a} {b $c$", r"\pl[x]\pl\shared", r"\begin{kve}[s]a\end{kve}"] {
        let (_, text, _) = round_trip(&language, input);
        assert!(!text.contains("standalone"), "{text}");
    }
    // A list of bare keys has no value either.
    let (_, text, _) = round_trip(&language, r"\kv[a,b,,c]");
    assert!(standalone_entries(&text).is_empty());
}

#[test]
fn several_trees_in_one_session() {
    let language = language(Recovery::Tolerant, &rich());
    let parsed: Vec<Parsed> = INPUTS.iter().map(|i| Arc::new(language.parse(*i).unwrap())).collect();
    let mut writer = session(&language);
    let texts: Vec<String> = parsed.iter().map(|p| emit(&mut writer, p)).collect();
    let mut reader = session(&language);
    let back: Vec<Parsed> = texts.iter().map(|t| absorb(&mut reader, t).unwrap()).collect();
    for ((a, b), input) in parsed.iter().zip(&back).zip(INPUTS) {
        assert_same(a, b, input);
    }
    // The reader continues the stream, and a third session reads all of it.
    let more = Arc::new(language.parse(r"\kv[a=1,b={c=[d=*]}]").unwrap());
    let appended = emit(&mut reader, &more);
    let mut third = session(&language);
    for text in &texts {
        absorb(&mut third, text).unwrap();
    }
    assert_same(&more, &absorb(&mut third, &appended).unwrap(), r"\kv[a=1,b={c=[d=*]}]");
    // The same trees in one segment.
    let mut writer = session(&language);
    let mut positions = Vec::new();
    for p in &parsed {
        positions.push(writer.serialize_parse_result(p).unwrap());
    }
    let last = *positions.last().unwrap();
    let text = serde_json::to_string(&writer.take_segment_with_main(last).unwrap()).unwrap();
    let mut reader = session(&language);
    absorb(&mut reader, &text).unwrap();
    let table = reader.standard_tables().unwrap().parse_results;
    for (i, (a, input)) in parsed.iter().zip(INPUTS).enumerate() {
        assert_same(a, &reader.parse_result(table.position(i as u32)).unwrap(), input);
    }
}

#[test]
fn the_specs_are_those_of_the_parsers_table() {
    let (s, d, w, u) = (star(), star(), code("m"), Arc::new(ArgumentSpec::new_unnamed(list().value_parser())));
    let inner = list().with_key("d", Arc::clone(&d)).with_unknown_key_value(Arc::clone(&w));
    let b = spec(inner);
    let outer = list()
        .with_key("s", Arc::clone(&s))
        .with_key("b", Arc::clone(&b))
        .with_key("b2", Arc::clone(&b))
        .with_unknown_key_value(Arc::clone(&u));
    let pack = package(vec![Def::Macro("kv", vec![spec(outer)])]);
    let language = language(Recovery::Strict, &pack);
    let (_, text, back) = round_trip(&language, r"\kv[s=*,b=[d=*,q={1}],z=2,b2=[d=*]]");
    let found = value_specs(back.tree.root());
    let expected = [&s, &b, &d, &w, &u, &b, &d];
    assert_eq!(found.len(), expected.len());
    for (i, (found, expected)) in found.iter().zip(expected).enumerate() {
        assert!(Arc::ptr_eq(found, expected), "the value spec at place {i}");
    }
    for e in standalone_entries(&text) {
        assert_eq!(e["data"]["arguments"].as_array().unwrap().len(), 1, "{e}");
    }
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
fn random_lists_round_trip() {
    const SOUP: &[&str] = &[
        "a", "s", "b", "c", "d", "é", "v", ",", ",", "=", "=", "=", "*", " ", "\n", "\n\n", "{", "}", "[", "]",
        "%c\n", "\\", r"\kv[", r"\two[", r"\br{", r"\pl[", "$", r"\begin{kve}[", r"\end{kve}", "--", r"\nosuch",
        "b={c=[d=", "!![", r"\emph",
    ];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let language = language(Recovery::Tolerant, &rich());
    for _ in 0..500 {
        let n = rng.below(16);
        let soup: String = (0..n).map(|_| SOUP[rng.below(SOUP.len())]).collect();
        let open = [r"\kv[", r"\kv[b={", r"\two[", r"\br{", ""][rng.below(5)];
        round_trip(&language, &format!("{open}{soup}"));
    }
}

/// The states of the nodes are written, those under a content delta and those without it.
#[test]
fn lists_with_a_content_delta_round_trip() {
    let commands_off = ParsingStateDelta::new().rules(TokenRulesOverrides {
        commands: CommandOverrides::disable(),
        ..TokenRulesOverrides::default()
    });
    let inherits = list().with_content_state_delta(commands_off.clone());
    let reverts = list()
        .with_content_state_delta(commands_off)
        .without_content_state_delta_in_nested_groups();
    let pack = package(vec![
        Def::Macro("kv", vec![spec(inherits)]),
        Def::Macro("kw", vec![spec(reverts)]),
    ]);
    let language = language(Recovery::Tolerant, &pack);
    for list in [
        r"[\x{\emph{a}},k=\x{\emph{a}},l={\emph{a}}]",
        r"[k={a}\x{\emph{a}}]",
        r"[k={\emph a",
    ] {
        for name in ["kv", "kw"] {
            let (result, _, back) = round_trip(&language, &format!(r"\{name}{list}"));
            let commands = |result: &Parsed| -> Vec<bool> {
                let nodes = result.tree.root().descendants();
                nodes.map(|n| n.parsing_state().rules().commands_enabled()).collect()
            };
            assert_eq!(commands(&result), commands(&back), "{name} {list}");
        }
    }
}

// --- altered data -----------------------------------------------------------------

const VICTIM: &str = r"\kv[s=*, b={c=[d=*,q=r]}, y]\begin{kve}[s=*]\end{kve}\kv[a={b} c";

/// Paths to every value below `value`.
fn paths(value: &Value, at: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    out.push(at.clone());
    let children: Vec<(String, &Value)> = match value {
        Value::Array(v) => v.iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect(),
        Value::Object(m) => m.iter().map(|(k, v)| (k.replace('~', "~0").replace('/', "~1"), v)).collect(),
        _ => vec![],
    };
    for (key, child) in children {
        at.push(key);
        paths(child, at, out);
        at.pop();
    }
}

fn pointer(path: &[String]) -> String {
    path.iter().map(|p| format!("/{p}")).collect()
}

/// Reads `text` in a fresh session and uses whatever comes out.
/// After it refuses the segment, the session still reads `good`.
fn read_mutant(language: &Lang, text: &str, good: &str) -> Result<(), String> {
    let mut reader = session(language);
    let outcome = absorb_unless_refused(&mut reader, text);
    let refused = outcome.is_err();
    let outcome = outcome.unwrap_or_else(Err);
    if let Ok(back) = &outcome {
        validate_tree(&back.tree).unwrap_or_else(|e| panic!("an invalid tree is accepted: {e:?}\n{text}"));
        let _ = fingerprint(back.tree.root());
        let _ = all_lists(back.tree.root());
        let _ = TreeRecomposer::new(&mut source_recomposer()).recompose(&back.tree, ());
        let _ = session(language).serialize_parse_result(back);
    } else if refused {
        absorb(&mut reader, good).unwrap();
    }
    outcome.map(|_| ())
}

#[test]
fn mutated_standalone_entries_are_read_or_refused() {
    let language = language(Recovery::Tolerant, &rich());
    let result = Arc::new(language.parse(r"\kv[s=*, b={c=[q=r]}]").unwrap());
    let text = emit(&mut session(&language), &result);
    read_mutant(&language, &text, &text).unwrap();
    let base: Value = serde_json::from_str(&text).unwrap();
    let at = base["tables"].as_array().unwrap().iter().position(|t| t["name"] == "specs").unwrap();
    let table_id = base["tables"][at]["table"].clone();
    let entries = base["tables"][at]["entries"].as_array().unwrap();
    let replacements = |id: &Value, n: usize| {
        let mut v = vec![
            Value::Null, json!(true), json!(0), json!(1), json!(2), json!(-1), json!(i64::MAX), json!(1.5), json!(""),
            json!("unknown"), json!("s"), json!([]), json!({}), json!([0]), json!({"key": "s"}), json!({"key": "b"}),
            json!({"key": "nope"}), json!({"unknown": null}), json!({"argument": 0, "nested": 0}),
            json!({"argument": 0, "nested": {"slot": {"key": "b"}, "nested": {"key": "c"}}}),
            json!({"slot": {"key": "b"}, "nested": "unknown"}), json!({"$index": [0, 0]}), json!({"$index": [99, 0]}),
            json!({"$index": [id, 4294967295u32]}), json!({"$index": 0}), json!({"$bytes": "AA=="}),
        ];
        v.extend((0..n + 2).map(|i| json!({"$index": [id, i]})));
        v
    };
    let (mut ok, mut refused) = (0, 0);
    let mut check = |mutant: &Value| match read_mutant(&language, &mutant.to_string(), &text) {
        Ok(()) => ok += 1,
        Err(_) => refused += 1,
    };
    for (i, entry) in entries.iter().enumerate() {
        if entry["identifier"] != "core.standalone-arguments-spec" {
            continue;
        }
        let mut all = Vec::new();
        paths(entry, &mut Vec::new(), &mut all);
        for path in all {
            let full = format!("/tables/{at}/entries/{i}{}", pointer(&path));
            for replacement in replacements(&table_id, entries.len()) {
                let mut mutant = base.clone();
                *mutant.pointer_mut(&full).unwrap() = replacement;
                check(&mutant);
            }
            // Drop, add, and duplicate a field or an item; rename a field.
            let mut mutant = base.clone();
            match mutant.pointer_mut(&full).unwrap() {
                Value::Object(m) => {
                    for key in m.keys().cloned().collect::<Vec<_>>() {
                        for rename in [None, Some("other"), Some("nested"), Some("slot"), Some("key"), Some("argument")] {
                            let mut mutant = base.clone();
                            let Value::Object(m) = mutant.pointer_mut(&full).unwrap() else { unreachable!() };
                            let old = m.remove(&key).unwrap();
                            if let Some(name) = rename {
                                m.insert(name.into(), old);
                            }
                            check(&mutant);
                        }
                    }
                    m.insert("extra".into(), Value::Null);
                    check(&mutant);
                }
                Value::Array(v) => {
                    let first = v[0].clone();
                    v.push(first);
                    check(&mutant);
                    let mut mutant = base.clone();
                    mutant.pointer_mut(&full).unwrap().as_array_mut().unwrap().pop();
                    check(&mutant);
                }
                _ => {}
            }
        }
        // Swap with every other entry, and drop the entry.
        for j in 0..entries.len() {
            let mut mutant = base.clone();
            mutant["tables"][at]["entries"].as_array_mut().unwrap().swap(i, j);
            check(&mutant);
        }
        let mut mutant = base.clone();
        mutant["tables"][at]["entries"].as_array_mut().unwrap().remove(i);
        check(&mutant);
    }
    assert!(ok > 20 && refused > 1000, "read {ok}, refused {refused}");
}

#[test]
fn mutations_anywhere_are_read_or_refused() {
    let language = language(Recovery::Tolerant, &rich());
    let result = Arc::new(language.parse(VICTIM).unwrap());
    let text = emit(&mut session(&language), &result);
    let base: Value = serde_json::from_str(&text).unwrap();
    let mut all = Vec::new();
    paths(&base, &mut Vec::new(), &mut all);
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    let mut ok = 0;
    for _ in 0..600 {
        let mut mutant = base.clone();
        for _ in 0..=rng.below(2) {
            let (a, b) = (&all[rng.below(all.len())], &all[rng.below(all.len())]);
            let other = base.pointer(&pointer(b)).unwrap().clone();
            let Some(target) = mutant.pointer_mut(&pointer(a)) else { continue };
            match rng.below(4) {
                0 => *target = other,
                1 => *target = json!(rng.below(12)),
                2 => match target {
                    Value::Array(v) if !v.is_empty() => {
                        let i = rng.below(v.len());
                        v.remove(i);
                    }
                    Value::Object(m) if !m.is_empty() => {
                        let key = m.keys().nth(rng.below(m.len())).unwrap().clone();
                        m.remove(&key);
                    }
                    other => *other = Value::Null,
                },
                _ => match target {
                    Value::Array(v) if v.len() > 1 => {
                        let (i, j) = (rng.below(v.len()), rng.below(v.len()));
                        v.swap(i, j);
                    }
                    Value::Number(n) => *target = json!(n.as_i64().unwrap_or(0) + 1),
                    _ => {}
                },
            }
        }
        ok += usize::from(read_mutant(&language, &mutant.to_string(), &text).is_ok());
    }
    assert!(ok > 0, "every change is refused");
}

/// A valid segment whose first standalone entry is replaced by `entries`.
fn with_entries(entries: Vec<Value>) -> (Lang, String) {
    let pack = rich();
    let language = language(Recovery::Tolerant, &pack);
    let kv: Arc<dyn CallableSpec<Latexlike>> = Arc::clone(pack.get(CallableType::Macro, "kv").unwrap());
    let mut writer = session(&language);
    writer.intern_spec(&kv).unwrap();
    let mut value: Value = serde_json::to_value(writer.take_segment()).unwrap();
    let tables = value["tables"].as_array_mut().unwrap();
    let specs = tables.iter_mut().find(|t| t["name"] == "specs").unwrap();
    specs["entries"].as_array_mut().unwrap().extend(entries);
    (language, value.to_string())
}

fn specs_id() -> Value {
    let language = language(Recovery::Tolerant, &rich());
    let id = session(&language).standard_tables().unwrap().specs.id();
    json!(id.ordinal())
}

fn owned_by(owner: usize, arguments: Value) -> Value {
    json!({"identifier": "core.standalone-arguments-spec",
           "data": {"owner": {"$index": [specs_id(), owner]}, "arguments": arguments}})
}

fn push(language: &Lang, text: &str) -> Result<SerdeSession<Latexlike>, DeserializeError> {
    let segment: Segment = serde_json::from_str(text).unwrap();
    let mut reader = session(language);
    reader.push_segment(segment).map(|_| reader)
}

/// Entries that own one another, the owner always later in the table.
#[test]
fn reading_a_long_chain_of_later_owners_is_refused() {
    let n = 50_000;
    let id = specs_id();
    let entries = (1..=n)
        .map(|i| {
            let owner = if i == n { 0 } else { i + 1 };
            json!({"identifier": "core.standalone-arguments-spec",
                   "data": {"owner": {"$index": [id, owner]}, "arguments": [0]}})
        })
        .collect();
    let (language, text) = with_entries(entries);
    let Err(error) = push(&language, &text) else { panic!("the chain should be refused") };
    assert!(format!("{error:?}").contains("DescentLimitExceeded"));
    assert!(error.to_string().len() < 100_000);
}

/// An owner that is itself a standalone-arguments spec answers for its own argument specs.
#[test]
fn an_owner_of_the_same_type_resolves() {
    let entries = vec![
        owned_by(0, json!([0, {"argument": 0, "nested": {"key": "b"}}])),
        owned_by(1, json!([1, {"argument": 1, "nested": {"key": "c"}}])),
    ];
    let (language, text) = with_entries(entries);
    let mut reader = push(&language, &text).unwrap();
    let specs = reader.standard_tables().unwrap().specs;
    let (first, second) = (reader.spec(specs.position(1)).unwrap(), reader.spec(specs.position(2)).unwrap());
    assert!(Arc::ptr_eq(&first.arguments()[1], &second.arguments()[0]));
}

// --- other packages on the reading side ----------------------------------------------------------

#[test]
fn other_packages_resolve_by_name_or_are_refused() {
    let make = |keys: &[&str], unknown: Spec| {
        let mut parser = list().with_unknown_key_value(unknown);
        for key in keys {
            parser = parser.with_key(*key, star());
        }
        package(vec![Def::Macro("kv", vec![spec(parser)])])
    };
    let default = || Arc::new(ArgumentSpec::new_unnamed(list().value_parser()));
    let writing = language(Recovery::Strict, &make(&["a", "b"], default()));
    let input = r"\kv[a=*,b=*,z=1,q]";
    let result = Arc::new(writing.parse(input).unwrap());
    let text = emit(&mut session(&writing), &result);

    // The same names, other instances: every spec is the one of the reading program.
    let unknown = default();
    let reading = language(Recovery::Strict, &make(&["b", "a", "c"], Arc::clone(&unknown)));
    let back = absorb(&mut session(&reading), &text).unwrap();
    assert_eq!(source_of(&back), input);
    let live = value_specs(reading.parse(input).unwrap().tree.root());
    let found = value_specs(back.tree.root());
    assert_eq!(live.len(), 3);
    assert!(live.iter().zip(&found).all(|(a, b)| Arc::ptr_eq(a, b)));
    assert!(found.iter().any(|s| Arc::ptr_eq(s, &unknown)));

    // A key removed, the command without arguments, with another argument, or gone.
    for (pack, expected) in [
        (make(&["a"], default()), "UnresolvedArgumentSpec"),
        (package(vec![Def::Macro("kv", vec![])]), "Argument"),
        (package(vec![Def::Macro("kv", vec![code("m")])]), "UnresolvedArgumentSpec"),
        (package(vec![Def::Macro("kv", vec![star(), spec(list())])]), "UnresolvedArgumentSpec"),
        (package(vec![Def::Macro("other", vec![])]), "MissingDefinition"),
        (package(vec![Def::Env("kv", vec![spec(list())])]), "MissingDefinition"),
    ] {
        let reading = language(Recovery::Strict, &pack);
        let error = absorb(&mut session(&reading), &text).map(|_| ()).expect_err("refused");
        assert!(error.contains(expected), "{expected}: {error}");
    }

    // The writing package gets a new spec under the key that the unknown spec served: the
    // reference still names the unknown slot.
    let unknown = default();
    let reading = language(Recovery::Strict, &make(&["a", "b", "z"], Arc::clone(&unknown)));
    let back = absorb(&mut session(&reading), &text).unwrap();
    assert!(value_specs(back.tree.root()).iter().any(|s| Arc::ptr_eq(s, &unknown)));
}

/// A definition replaced in the same scope stack after the parse: a later package that
/// defines the same command does not capture the reference.
#[test]
fn a_shadowing_package_does_not_capture_the_reference() {
    let language_of = |shadow: bool| {
        let pack = rich();
        let other = Package::<Latexlike>::new_shared("shadow", |p| {
            let provenance = p.provenance_for(CallableType::Macro, "kv").unwrap();
            p.insert(CallableType::Macro, "kv", MacroSpec::new(vec![]).with_provenance(provenance));
        });
        let mut packages: Vec<Provider> = vec![minilatex_package(), pack];
        if shadow {
            packages.push(other);
        }
        let language: Lang = Language::new(
            LatexlikeDriver::new(Recovery::Strict),
            ParsingState::lang_initial_with_packages(packages).unwrap(),
        );
        language
    };
    let writing = language_of(false);
    let result = Arc::new(writing.parse(r"\kv[a=1,b={c=[d=*]}]").unwrap());
    let text = emit(&mut session(&writing), &result);
    let back = absorb(&mut session(&language_of(true)), &text).unwrap();
    assert_eq!(value_specs(back.tree.root()).len(), 4);
}

/// A failed write leaves the session usable, and what it writes then reads back.
#[test]
fn a_failed_write_leaves_the_session_usable() {
    let pack = rich();
    let good = language(Recovery::Strict, &pack);
    let mut unstamped: Package<Latexlike> = Package::new("plain");
    unstamped.insert(CallableType::Macro, "un", MacroSpec::new(vec![spec(list())]));
    let packages: Vec<Provider> = vec![minilatex_package(), pack, Arc::new(unstamped)];
    let bad: Lang = Language::new(
        LatexlikeDriver::new(Recovery::Strict),
        ParsingState::lang_initial_with_packages(packages).unwrap(),
    );
    let mut writer = session(&bad);
    let result = Arc::new(bad.parse(r"\kv[a=1]\un[a=1]").unwrap());
    let error = writer.serialize_parse_result(&result).unwrap_err();
    assert!(format!("{error:?}").contains("MissingProvenance"), "{error:?}");
    let input = r"\kv[a=1,b={c=[d=*]}]";
    let result = Arc::new(good.parse(input).unwrap());
    let text = emit(&mut writer, &result);
    assert_same(&result, &absorb(&mut session(&bad), &text).unwrap(), input);
}

/// A wide table of keys, some of them with lists of their own, and many values.
#[test]
fn many_keys_and_many_values() {
    let mut inner = list();
    for i in 0..300 {
        inner = inner.with_key(format!("k{i}"), star());
    }
    let shared = spec(inner);
    let mut outer = list();
    for i in 0..100 {
        outer = outer.with_key(format!("o{i}"), spec(list()));
    }
    let outer = outer.with_key("z", shared);
    let pack = package(vec![Def::Macro("kv", vec![spec(outer)])]);
    let language = language(Recovery::Strict, &pack);
    let entries: Vec<String> = (0..300).map(|i| format!("k{i}=*")).collect();
    let input = format!(r"\kv[z=[{0}],z=[{0}]]", entries.join(","));
    let result = Arc::new(language.parse(&input).unwrap());
    let text = emit(&mut session(&language), &result);
    let back = absorb(&mut session(&language), &text).unwrap();
    assert_eq!(source_of(&back), input);
}

/// A live chain of owners: the descent guard bounds the write.
#[test]
fn writing_a_long_chain_of_owners_is_refused() {
    let pack = rich();
    let language = language(Recovery::Strict, &pack);
    let kv: Arc<dyn CallableSpec<Latexlike>> = Arc::clone(pack.get(CallableType::Macro, "kv").unwrap());
    let argument = Arc::clone(&kv.arguments()[0]);
    let mut chain = vec![kv];
    for _ in 0..50_000 {
        let owner = Arc::clone(chain.last().unwrap());
        chain.push(Arc::new(StandaloneArgumentsSpec::new(Some(owner), [Arc::clone(&argument)])));
    }
    let last = chain.pop().unwrap();
    let error = session(&language).intern_spec(&last).unwrap_err();
    assert!(format!("{error:?}").contains("DescentLimitExceeded"));
    // The whole chain is released from its last spec.
    drop(chain);
    drop(last);
}
