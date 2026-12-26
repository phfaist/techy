//! Tests of the key-value list parser ([`KeyValsArgumentParser`]).
//!
//! Most of them parse with the latexlike preset, through [`check`]: every tree is held to
//! the span-tiling law and to the preset's own checks, and is re-emitted byte for byte.
//! A tree is compared as one line of text, see [`dump`].

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::engine::{Language, ParseDriver, ParseResult, ParserSession, StdDescentGuardInit};
use crate::error::{Diagnostic, HookFailed, ParseError, Recovery, Severity};
use crate::latexlike::{
    check_latexlike_tree_invariants, source_recomposer,
    standalone_arguments_form, CallableType, GroupType, Latexlike, LatexlikeDriver, MacroSpec,
    Mode, ParagraphBreakStyle, SpecialsSpec,
};
use crate::node::{BuildId, ContentNodes, NodeKind, NodeRef};
use crate::recompose::TreeRecomposer;
use crate::scopes::{Package, ScopeOp};
use crate::serialize::SerializableObject;
use crate::source::{Source, SourceSpan, Span, TextContent};
use crate::spec::{
    ArgumentParser, ArgumentSpec, CallableSpec, ParsedArgumentNodes, StandaloneArgumentsSpec,
};
use crate::state::{
    CommandOverrides, CommentOverrides, GroupOverrides, Lang, ParagraphOverrides, ParsingState,
    ParsingStateDelta, SpecialsOverrides, TokenRulesOverrides, WhitespaceOverrides,
};
use crate::token::{GroupRule, StdTokenReader, TokenEdge};

use super::argument_parsers::stage;
use super::{
    ChildStateSpec, ConstructParser, ConstructParserResult, GroupArgumentParser, ImplementationError, ImplementationErrorKind, KeyNotPlainCharacters,
    Invocation, KeyValsArgumentParser, KeyValsSyntax, KeyValsValueArgumentParser,
    KeyValsValueGroup, MarkerArgumentParser,
    MissingMandatoryArgument, NodesOutcome, NodesParser, OptionalGroupArgumentParser,
    ParseContext, ScopeOpFailed, SeparatorReadAsSpecials, StandaloneArgumentsForm, StopCause,
    StopSpec,
    UnclosedGroup, UnclosedGroupFound,
    UnexpectedContentAfterValue, VerbatimArgumentParser,
};

type KeyVals = KeyValsArgumentParser<Latexlike>;
type Syntax = KeyValsSyntax<Latexlike>;
type ValueGroup = KeyValsValueGroup<Latexlike>;
type Delta = ParsingStateDelta<Latexlike>;

// --- the harness ------------------------------------------------------------------------

fn pair(open: &str, close: &str) -> Arc<GroupRule<Latexlike>> {
    Arc::new(GroupRule {
        group_type: GroupType::Content,
        open: open.into(),
        close: close.into(),
    })
}

/// The two settings of the brace pair of the default value: the class of the state, and a
/// pair of the parser's own.
fn value_groups() -> [ValueGroup; 2] {
    [ValueGroup::Class(GroupType::Content), ValueGroup::Rules(vec![pair("{", "}")])]
}

fn syntax() -> Syntax {
    Syntax::new(ValueGroup::Rules(vec![pair("{", "}")]))
}

/// `[…]`, mandatory, with the specials form.
fn list_with(syntax: Syntax) -> KeyVals {
    KeyVals::any_of([pair("[", "]")], syntax)
        .with_standalone_arguments_form(standalone_arguments_form())
}

fn list() -> KeyVals {
    list_with(syntax())
}

fn spec(parser: impl ArgumentParser<Latexlike> + 'static) -> Arc<ArgumentSpec<Latexlike>> {
    Arc::new(ArgumentSpec::new_unnamed(parser))
}

/// The definitions of every test: `\kv` takes the argument under test, `\b` a mandatory
/// argument, `\o` an optional one, and `\n` none.
fn package(argument: Arc<ArgumentSpec<Latexlike>>) -> Package<Latexlike> {
    let mut package = Package::new("test");
    package.insert(CallableType::Macro, "kv", Arc::new(MacroSpec::new(vec![argument])));
    package.define_macro("b", ["m"]).unwrap();
    package.define_macro("o", ["o"]).unwrap();
    package.define_macro("n", [""; 0]).unwrap();
    package.define_environment("env", [""; 0]).unwrap();
    package
}

fn language(recovery: Recovery, package: Package<Latexlike>) -> Language<Latexlike> {
    Language::new(
        LatexlikeDriver::new(recovery),
        ParsingState::lang_initial_with_packages([package]).expect("seed state"),
    )
}

/// Parses `input` and runs both checks that every tree here must pass.
fn try_parse(
    language: &Language<Latexlike>,
    input: &str,
) -> Result<ParseResult<Latexlike>, ParseError> {
    let result = language.parse(input)?;
    check_latexlike_tree_invariants(&result.tree);
    let text: String = TreeRecomposer::new(&mut source_recomposer())
        .recompose(&result.tree, ())
        .unwrap();
    assert_eq!(text, input, "the source is re-emitted byte for byte");
    Ok(result)
}

/// The error of a parse that must abort (a finished parse has no `Debug`).
fn expect_error(result: Result<ParseResult<Latexlike>, ParseError>) -> ParseError {
    match result {
        Ok(_) => panic!("the parse should abort"),
        Err(error) => error,
    }
}

/// Parses `\kv` + `input` under both recovery policies, expects no diagnostic, and compares
/// the arguments' tree.
fn check(parser: impl Fn() -> KeyVals, input: &str, expected: &str) -> ParseResult<Latexlike> {
    let input = format!(r"\kv{input}");
    let parse = |recovery| {
        let result = try_parse(&language(recovery, package(spec(parser()))), &input).unwrap();
        assert!(result.diagnostics.is_empty(), "{input}: {:?}", result.diagnostics);
        assert_eq!(dump_children(result.tree.root().child(0).unwrap()), expected, "{input}");
        result
    };
    parse(Recovery::Strict);
    parse(Recovery::Tolerant)
}

/// Parses `\kv` + `input`, expects a strict parse to abort at the first of the diagnostics
/// that a tolerant parse records, and compares the tree of the tolerant parse.
fn check_errors(
    parser: impl Fn() -> KeyVals,
    input: &str,
    expected: &str,
) -> ParseResult<Latexlike> {
    let input = format!(r"\kv{input}");
    let result =
        try_parse(&language(Recovery::Tolerant, package(spec(parser()))), &input).unwrap();
    assert_eq!(dump_children(result.tree.root().child(0).unwrap()), expected, "{input}");
    let first = result.diagnostics.iter().find(|d| d.severity() == Severity::Error).unwrap();
    let error =
        expect_error(try_parse(&language(Recovery::Strict, package(spec(parser()))), &input));
    assert_eq!(error.identifier(), first.identifier());
    assert_eq!(error.span().range(), first.span().range());
    result
}

fn dump_children(node: NodeRef<'_, Latexlike>) -> String {
    node.children().iter().map(dump).collect::<Vec<_>>().join(" ")
}

/// A node as text: characters as `'text'`, a comment as `%`, and a group as its children
/// between its delimiters, `{…}`. A group without a class stands in `(…)` if its opening
/// delimiter is empty: a key is `(…)`, and an entry that `,` ends is `(…),`. With an opening
/// delimiter it has a `~` in front: a list is `~[…]`. A callable is its name and its children
/// in `<…>`, so a value, whose name is empty, is `<…>`. In a value, `*` marks the nodes that
/// are its content, and `<…>∅` is a value with empty content.
fn dump(node: NodeRef<'_, Latexlike>) -> String {
    match node.kind() {
        NodeKind::Chars { .. } => format!("'{}'", node.chars().unwrap()),
        NodeKind::Comment { .. } => String::from("%"),
        NodeKind::Group(_) => delimited(node, &dump_children(node)),
        NodeKind::Callable(data) if data.name.is_empty() => {
            let arguments = node.arguments().unwrap();
            assert_eq!(arguments.len(), 1);
            let argument = arguments.get(0).unwrap();
            let spec = standalone_spec(node);
            assert!(Arc::ptr_eq(&spec.arguments()[0], &argument.spec));
            assert!(argument.is_provided() && argument.ext.is_some());
            let content: Vec<_> = node
                .argument_content_nodes(0)
                .unwrap()
                .iter()
                .map(|content| content.id())
                .collect();
            let mark = |child: NodeRef<'_, Latexlike>| {
                match content.contains(&child.id()) {
                    true => format!("*{}", dump(child)),
                    false if child
                        .children()
                        .iter()
                        .any(|inner| content.contains(&inner.id())) =>
                    {
                        let inner: Vec<_> =
                            child.children().iter().map(|n| format!("*{}", dump(n))).collect();
                        delimited(child, &inner.join(" "))
                    }
                    false => dump(child),
                }
            };
            let children: Vec<_> = node.children().iter().map(mark).collect();
            let empty = if content.is_empty() { "∅" } else { "" };
            format!("<{}>{empty}", children.join(" "))
        }
        NodeKind::Callable(data) => format!("{}<{}>", data.name, dump_children(node)),
        NodeKind::List => format!("List({})", dump_children(node)),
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

fn standalone_spec<'t>(
    node: NodeRef<'t, Latexlike>,
) -> &'t StandaloneArgumentsSpec<Latexlike> {
    let spec: &dyn core::any::Any = &**node.spec().unwrap();
    spec.downcast_ref().expect("a standalone-arguments spec")
}

/// The list node of the `\kv` that begins the input. Its children are the content of the
/// argument.
fn list_node(result: &ParseResult<Latexlike>) -> NodeRef<'_, Latexlike> {
    let kv = result.tree.root().child(0).unwrap();
    let list = kv.argument_nodes(0).unwrap().iter().next_back().unwrap();
    let region = kv.arguments().unwrap().get(0).unwrap().region.as_ref().unwrap();
    assert_eq!(region.content_parent(), list.id());
    assert_eq!(kv.argument_content_nodes(0).unwrap().len(), list.children().len());
    list
}

/// The value nodes of a list, in order.
fn values(list: NodeRef<'_, Latexlike>) -> Vec<NodeRef<'_, Latexlike>> {
    let is_value = |node: &NodeRef<'_, Latexlike>| {
        matches!(node.kind(), NodeKind::Callable(data) if data.name.is_empty())
    };
    list.children()
        .iter()
        .flat_map(|entry| entry.children().iter().filter(is_value).collect::<Vec<_>>())
        .collect()
}

fn only_diagnostic(result: &ParseResult<Latexlike>) -> &Diagnostic {
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    result.diagnostics.iter().next().unwrap()
}

/// The text that a diagnostic points at.
fn at(diagnostic: &Diagnostic) -> &str {
    diagnostic.span().content()
}

/// The titles of a diagnostic's traceback, outermost first.
fn titles(diagnostic: &Diagnostic) -> Vec<&str> {
    diagnostic.frames().iter().rev().map(|frame| frame.title()).collect()
}

// --- the two forms -----------------------------------------------------------------------

fn plain() -> KeyVals {
    list().with_plain_form(Some(GroupType::Content))
}

#[test]
fn an_argument_without_a_top_level_separator_is_a_plain_value() {
    for (input, tree, content) in [
        ("[My tag]", "['My tag']", "'My tag'"),
        ("[{one,two}]", "[{'one,two'}]", "'one,two'"),
        ("[]", "[]", ""),
        // Nothing is trimmed, and only a lone group is looked through.
        ("[ a ]", "[' a ']", "' a '"),
        ("[ {a}]", "[' ' {'a'}]", "' ' {'a'}"),
    ] {
        let result = check(plain, input, tree);
        let kv = result.tree.root().child(0).unwrap();
        let nodes = kv.argument_content_nodes(0).unwrap();
        assert_eq!(nodes.iter().map(dump).collect::<Vec<_>>().join(" "), content, "{input}");
    }
}

#[test]
fn a_top_level_separator_makes_the_argument_a_list() {
    for (input, tree) in [
        ("[one,two]", "~[(('one')), (('two'))]"),
        ("[tag=x]", "~[(('tag') <'=' *'x'>)]"),
        ("[{a},]", "~[(({'a'})),]"),
        ("[,]", "~[(),]"),
    ] {
        let result = check(plain, input, tree);
        assert_eq!(dump(list_node(&result)), tree, "{input}");
    }
}

#[test]
fn without_the_plain_form_every_argument_is_a_list() {
    for (input, tree) in [
        ("[x]", "~[(('x'))]"),
        ("[{one,two}]", "~[(({'one,two'}))]"),
        ("[]", "~[]"),
        ("[ ]", "~[(' ')]"),
    ] {
        let result = check(list, input, tree);
        assert_eq!(dump(list_node(&result)), tree, "{input}");
    }
}

/// The whole shape of a list, for every kind of entry: the tree, and what each entry, each key
/// and each value spans. The span of an entry includes the whitespace and comments of its part
/// of the list and its separator, and that of a value the key-value separator.
#[test]
fn the_shape_of_a_list() {
    let class = GroupType::Content;
    let untrimmed_keys = || list_with(Syntax { trim_key_whitespace: false, ..syntax() });
    let untrimmed_values = || list_with(Syntax { trim_value_whitespace: false, ..syntax() });
    let keys_only = || list_with(Syntax { key_value_separator: None, ..syntax() });
    let nested = || list().with_key("n", spec(list()));
    let braces = || {
        KeyVals::new(class, syntax()).with_standalone_arguments_form(standalone_arguments_form())
    };
    // The input, its tree, and `entry|key|value` for each child of the list, where `-` stands
    // for no key or no value.
    type Case<'a> = (&'a dyn Fn() -> KeyVals, &'a str, &'a str, &'a [&'a str]);
    let cases: &[Case<'_>] = &[
        (
            &list,
            "[a = 1, b]",
            "~[(('a') <' ' '=' ' ' *'1'>), (' ' ('b'))]",
            &["a = 1,|a| = 1", " b|b|-"],
        ),
        (
            &braces,
            "{a = 1, b}",
            "~{(('a') <' ' '=' ' ' *'1'>), (' ' ('b'))}",
            &["a = 1,|a| = 1", " b|b|-"],
        ),
        // A bare key, and a key with an empty value.
        (&list, "[a,a=]", "~[(('a')), (('a') <'='>∅)]", &["a,|a|-", "a=|a|="]),
        (&list, "[a = ,b]", "~[(('a') <' ' '=' ' '>∅), (('b'))]", &["a = ,|a| = ", "b|b|-"]),
        // An empty key.
        (&list, "[=x]", "~[(() <'=' *'x'>)]", &["=x||=x"]),
        (&list, "[ =x,=]", "~[(' ' () <'=' *'x'>), (() <'='>∅)]", &[" =x,||=x", "=||="]),
        // Nothing, or whitespace alone, between two separators and at the ends.
        (&list, "[a,,b]", "~[(('a')), (), (('b'))]", &["a,|a|-", ",|-|-", "b|b|-"]),
        (&list, "[,a]", "~[(), (('a'))]", &[",|-|-", "a|a|-"]),
        (&list, "[a,]", "~[(('a')),]", &["a,|a|-"]),
        (&list, "[a, ]", "~[(('a')), (' ')]", &["a,|a|-", " |-|-"]),
        (&list, "[ ]", "~[(' ')]", &[" |-|-"]),
        (&list, "[]", "~[]", &[]),
        (&list, "[ ,%c\n,]", "~[(' '), (%),]", &[" ,|-|-", "%c\n,|-|-"]),
        // Comments and whitespace at every place: before and after a bare key, before a key,
        // around the key-value separator, and after a value.
        (
            &list,
            "[ %1\n a %2\n , %3\n k %4\n = %5\n v %6\n , %7\n g %8\n = %9\n {w} %0\n ]",
            "~[(' ' % ('a') ' ' %), (' ' % ('k') <' ' % '=' ' ' % *'v' ' ' %>), \
             (' ' % ('g') <' ' % '=' ' ' % {*'w'}> ' ' %)]",
            &[
                " %1\n a %2\n ,|a|-",
                " %3\n k %4\n = %5\n v %6\n ,|k| %4\n = %5\n v %6\n ",
                " %7\n g %8\n = %9\n {w} %0\n |g| %8\n = %9\n {w}",
            ],
        ),
        // Without trimming, the noise is part of the key or the value.
        (
            &untrimmed_keys,
            "[ a , k = 1 , ,%c\n]",
            "~[((' a ')), ((' k ') <'=' ' ' *'1' ' '>), (' '), (%)]",
            &[" a ,| a |-", " k = 1 ,| k |= 1 ", " ,|-|-", "%c\n|-|-"],
        ),
        (
            &untrimmed_values,
            "[ a , k = 1 ,l={b}]",
            "~[(' ' ('a') ' '), (' ' ('k') <' ' '=' *' 1 '>), (('l') <'=' {*'b'}>)]",
            &[" a ,|a|-", " k = 1 ,|k| = 1 ", "l={b}|l|={b}"],
        ),
        // A value in its own delimiters.
        (
            &list,
            "[a={x, y} , b = {}]",
            "~[(('a') <'=' {*'x, y'}> ' '), (' ' ('b') <' ' '=' ' ' {}>∅)]",
            &["a={x, y} ,|a|={x, y}", " b = {}|b| = {}"],
        ),
        // A list as a value: its entries are the content.
        (
            &nested,
            "[n = [x=1,y] ,b]",
            "~[(('n') <' ' '=' ' ' ~[*(('x') <'=' *'1'>), *(('y'))]> ' '), (('b'))]",
            &["n = [x=1,y] ,|n| = [x=1,y]", "b|b|-"],
        ),
        (&nested, "[n=[]]", "~[(('n') <'=' ~[]>∅)]", &["n=[]|n|=[]"]),
        // No key-value separator.
        (
            &keys_only,
            "[a=1, b ,,]",
            "~[(('a=1')), (' ' ('b') ' '), (),]",
            &["a=1,|a=1|-", " b ,|b|-", ",|-|-"],
        ),
    ];
    let with_errors: &[Case<'_>] = &[
        // Content after a value.
        (
            &list,
            "[a={x} y=z ,b]",
            "~[(('a') <'=' {*'x'}> ' y=z '), (('b'))]",
            &["a={x} y=z ,|a|={x}", "b|b|-"],
        ),
        (&list, "[a={x}{y}]", "~[(('a') <'=' {*'x'}> {'y'})]", &["a={x}{y}|a|={x}"]),
        // A list that is not closed.
        (
            &list,
            "[a=1 , b ",
            "~[(('a') <'=' *'1' ' '>), (' ' ('b') ' ')",
            &["a=1 ,|a|=1 ", " b |b|-"],
        ),
        (&list, "[a={x} ", "~[(('a') <'=' {*'x'}> ' ')", &["a={x} |a|={x}"]),
        (&list, "[a,", "~[(('a')),", &["a,|a|-"]),
        (&list, "[", "~[", &[]),
    ];
    let cases = cases.iter().map(|case| (case, false));
    for ((parser, input, tree, spans), has_errors) in
        cases.chain(with_errors.iter().map(|case| (case, true)))
    {
        // Without a content state delta, the setting for nested groups changes nothing.
        let without_effect = || parser().without_content_state_delta_in_nested_groups();
        let result = match has_errors {
            false => {
                check(without_effect, input, tree);
                check(parser, input, tree)
            }
            true => {
                check_errors(without_effect, input, tree);
                check_errors(parser, input, tree)
            }
        };
        let list = list_node(&result);
        assert!(list.group_type().is_none(), "{input}");
        assert_eq!(list.group_delimiters().unwrap().0, &input[..1]);
        assert_eq!(list.span().content(), *input);
        let actual: Vec<_> = list
            .children()
            .iter()
            .map(|entry| {
                fn span<'t>(node: Option<NodeRef<'t, Latexlike>>) -> &'t str {
                    node.map_or("-", |node| node.span_content())
                }
                let key = entry.children().iter().find(|node| node.is_group());
                let value = entry.children().iter().find(|node| node.name() == Some(""));
                format!("{}|{}|{}", entry.span().content(), span(key), span(value))
            })
            .collect();
        assert_eq!(actual, *spans, "{input}");
    }
}

/// Holds the plain form of `kv` to the parser that it promises to read like: for each input,
/// the same tree and the same diagnostics. Returns how many inputs have diagnostics.
fn check_plain_form(
    kv: impl Fn() -> Arc<ArgumentSpec<Latexlike>>,
    reference: impl Fn() -> Arc<ArgumentSpec<Latexlike>>,
    inputs: &[&str],
) -> usize {
    // The `,,` specials: a plain value records no warning about them.
    let run = |argument, input: &str, recovery| {
        let mut package = package(argument);
        package.insert_specials(
            CallableType::Specials,
            ",,",
            Arc::new(SpecialsSpec::new(vec![])),
        );
        try_parse(&language(recovery, package), input)
    };
    let diagnostics = |result: &ParseResult<Latexlike>| {
        result
            .diagnostics
            .iter()
            .map(|d| {
                let frames: Vec<_> = d
                    .frames()
                    .iter()
                    .map(|frame| (frame.title().to_string(), frame.span().range()))
                    .collect();
                format!("{:?} {} {:?} {frames:?}", d.severity(), d.data(), d.span().range())
            })
            .collect::<Vec<_>>()
    };
    let mut with_diagnostics = 0;
    for &input in inputs {
        let actual = run(kv(), input, Recovery::Tolerant).unwrap();
        let expected = run(reference(), input, Recovery::Tolerant).unwrap();
        assert_eq!(diagnostics(&actual), diagnostics(&expected), "{input}");
        with_diagnostics += usize::from(!expected.diagnostics.is_empty());
        // Node by node: the kind with its payload, the span and the mode; for an
        // argument, the region and the content designation.
        let nodes = |result: &ParseResult<Latexlike>| {
            result
                .tree
                .descendants()
                .map(|node| {
                    let arguments: Vec<_> = (0..node.arguments().map_or(0, |a| a.len()))
                        .map(|i| {
                            let ids = |nodes: Option<crate::node::NodeSlice<'_, _>>| {
                                nodes.map(|nodes| {
                                    nodes.iter().map(|n| n.id().index()).collect::<Vec<_>>()
                                })
                            };
                            (ids(node.argument_nodes(i)), ids(node.argument_content_nodes(i)))
                        })
                        .collect();
                    format!(
                        "{} {:?} {:?} {:?} {arguments:?}",
                        node.summary(),
                        node.span().range(),
                        node.group_delimiters(),
                        node.parsing_state().mode(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(nodes(&actual), nodes(&expected), "{input}");

        match (
            run(kv(), input, Recovery::Strict),
            run(reference(), input, Recovery::Strict),
        ) {
            (Ok(_), Ok(_)) => {}
            (Err(actual), Err(expected)) => {
                assert_eq!(actual.data().to_string(), expected.data().to_string());
                assert_eq!(actual.span().range(), expected.span().range(), "{input}");
                assert_eq!(actual.frames().len(), expected.frames().len(), "{input}");
            }
            _ => panic!("{input}: one of the two parsers aborts and the other does not"),
        }
    }
    with_diagnostics
}

#[test]
fn a_plain_value_is_exactly_what_the_optional_group_parser_reads() {
    let inputs = [
        r"\kv[My tag] after",
        r"\kv [{one,two}]",
        r"\kv[{a}{b=c}]",
        r"\kv[]",
        r"\kv % comment",
        "\\kv % comment\n [ x % inner\n ]",
        r"\kv[a [b,c] \b{d=e,f} \begin{env}g,h\end{env}]",
        r"\kv[{a]b}]x]",
        r"\kv[a,,b]",
        r"\kv[$a,b$ \n]",
        "\\kv[a\n\nb]",
        r"\kv x",
        r"\kv",
        // With diagnostics: unknown command, unclosed at the end of the input and at a
        // foreign close, in a nested construct.
        r"\kv[a \unknown b]",
        r"\kv[a b",
        r"\kv[a \b{b",
        r"{\kv[a b}",
        r"\kv[a \unknown \b",
        "\\kv[a\\",
    ];
    let kv = || list().optional();
    let optional = || OptionalGroupArgumentParser::new(pair("[", "]"));
    let with_diagnostics = check_plain_form(
        || spec(kv().with_plain_form(None)),
        || spec(optional()),
        &inputs,
    );
    assert_eq!(with_diagnostics, 6);
    let with_diagnostics = check_plain_form(
        || spec(kv().with_plain_form(Some(GroupType::Content))),
        || spec(optional().with_unwrap_lone_group(GroupType::Content)),
        &inputs,
    );
    assert_eq!(with_diagnostics, 6);
}

#[test]
fn a_plain_value_of_a_group_class_is_exactly_what_the_group_parser_reads() {
    let with_diagnostics = check_plain_form(
        || {
            let list = KeyVals::new(GroupType::Content, syntax())
                .with_standalone_arguments_form(standalone_arguments_form());
            spec(list.with_plain_form(None))
        },
        || spec(GroupArgumentParser::new(GroupType::Content).with_expression_fallback(false)),
        &[
            r"\kv{My tag} after",
            r"\kv {{one,two}}",
            r"\kv{}",
            "\\kv % comment\n { x % inner\n }",
            r"\kv{a [b] \b{d=e,f} \begin{env}g,h\end{env}}",
            r"\kv{a,,b}",
            "\\kv{a\n\nb}",
            // With diagnostics: missing, unknown command, unclosed at the end of the input
            // and at a foreign close.
            r"\kv x",
            r"\kv",
            r"\kv[a]",
            r"\kv{a \unknown b}",
            r"\kv{a b",
            r"\begin{env}\kv{a \end{env}",
        ],
    );
    assert_eq!(with_diagnostics, 6);
}

// --- opening and absence --------------------------------------------------------------------

#[test]
fn the_list_opens_after_noise_and_is_absent_otherwise() {
    check(list, "% c\n [a]", "% ~[(('a'))]");
    check(list, "% c\n\t% c\n  [a]", "% % ~[(('a'))]");
    let class_form = || {
        KeyVals::new(GroupType::Content, syntax())
            .with_standalone_arguments_form(standalone_arguments_form())
    };
    check(class_form, "{a=b, c}", "~{(('a') <'=' *'b'>), (' ' ('c'))}");
    check(class_form, "% c\n{{a}}", "% ~{(({'a'}))}");

    // Absent: nothing is consumed.
    for (parser, input) in [
        (list().optional(), r"\kv x"),
        (list().optional().require_adjacent(), r"\kv{} [a]"),
        (class_form().optional(), r"\kv [a]"),
    ] {
        assert!(parser.can_match_empty());
        let result =
            try_parse(&language(Recovery::Strict, package(spec(parser))), input).unwrap();
        let kv = result.tree.root().child(0).unwrap();
        assert!(!kv.arguments().unwrap().get(0).unwrap().is_provided());
        assert!(kv.children().is_empty());
        assert!(result.diagnostics.is_empty());
    }
    for (parser, input) in [
        (list as fn() -> KeyVals, " x"),
        (|| list().require_adjacent(), "% c\n[a]"),
        (list, ""),
    ] {
        assert!(!parser().can_match_empty());
        let result = check_errors(parser, input, "");
        assert!(only_diagnostic(&result).data().is::<MissingMandatoryArgument>());
    }
}

// --- keys and entries -------------------------------------------------------------------------

#[test]
fn a_bare_key_has_no_value_and_a_value_reported_as_absent_is_empty() {
    let parser = || {
        list().with_key("star", spec(MarkerArgumentParser::new("*")))
    };
    check(
        parser,
        "[a,a=,star=,star=*]",
        "~[(('a')), (('a') <'='>∅), (('star') <'='>∅), (('star') <'=' *'*'>)]",
    );
}

#[test]
fn empty_stretches_make_no_entry_and_empty_keys_do() {
    for trim_key_whitespace in [true, false] {
        let parser = || list_with(Syntax { trim_key_whitespace, ..syntax() });
        check(parser, "[a,,b]", "~[(('a')), (), (('b'))]");
        check(parser, "[a,b,]", "~[(('a')), (('b')),]");
        check(parser, "[a, ,b, ]", "~[(('a')), (' '), (('b')), (' ')]");
        check(parser, "[a,% c\n,b]", "~[(('a')), (%), (('b'))]");
        check(parser, "[=v]", "~[(() <'=' *'v'>)]");
        check(parser, "[a,=]", "~[(('a')), (() <'='>∅)]");
    }
    check(list, "[ % c\n =v]", "~[(' ' % () <'=' *'v'>)]");
    let untrimmed = || list_with(Syntax { trim_key_whitespace: false, ..syntax() });
    check(untrimmed, "[ % c\n =v]", "~[((' ' %) <'=' *'v'>)]");
}

/// Whitespace and a comment at every place where noise can stand. The whitespace after a
/// comment is part of the comment.
const NOISY: &str = "[ % 1\n a % 2\n , % 3\n k % 4\n = % 5\n v % 6\n , % 7\n g % 8\n = % 9\n {w} % 10\n , % 11\n ]";

#[test]
fn trimmed_noise_is_placed_around_keys_and_values() {
    // Around a key, the noise is in the entry, and before a key-value separator in the value.
    // In the default value's node the noise surrounds the content; after a group value it
    // is in the entry again.
    let expected = "~[(' ' % ('a') ' ' %), \
                    (' ' % ('k') <' ' % '=' ' ' % *'v' ' ' %>), \
                    (' ' % ('g') <' ' % '=' ' ' % {*'w'}> ' ' %), \
                    (' ' %)]";
    check(list, NOISY, expected);
}

#[test]
fn untrimmed_keys_keep_their_noise() {
    let parser = || list_with(Syntax { trim_key_whitespace: false, ..syntax() });
    let expected = "~[((' ' % 'a ' %)), \
                    ((' ' % 'k ' %) <'=' ' ' % *'v' ' ' %>), \
                    ((' ' % 'g ' %) <'=' ' ' % {*'w'}> ' ' %), \
                    (' ' %)]";
    check(parser, NOISY, expected);
}

#[test]
fn untrimmed_values_keep_their_noise() {
    let parser = || list_with(Syntax { trim_value_whitespace: false, ..syntax() });
    // The group after whitespace is part of a plain value.
    let expected = "~[(' ' % ('a') ' ' %), \
                    (' ' % ('k') <' ' % '=' *' ' *% *'v ' *%>), \
                    (' ' % ('g') <' ' % '=' *' ' *% *{'w'} *' ' *%>), \
                    (' ' %)]";
    check(parser, NOISY, expected);
    check(parser, "[k={w},l]", "~[(('k') <'=' {*'w'}>), (('l'))]");
    check(parser, "[k=]", "~[(('k') <'='>∅)]");
    check(parser, "[k= ]", "~[(('k') <'=' *' '>)]");

    // Nothing at all may stand between a group value and the separator.
    for (input, tree, span) in [
        ("[k={w} ,l]", "~[(('k') <'=' {*'w'}> ' '), (('l'))]", " "),
        ("[k={w} ]", "~[(('k') <'=' {*'w'}> ' ')]", " "),
        ("[k={w}% c\n,l]", "~[(('k') <'=' {*'w'}> %), (('l'))]", "% c\n"),
        ("[k={w} x,l]", "~[(('k') <'=' {*'w'}> ' x'), (('l'))]", "x"),
    ] {
        let result = check_errors(parser, input, tree);
        let diagnostic = only_diagnostic(&result);
        assert!(diagnostic.data().is::<UnexpectedContentAfterValue>());
        assert_eq!(at(diagnostic), span, "{input}");
    }
}

#[test]
fn a_list_that_trims_nothing_keeps_all_noise() {
    let parser = || {
        list_with(Syntax {
            trim_key_whitespace: false,
            trim_value_whitespace: false,
            ..syntax()
        })
    };
    let expected = "~[((' ' % 'a ' %)), \
                    ((' ' % 'k ' %) <'=' *' ' *% *'v ' *%>), \
                    ((' ' % 'g ' %) <'=' *' ' *% *{'w'} *' ' *%>), \
                    (' ' %)]";
    check(parser, NOISY, expected);
    check(parser, "[ k ={w}, l ]", "~[((' k ') <'=' {*'w'}>), ((' l '))]");
}

#[test]
fn trimming_goes_by_unicode_whitespace() {
    // A no-break space is a character to the token rules.
    check(
        list,
        "[a\u{a0},\u{a0}k = \u{a0}v\u{a0} , g=\u{a0} {w}\u{a0},]",
        "~[(('a') '\u{a0}'), ('\u{a0}' ('k') <' ' '=' ' \u{a0}' *'v' '\u{a0} '>), \
         (' ' ('g') <'=' '\u{a0}' ' ' {*'w'}> '\u{a0}'),]",
    );
}

#[test]
fn a_paragraph_break_in_the_default_style_is_trimmed_everywhere() {
    for (input, tree) in [
        (
            "[a,\n\nb\n\n,c=1\n\n,d]",
            "~[(('a')), ('\n\n' ('b') '\n\n'), (('c') <'=' *'1' '\n\n'>), (('d'))]",
        ),
        ("[a\n\n=b]", "~[(('a') <'\n\n' '=' *'b'>)]"),
        // After a group value, before a separator and before the end of the list.
        ("[a={b}\n\n,c]", "~[(('a') <'=' {*'b'}> '\n\n'), (('c'))]"),
        ("[a={b}\n\n]", "~[(('a') <'=' {*'b'}> '\n\n')]"),
        // Before a value: the group still delimits it.
        ("[a=\n\n{b,c}]", "~[(('a') <'=' '\n\n' {*'b,c'}>)]"),
        ("[a=\n\nb]", "~[(('a') <'=' '\n\n' *'b'>)]"),
        // Between other noise.
        (
            "[a= % 1\n\n\n % 2\n {b} % 3\n\n\n \u{a0}\n\n % 4\n,c]",
            "~[(('a') <'=' ' ' % '\n\n\n' ' ' % {*'b'}> ' ' % '\n\n\n' ' \u{a0}' '\n\n' ' ' %), \
             (('c'))]",
        ),
    ] {
        check(list, input, tree);
    }
}

#[test]
fn keys_hold_any_nodes_unless_restricted_to_characters() {
    let keys = r"[{a b},\n c=1,d% x";
    let input = format!("{keys}\ne f = 2]");
    let tree = r"~[(({'a b'})), ((n<> 'c') <'=' *'1'>), (('d' % 'e f') <' ' '=' ' ' *'2'>)]";
    check(list, &input, tree);

    let restricted = || list().with_keys_as_plain_characters();
    let result = check_errors(restricted, &input, tree);
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            assert!(diagnostic.data().is::<KeyNotPlainCharacters>());
            assert_eq!(diagnostic.severity(), Severity::Error);
            at(diagnostic)
        })
        .collect();
    assert_eq!(spans, ["{a b}", r"\n ", "% x\n"]);
    // Trimmed noise is not part of the key.
    check(restricted, "[ % c\n a b % d\n =1]", "~[(' ' % ('a b') <' ' % '=' *'1'>)]");
}

#[test]
fn values_are_looked_up_by_the_flattened_text_of_the_key() {
    let known = || list().with_key("k", spec(MarkerArgumentParser::new("*")));
    for (input, tree) in [
        ("[{k}=*]", "~[(({'k'}) <'=' *'*'>)]"),
        ("[ k% c\n =*]", "~[(' ' ('k') <% '=' *'*'>)]"),
    ] {
        let result = check(known, input, tree);
        let marker = &values(list_node(&result))[0].arguments().unwrap().get(0).unwrap().spec;
        assert!(format!("{:?}", marker.parser).contains("MarkerArgumentParser"), "{input}");
    }
    // A key with a callable has no text, and `K` is another key.
    for input in [r"[k\n=*]", "[K=*]"] {
        let input = format!(r"\kv{input}");
        let result =
            try_parse(&language(Recovery::Strict, package(spec(known()))), &input).unwrap();
        let spec = &values(list_node(&result))[0].arguments().unwrap().get(0).unwrap().spec;
        assert!(format!("{:?}", spec.parser).contains("KeyValsValueArgumentParser"), "{input}");
    }
}

#[test]
fn separators_inside_nested_constructs_are_content() {
    for value_group in value_groups() {
        let parser = || list_with(Syntax::new(value_group.clone()));
        check(parser, "[{a,b=c},d]", "~[(({'a,b=c'})), (('d'))]");
        check(parser, "[[a,b=c],d]", "~[((['a,b=c'])), (('d'))]");
        check(parser, r"[\b{a,b=c}\o[d,e]=1]", r"~[((b<{'a,b=c'}> o<['d,e']>) <'=' *'1'>)]");
        check(
            parser,
            r"[k=\begin{env}a,b=c\end{env},d]",
            r"~[(('k') <'=' *env<List('a,b=c')>>), (('d'))]",
        );
        check(
            parser,
            r"[\begin{env}a,b=c\end{env},d]",
            r"~[((env<List('a,b=c')>)), (('d'))]",
        );
        check(
            parser,
            r"[k=\b{a,b=c}$d,e$[f,g]]",
            r"~[(('k') <'=' *b<{'a,b=c'}> *$'d,e'$ *['f,g']>)]",
        );
    }
}

// --- values -------------------------------------------------------------------------------------

#[test]
fn the_default_value_is_a_group_or_plain_content() {
    for value_group in value_groups() {
        let parser = || list_with(Syntax::new(value_group.clone()));
        for (input, tree) in [
            (
                "[key = {my value} , other=2]",
                "~[(('key') <' ' '=' ' ' {*'my value'}> ' '), (' ' ('other') <'=' *'2'>)]",
            ),
            ("[key={ a }]", "~[(('key') <'=' {*' a '}>)]"),
            (
                "[key=my value , other=2]",
                "~[(('key') <'=' *'my value' ' '>), (' ' ('other') <'=' *'2'>)]",
            ),
            ("[key={a,b}]", "~[(('key') <'=' {*'a,b'}>)]"),
            ("[key=a{b,c}d]", "~[(('key') <'=' *'a' *{'b,c'} *'d'>)]"),
            ("[key=]", "~[(('key') <'='>∅)]"),
            ("[key={}]", "~[(('key') <'=' {}>∅)]"),
            ("[key= ,a]", "~[(('key') <'=' ' '>∅), (('a'))]"),
            // Only the first `=` separates.
            ("[key=a=b]", "~[(('key') <'=' *'a=b'>)]"),
            // The list's own closing delimiter is protected as well.
            ("[key={a]b}]", "~[(('key') <'=' {*'a]b'}>)]"),
            ("[key=x{a]b{c]}}]", "~[(('key') <'=' *'x' *{'a]b' {'c]'}}>)]"),
            (r"[key=\b{a]b}]", r"~[(('key') <'=' *b<{'a]b'}>>)]"),
        ] {
            check(parser, input, tree);
        }
    }
}

/// A braced argument of a callable opens under all the temporary rules in force. It thus
/// protects the closing delimiter of the list only where the state declares the braces.
#[test]
fn the_values_own_delimiters_in_an_argument_of_a_callable() {
    let list = |delta: Delta| with_code(list(), delta);
    let angle_brackets_only = || {
        Delta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                rules: Some(vec![pair("<", ">")]),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        })
    };
    check(
        || list(Delta::new()),
        r"[code=\b{a]b,c},d]",
        r"~[(('code') <'=' *b<{'a]b,c'}>>), (('d'))]",
    );
    check(
        || list(angle_brackets_only()),
        r"[code=\b{a,b},c]",
        r"~[(('code') <'=' *b<{'a,b'}>>), (('c'))]",
    );
    let input = r"\kv[code=\b{a]b},c]";
    let argument = spec(list(angle_brackets_only()));
    let result = try_parse(&language(Recovery::Tolerant, package(argument)), input).unwrap();
    let found: Vec<_> = result.diagnostics.iter().map(at).collect();
    assert_eq!(found, ["]", "}"]);
}

#[test]
fn the_lists_own_delimiters_do_not_delimit_a_value() {
    for value_group in value_groups() {
        let parser = || list_with(Syntax::new(value_group.clone()));
        for (input, tree) in [
            ("[k=[x]y,b]", "~[(('k') <'=' *['x'] *'y'>), (('b'))]"),
            ("[k=[x,y],b]", "~[(('k') <'=' *['x,y']>), (('b'))]"),
            ("[k= [x] ]", "~[(('k') <'=' ' ' *['x'] ' '>)]"),
        ] {
            check(parser, input, tree);
        }
    }
    // They do where they are configured for it: as a pair of the parser's own, or in the
    // class form as a pair that the state of the value declares.
    let own = || list_with(Syntax::new(ValueGroup::Rules(vec![pair("[", "]")])));
    check(own, "[k=[x,y],b]", "~[(('k') <'=' [*'x,y']>), (('b'))]");
    let declared = || {
        let delta = ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                rules: Some(vec![pair("[", "]")]),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        });
        with_code(list_with(Syntax::new(ValueGroup::Class(GroupType::Content))), delta)
    };
    check(declared, "[code=[x,y],b]", "~[(('code') <'=' [*'x,y']>), (('b'))]");
}

#[test]
fn content_after_a_value_is_diagnosed_and_kept_in_the_entry() {
    for value_group in value_groups() {
        content_after_a_value(value_group);
    }
}

fn content_after_a_value(value_group: ValueGroup) {
    let one_key = || {
        list_with(Syntax::new(value_group.clone()))
            .with_key("g", spec(GroupArgumentParser::new(GroupType::Content)))
    };
    for (input, tree, key, span) in [
        ("[key={a} b, c]", "~[(('key') <'=' {*'a'}> ' b'), (' ' ('c'))]", "key", "b"),
        ("[key={a}{b}]", "~[(('key') <'=' {*'a'}> {'b'})]", "key", "{"),
        // A key-value separator is content here, and the parse resumes at the entry
        // separator.
        (
            "[ k = {a} % c\n b=c {d,e} ,f=g]",
            "~[(' ' ('k') <' ' '=' ' ' {*'a'}> ' ' % 'b=c ' {'d,e'} ' '), \
             (('f') <'=' *'g'>)]",
            "k",
            "b",
        ),
        ("[k={a}=,f]", "~[(('k') <'=' {*'a'}> '='), (('f'))]", "k", "="),
        // The key is quoted by its text, or as written where it has none.
        ("[{k}={a}b]", "~[(({'k'}) <'=' {*'a'}> 'b')]", "k", "b"),
        (r"[\n k={a}b]", r"~[((n<> 'k') <'=' {*'a'}> 'b')]", r"\n k", "b"),
        ("[={a}b]", "~[(() <'=' {*'a'}> 'b')]", "", "b"),
        ("[g=xy,f]", "~[(('g') <'=' *'x'> 'y'), (('f'))]", "g", "y"),
    ] {
        let result = check_errors(one_key, input, tree);
        let diagnostic = only_diagnostic(&result);
        let condition =
            diagnostic.data().downcast_ref::<UnexpectedContentAfterValue>().unwrap();
        assert_eq!(condition.key, key, "{input}");
        assert_eq!(at(diagnostic), span, "{input}");
        assert_eq!(titles(diagnostic).last(), Some(&"group ‘[’"));
    }
}

#[test]
fn an_absent_mandatory_value_is_diagnosed_by_its_own_parser() {
    let parser = || {
        let nested = list().optional();
        let see = KeyVals::new(GroupType::Content, syntax())
            .with_standalone_arguments_form(standalone_arguments_form());
        list().with_key("see", spec(see)).with_key("opt", spec(nested))
    };
    let result = check_errors(parser, "[see=sec:a, b]", "~[(('see') <'='>∅ 'sec:a'), (' ' ('b'))]");
    let diagnostics: Vec<_> = result.diagnostics.iter().collect();
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics[0].data().is::<MissingMandatoryArgument>());
    assert_eq!(titles(diagnostics[0]).last(), Some(&"value of key ‘see’"));
    assert_eq!(at(diagnostics[0]), "s");
    assert!(diagnostics[1].data().is::<UnexpectedContentAfterValue>());
    assert_eq!(at(diagnostics[1]), "s");

    let result = check_errors(parser, "[opt= x]", "~[(('opt') <'='>∅ ' x')]");
    assert_eq!(at(only_diagnostic(&result)), "x");
}

#[test]
fn a_value_parser_with_a_single_expression_fallback_reads_the_separator() {
    let parser = |fallback| {
        let group = GroupArgumentParser::new(GroupType::Content);
        list().with_key("t", spec(group.with_expression_fallback(fallback)))
    };
    check(|| parser(true), "[t={x,y},b]", "~[(('t') <'=' {*'x,y'}>), (('b'))]");
    let result = check_errors(|| parser(true), "[t=,b,c]", "~[(('t') <'=' *','> 'b'), (('c'))]");
    assert!(only_diagnostic(&result).data().is::<UnexpectedContentAfterValue>());
    let result = check_errors(|| parser(false), "[t=,b]", "~[(('t') <'='>∅), (('b'))]");
    assert!(only_diagnostic(&result).data().is::<MissingMandatoryArgument>());
}

/// A value parser that reads `tokens` tokens, whatever they are, as one characters node,
/// and then does what `fault` says.
#[derive(Debug, Clone, Copy)]
struct Reckless {
    tokens: usize,
    fault: Fault,
}

#[derive(Debug, Clone, Copy)]
enum Fault {
    None,
    Fails,
    SameNodeTwice,
    ContentOutOfRange,
    /// A range that ends at the largest number there is.
    ContentAtTheLimit,
}

impl ArgumentParser<Latexlike> for Reckless {
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, Latexlike>,
        _spec: &ArgumentSpec<Latexlike>,
    ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
        let begin = cx.tokens.position_here();
        let state = Arc::clone(&cx.state);
        for _ in 0..self.tokens {
            let token = cx.probe_token(&state)?.unwrap();
            cx.tokens.move_to(&token, TokenEdge::EndPastPostSpace);
        }
        let span = cx.source_span_within(&begin, &cx.tokens.position_here())?;
        let node = stage(cx, NodeKind::chars(span.span()), span)?;
        let (nodes, content) = match self.fault {
            Fault::None => (vec![node], 0..1),
            Fault::Fails => {
                return Err(ParseError::new(HookFailed::new("no value today", None), cx.here()));
            }
            Fault::SameNodeTwice => (vec![node, node], 0..2),
            Fault::ContentOutOfRange => (vec![node], 0..7),
            Fault::ContentAtTheLimit => (vec![node], u32::MAX - 1..u32::MAX),
        };
        Ok(Some(ParsedArgumentNodes::new(nodes, ContentNodes::InRegion(content), ())))
    }
}

#[test]
fn value_parsers_that_fail_or_break_their_contract() {
    for (fault, id) in [
        (Fault::Fails, "core.hooks.hook-failed"),
        (Fault::SameNodeTwice, "core.constructs.implementation-error"),
        (Fault::ContentOutOfRange, "core.constructs.implementation-error"),
        (Fault::ContentAtTheLimit, "core.constructs.implementation-error"),
    ] {
        let parser = || list().with_key("h", spec(Reckless { tokens: 1, fault }));
        for recovery in [Recovery::Strict, Recovery::Tolerant] {
            let language = language(recovery, package(spec(parser())));
            let error = expect_error(try_parse(&language, r"\kv[h=a,b]"));
            assert_eq!(error.identifier(), id, "{fault:?}: {error}");
        }
    }

    // A value parser that reads past the end of the list: the list is unclosed.
    let past_the_end = || list().with_key("h", spec(Reckless { tokens: 3, fault: Fault::None }));
    let result = check_errors(past_the_end, "[h=a]b,c", "~[(('h') <'=' *'a]b'>), (('c'))");
    assert!(only_diagnostic(&result).data().is::<UnclosedGroup>());
    let result = check_errors(past_the_end, "[h=a]bc", "~[(('h') <'=' *'a]b'> 'c')");
    let ids: Vec<_> = result.diagnostics.iter().map(|d| d.identifier()).collect();
    assert_eq!(ids, ["core.arguments.unexpected-content-after-value", "core.groups.unclosed-group"]);
    let result = check_errors(past_the_end, "[h=,b]", "~[(('h') <'=' *',b]'>)");
    assert!(only_diagnostic(&result).data().is::<UnclosedGroup>());
}

/// A value parser that returns the nodes of the default value parser, and designates `.0` of
/// them as the content.
#[derive(Debug)]
struct Designates(core::ops::Range<u32>);

impl ArgumentParser<Latexlike> for Designates {
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, Latexlike>,
        spec: &ArgumentSpec<Latexlike>,
    ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
        let parsed = list().value_parser().parse_argument(cx, spec)?.unwrap();
        let content = ContentNodes::InRegion(self.0.clone());
        Ok(Some(ParsedArgumentNodes::new(parsed.nodes, content, ())))
    }
}

/// The content that a value parser designates among its own nodes is still these nodes in the
/// region of the value, where the key-value separator and the noise around it come first.
#[test]
fn a_designation_counts_from_the_first_node_of_the_value_parser() {
    for (content, tree) in [
        (0..0, "<' ' % '=' ' ' 'v' ' '>∅"),
        (0..1, "<' ' % '=' *' ' 'v' ' '>"),
        (1..2, "<' ' % '=' ' ' *'v' ' '>"),
        (0..3, "<' ' % '=' *' ' *'v' *' '>"),
        (3..3, "<' ' % '=' ' ' 'v' ' '>∅"),
    ] {
        let parser = || list().with_key("k", spec(Designates(content.clone())));
        check(parser, "[k %c\n = v ]", &format!("~[(('k') {tree})]"));
    }
    #[allow(clippy::reversed_empty_ranges)]
    for content in [0..4, 4..4, 2..1, 0..u32::MAX, u32::MAX..0, u32::MAX..u32::MAX] {
        let parser = list().with_key("k", spec(Designates(content.clone())));
        let language = language(Recovery::Tolerant, package(spec(parser)));
        let error = expect_error(try_parse(&language, "\\kv[k %c\n = v ]"));
        let condition = error.data().downcast_ref::<ImplementationError>();
        assert!(condition.is_some(), "{content:?}: {error}");
    }
}

/// A macro whose node is generated characters with whitespace at both ends.
#[derive(Debug)]
struct Generated;
impl SerializableObject<Latexlike> for Generated {}
impl CallableSpec<Latexlike> for Generated {
    fn make_invocation_parser<'a>(
        &'a self,
        invocation: Invocation<'a, Latexlike>,
    ) -> Result<
        alloc::boxed::Box<dyn ConstructParser<Latexlike, Output = BuildId> + 'a>,
        ParseError,
    > {
        struct Parser<'a>(Invocation<'a, Latexlike>);
        impl ConstructParser<Latexlike> for Parser<'_> {
            type Output = BuildId;
            fn parse(
                &mut self,
                cx: &mut ParseContext<'_, '_, Latexlike>,
            ) -> ConstructParserResult<Latexlike, (BuildId, Option<alloc::boxed::Box<Delta>>)>
            {
                let span = cx.tokens.source_span_of(self.0.token);
                let text = TextContent::Owned(" X ".into());
                Ok((stage(cx, NodeKind::chars(text), span)?, None))
            }
        }
        Ok(alloc::boxed::Box::new(Parser(invocation)))
    }
}

#[test]
fn generated_text_is_not_cut_where_the_language_obeys_span_tiling() {
    // Two pieces of it would be siblings with one span.
    let mut package = package(spec(list()));
    package.insert(CallableType::Macro, "x", Arc::new(Generated));
    let language = language(Recovery::Strict, package);
    for (input, tree) in [
        (r"\kv[a=\x,b]", "~[(('a') <'=' *' X '>), (('b'))]"),
        (r"\kv[\x=1, \x ,b]", "~[((' X ') <'=' *'1'>), (' ' (' X ')), (('b'))]"),
    ] {
        let result = language.parse(input).unwrap();
        check_latexlike_tree_invariants(&result.tree);
        assert_eq!(dump(list_node(&result)), tree);
    }
}

#[test]
fn a_token_that_cannot_be_read_after_a_value() {
    // A dangling escape character: the content loop reports it, after the misplaced content.
    let run = |recovery| try_parse(&language(recovery, package(spec(list()))), "\\kv[a={b}\\");
    let result = run(Recovery::Tolerant).unwrap();
    let kv = result.tree.root().child(0).unwrap();
    assert_eq!(dump_children(kv), "~[(('a') <'=' {*'b'}> '\\')");
    let ids: Vec<_> = result.diagnostics.iter().map(|d| d.identifier()).collect();
    assert_eq!(
        ids,
        [
            "core.arguments.unexpected-content-after-value",
            "core.token.end-of-stream-after-escape",
            "core.groups.unclosed-group",
        ]
    );
    assert_eq!(result.diagnostics.iter().next().unwrap().span().range(), 9..9);
    // A strict parse stops where the token is probed.
    assert_eq!(expect_error(run(Recovery::Strict)).identifier(), ids[1]);
    // …and in the value itself.
    check_errors(list, "[a= \\", "~[(('a') <'=' ' ' *'\\'>)");
}

#[test]
fn lists_and_other_parsers_as_values() {
    let parser = || {
        let braced = |syntax| {
            KeyVals::new(GroupType::Content, syntax)
                .with_standalone_arguments_form(standalone_arguments_form())
        };
        let verbatim = VerbatimArgumentParser::new(GroupType::Verbatim);
        list()
            .with_key("see", spec(braced(Syntax { key_value_separator: None, ..syntax() })))
            .with_key("style", spec(braced(syntax())))
            .with_key("inner", spec(list()))
            .with_key("code", spec(verbatim))
    };
    check(
        parser,
        "[see={sec:a, x=y}, b]",
        "~[(('see') <'=' ~{*(('sec:a')), *(' ' ('x=y'))}>), (' ' ('b'))]",
    );
    check(
        parser,
        "[style={color=red, width={a]b}} , b]",
        "~[(('style') <'=' ~{*(('color') <'=' *'red'>), *(' ' ('width') <'=' {*'a]b'}>)}> ' '), \
         (' ' ('b'))]",
    );
    check(
        parser,
        "[inner=[a=[b,c],d],e]",
        "~[(('inner') <'=' ~[*(('a') <'=' *['b,c']>), *(('d'))]>), (('e'))]",
    );
    let result = check_code(parser, "[code=|a,b%]| , c]");
    assert_eq!(result, "a,b%]");
}

/// Parses a list whose first value is raw text, followed by the entry `c`; answers the
/// value's text.
fn check_code(parser: impl Fn() -> KeyVals, input: &str) -> String {
    let input = format!(r"\kv{input}");
    let result =
        try_parse(&language(Recovery::Strict, package(spec(parser()))), &input).unwrap();
    let list = list_node(&result);
    assert_eq!(dump(list.children().iter().next_back().unwrap()), "(' ' ('c'))");
    let content = values(list)[0].argument_content_nodes(0).unwrap();
    content.iter().map(|node| node.chars().unwrap()).collect()
}

/// The state change under which everything is a character.
fn raw_text() -> Delta {
    ParsingStateDelta::new().rules(TokenRulesOverrides::disable_all())
}

/// The list with a key `code` that reads the default value under `delta`.
fn with_code(list: KeyVals, delta: Delta) -> KeyVals {
    let code = ArgumentSpec::new(list.value_parser(), "code").with_state_delta(delta);
    list.with_key("code", Arc::new(code))
}

#[test]
fn a_value_is_read_under_the_state_of_its_spec() {
    let raw = || with_code(list(), raw_text());
    check(raw, r"[code=%x\n,c]", r"~[(('code') <'=' *'%x\n'>), (('c'))]");
    check(raw, "[code= %x ,c]", "~[(('code') <'=' ' ' *'%x' ' '>), (('c'))]");

    let math = || with_code(list(), ParsingStateDelta::new().mode(Mode::Math));
    let result = check(math, "[code=x+y,{b}]", "~[(('code') <'=' *'x+y'>), (({'b'}))]");
    let entries: Vec<_> = list_node(&result).children().iter().collect();
    let modes: Vec<_> = result.tree.descendants().map(|n| n.parsing_state().mode()).collect();
    assert_eq!(modes.iter().filter(|mode| **mode == Mode::Math).count(), 1);
    let value = entries[0].child(1).unwrap();
    // The state of the value is that of its nodes, and not of the separator before them.
    assert_eq!(value.child(0).unwrap().parsing_state().mode(), Mode::Text);
    assert_eq!(value.child(1).unwrap().parsing_state().mode(), Mode::Math);
}

#[test]
fn the_values_own_delimiters_work_where_the_state_reads_characters() {
    let raw = || with_code(list(), raw_text());
    for (input, tree) in [
        ("[code={a,b%]},c]", "~[(('code') <'=' {*'a,b%]'}>), (('c'))]"),
        ("[code= {a{,}b} ,c]", "~[(('code') <'=' ' ' {*'a' *{','} *'b'}> ' '), (('c'))]"),
        ("[code=a{b],c}\\,c]", "~[(('code') <'=' *'a' *{'b],c'} *'\\'>), (('c'))]"),
    ] {
        check(raw, input, tree);
    }
    // The delimiters of the class form are characters there, so the comma ends the value.
    let class = || {
        with_code(list_with(Syntax::new(ValueGroup::Class(GroupType::Content))), raw_text())
    };
    check(class, "[code={a,b]", "~[(('code') <'=' *'{a'>), (('b'))]");

    // A state that only lacks this one pair keeps its other rules.
    let no_braces = || {
        let delta = ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                rules: Some(vec![pair("<", ">")]),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        });
        with_code(list(), delta)
    };
    check(
        no_braces,
        "[code=<a,b>{c]<d>}[e,f],c]",
        "~[(('code') <'=' *<'a,b'> *{'c]' <'d'>} *['e,f']>), (('c'))]",
    );
    check(no_braces, "[code={a]},c]", "~[(('code') <'=' {*'a]'}>), (('c'))]");
}

#[test]
fn definitions_do_not_cross_entries() {
    // `\def` defines `\new` for what follows it in the same run.
    let run = |input: &str| {
        let mut package = package(spec(list().optional().with_plain_form(None)));
        let mut inner = Package::new("inner");
        inner.define_macro("new", [""; 0]).unwrap();
        let delta = ParsingStateDelta::new().scope_op(ScopeOp::Push(Arc::new(inner)));
        package.insert(
            CallableType::Macro,
            "def",
            Arc::new(MacroSpec::new(vec![]).with_after_effect(delta)),
        );
        try_parse(&language(Recovery::Tolerant, package), input).unwrap().diagnostics.len()
    };
    assert_eq!(run(r"\kv[\def\new]"), 0);
    assert_eq!(run(r"\kv[a=\def\new]"), 0);
    assert_eq!(run(r"\kv[\def\new,b=\new,\new]"), 2);
    assert_eq!(run(r"\kv[b=\def,c=\new]\new"), 2);
}

#[test]
fn no_key_value_separator_makes_every_entry_a_key() {
    let parser = || {
        KeyVals::any_of(
            [pair("[", "]")],
            Syntax { entry_separator: ';', key_value_separator: None, ..syntax() },
        )
    };
    check(parser, "[a=b, c; =]", "~[(('a=b, c')); (' ' ('='))]");
}

#[test]
fn an_unclosed_list_keeps_what_was_read() {
    for (input, tree) in [
        ("[a, b=c", "~[(('a')), (' ' ('b') <'=' *'c'>)"),
        ("[a={b} ", "~[(('a') <'=' {*'b'}> ' ')"),
        ("[a,", "~[(('a')),"),
        ("[a", "~[(('a'))"),
        ("[", "~["),
    ] {
        let result = check_errors(list, input, tree);
        let diagnostic = only_diagnostic(&result);
        let unclosed = diagnostic.data().downcast_ref::<UnclosedGroup>().unwrap();
        assert_eq!(unclosed.found, UnclosedGroupFound::EndOfInput);
        assert_eq!(unclosed.expected_close, "]");
        assert_eq!(at(diagnostic), "[");
    }
    for (inner, tree) in [
        ("a, b=c", "~[(('a')), (' ' ('b') <'=' *'c'>)"),
        ("a={b} ", "~[(('a') <'=' {*'b'}> ' ')"),
        ("a={b} c", "~[(('a') <'=' {*'b'}> ' c')"),
    ] {
        let input = format!(r"{{\kv[{inner}}} x");
        let result =
            try_parse(&language(Recovery::Tolerant, package(spec(list()))), &input).unwrap();
        let kv = result.tree.root().child(0).unwrap().child(0).unwrap();
        assert_eq!(dump_children(kv), tree);
        let diagnostic = result.diagnostics.iter().last().unwrap();
        let unclosed = diagnostic.data().downcast_ref::<UnclosedGroup>().unwrap();
        assert_eq!(unclosed.found, UnclosedGroupFound::StrayClose);
        assert_eq!(at(diagnostic), "}");
    }
}

#[test]
fn a_traceback_names_the_list_and_the_key() {
    let result = check_errors(
        list,
        r"[\x, my key = \y]",
        r"~[(('\x')), (' ' ('my key') <' ' '=' ' ' *'\y'>)]",
    );
    let diagnostics: Vec<_> = result.diagnostics.iter().collect();
    assert_eq!(titles(diagnostics[0]).last(), Some(&"group ‘[’"));
    let frames = titles(diagnostics[1]);
    assert_eq!(frames[frames.len() - 2..], ["group ‘[’", "value of key ‘my key’"]);
}

// --- the record of a value ------------------------------------------------------------------------

#[test]
fn value_nodes_name_the_owner_and_share_one_spec_per_value_spec() {
    let inner = list();
    let parser = list().with_key("k", spec(inner)).with_key("m", spec(MarkerArgumentParser::new("*")));
    let package = package(spec(parser));
    let kv = Arc::clone(package.get(CallableType::Macro, "kv").unwrap());
    let result = try_parse(
        &language(Recovery::Strict, package),
        r"\kv[a=1,k=[x=2,y=3],b=2,m=*,k=[]]\kv[a=1]",
    )
    .unwrap();
    let top = values(list_node(&result));
    let spec_ptr = |node: NodeRef<'_, Latexlike>| {
        core::ptr::from_ref(standalone_spec(node)).cast::<()>()
    };
    let specs: Vec<_> = top.iter().map(|node| spec_ptr(*node)).collect();
    assert_eq!(specs.len(), 5);
    assert_eq!(specs[0], specs[2], "both read by the default value parser");
    assert_eq!(specs[1], specs[4], "both values of `k`");
    assert_ne!(specs[0], specs[1]);
    assert_ne!(specs[0], specs[3]);

    // A list as a value is a run of its own; its entries belong to the same callable.
    let nested = values(top[1].child(1).unwrap());
    assert_eq!(spec_ptr(nested[0]), spec_ptr(nested[1]));
    assert!(!specs.contains(&spec_ptr(nested[0])));
    for value in top.iter().chain(&nested) {
        let owner = standalone_spec(*value).owner().expect("the list is an argument of `\\kv`");
        assert!(Arc::ptr_eq(owner, &kv));
        assert_eq!(value.callable_type(), Some(CallableType::Specials));
    }
}

// --- specials that hide a separator ------------------------------------------------------------------

/// The definitions with `\kv` = `argument` and the given specials, and `\off`, which
/// disables specials for what follows it in the same run.
fn package_with_specials(argument: KeyVals, specials: &[&str]) -> Package<Latexlike> {
    let mut package = package(spec(argument));
    for trigger in specials {
        package.insert_specials(
            CallableType::Specials,
            *trigger,
            Arc::new(SpecialsSpec::new(vec![])),
        );
    }
    let off = ParsingStateDelta::new().rules(TokenRulesOverrides {
        specials: SpecialsOverrides::disable(),
        ..TokenRulesOverrides::default()
    });
    package.insert(
        CallableType::Macro,
        "off",
        Arc::new(MacroSpec::new(vec![]).with_after_effect(off)),
    );
    package
}

fn language_with_specials(
    argument: KeyVals,
    specials: &[&str],
    recovery: Recovery,
) -> Language<Latexlike> {
    language(recovery, package_with_specials(argument, specials))
}

fn parse_with_specials(
    argument: KeyVals,
    specials: &[&str],
    input: &str,
    recovery: Recovery,
) -> ParseResult<Latexlike> {
    try_parse(&language_with_specials(argument, specials, recovery), input).unwrap()
}

#[test]
fn a_separator_that_ended_a_run_is_not_read_again_under_another_state() {
    // Under the state after `\off`, `,,` is two separators.
    for (input, tree, errors) in [
        (r"\kv[k\off,,b]", "~[(('k' off<>)), (), (('b'))]", 0),
        (r"\kv[k={a}\off,,b]", "~[(('k') <'=' {*'a'}> off<>), (), (('b'))]", 1),
    ] {
        let result = parse_with_specials(list(), &[",,"], input, Recovery::Tolerant);
        assert_eq!(dump(list_node(&result)), tree, "{input}");
        assert_eq!(result.diagnostics.len(), errors, "{input}: {:?}", result.diagnostics);
    }
}

/// Each diagnostic of a parse, in order: its severity, the text it points at and where.
fn found(result: &ParseResult<Latexlike>) -> Vec<(Severity, &str, usize)> {
    let entry = |d| (Diagnostic::severity(d), at(d), Diagnostic::span(d).start());
    result.diagnostics.iter().map(entry).collect()
}

#[test]
fn specials_of_the_lists_state_right_after_a_value() {
    let trimmed = || {
        with_code(list(), raw_text())
            .with_key("own", spec(GroupArgumentParser::new(GroupType::Content)))
            .with_key("opt", spec(OptionalGroupArgumentParser::any_of([pair("<", ">")])))
    };
    let untrimmed = || list_with(Syntax { trim_value_whitespace: false, ..syntax() });
    let plain_form = || trimmed().with_plain_form(Some(GroupType::Content));
    let cases: [(&dyn Fn() -> KeyVals, _, _, _, _); 9] = [
        // A value in its own delimiters.
        (&trimmed, r"\kv[k={a},,b]", "~[(('k') <'=' {*'a'}> ,,<> 'b')]", "k", 9),
        (&plain_form, r"\kv[k={a},,b]", "~[(('k') <'=' {*'a'}> ,,<> 'b')]", "k", 9),
        (&trimmed, r"\kv[k={a} ,,b,]", "~[(('k') <'=' {*'a'}> ' ' ,,<> 'b'),]", "k", 10),
        (&untrimmed, r"\kv[k={a} ,,b]", "~[(('k') <'=' {*'a'}> ' ' ,,<> 'b')]", "k", 10),
        // Raw text up to the first `,`. What follows is read under the state of the list.
        (&trimmed, r"\kv[code=a,,b]", "~[(('code') <'=' *'a'> ,,<> 'b')]", "code", 10),
        (&trimmed, r"\kv[code=,,b]", "~[(('code') <'='>∅ ,,<> 'b')]", "code", 9),
        // A value that another parser read, or reported as absent.
        (&trimmed, r"\kv[own={a},,b]", "~[(('own') <'=' {*'a'}> ,,<> 'b')]", "own", 11),
        (&trimmed, r"\kv[opt=,,b]", "~[(('opt') <'='>∅ ,,<> 'b')]", "opt", 8),
        // Later specials belong to content that is already reported.
        (&trimmed, r"\kv[k={a},,b,,c]", "~[(('k') <'=' {*'a'}> ,,<> 'b' ,,<> 'c')]", "k", 9),
    ];
    for (parser, input, tree, key, position) in cases {
        let result = parse_with_specials(parser(), &[",,"], input, Recovery::Tolerant);
        assert_eq!(dump(list_node(&result)), tree, "{input}");
        assert_eq!(
            found(&result),
            [(Severity::Warning, ",,", position), (Severity::Error, ",,", position)],
            "{input}"
        );
        let diagnostics: Vec<_> = result.diagnostics.iter().collect();
        let hidden =
            diagnostics[0].data().downcast_ref::<SeparatorReadAsSpecials>().unwrap();
        assert_eq!((hidden.separator, hidden.specials.as_str()), (',', ",,"));
        assert_eq!(titles(diagnostics[0]), titles(diagnostics[1]));
        let unexpected =
            diagnostics[1].data().downcast_ref::<UnexpectedContentAfterValue>().unwrap();
        assert_eq!(unexpected.key, key, "{input}");

        // A strict parse stops at the error.
        let language = language_with_specials(parser(), &[",,"], Recovery::Strict);
        let error = expect_error(try_parse(&language, input));
        assert_eq!(error.identifier(), diagnostics[1].identifier());
        assert_eq!(error.span().start(), position, "{input}");
    }
}

#[test]
fn a_value_that_reads_the_specials_itself_gives_one_warning_and_no_error() {
    for recovery in [Recovery::Strict, Recovery::Tolerant] {
        let result = parse_with_specials(list(), &[",,"], r"\kv[k=,,b]", recovery);
        assert_eq!(dump(list_node(&result)), "~[(('k') <'=' *,,<> *'b'>)]");
        assert_eq!(found(&result), [(Severity::Warning, ",,", 6)]);
    }
}

#[test]
fn no_warning_after_a_value_for_specials_that_do_not_hide_the_entry_separator() {
    for (specials, input, position) in [
        // A key-value separator is not expected after a value.
        ("==", r"\kv[k={a}==b]", 9),
        (";;", r"\kv[k={a};;b]", 9),
        // The unexpected content begins before the specials.
        (",,", r"\kv[k={a}b,,c]", 9),
    ] {
        let result = parse_with_specials(list(), &[specials], input, Recovery::Tolerant);
        let diagnostic = only_diagnostic(&result);
        assert!(diagnostic.data().downcast_ref::<UnexpectedContentAfterValue>().is_some());
        assert_eq!(diagnostic.span().start(), position, "{input}");
    }
}

/// The diagnostics of a tolerant parse, in order, as a letter and a position: `W` for
/// [`SeparatorReadAsSpecials`], `E` for [`UnexpectedContentAfterValue`], `X` for any other.
/// Checks that a strict parse stops at the first error, or records the same warnings.
fn codes(
    parser: impl Fn() -> KeyVals,
    specials: &[&str],
    style: ParagraphBreakStyle,
    input: &str,
) -> String {
    let parse = |recovery| {
        let package = package_with_specials(parser(), specials);
        let language = Language::new(
            LatexlikeDriver::new(recovery).with_paragraph_break_style(style),
            ParsingState::lang_initial_with_packages([package]).unwrap(),
        );
        try_parse(&language, input)
    };
    let result = parse(Recovery::Tolerant).unwrap();
    let first = result.diagnostics.iter().find(|d| d.severity() == Severity::Error);
    if let Some(first) = first {
        let error = expect_error(parse(Recovery::Strict));
        assert_eq!(error.identifier(), first.identifier(), "{input:?}");
        assert_eq!(error.span().range(), first.span().range(), "{input:?}");
    } else {
        assert_eq!(found(&parse(Recovery::Strict).unwrap()), found(&result), "{input:?}");
    }
    let code = |diagnostic: &Diagnostic| {
        let letter = if diagnostic.data().is::<SeparatorReadAsSpecials>() {
            'W'
        } else if diagnostic.data().is::<UnexpectedContentAfterValue>() {
            'E'
        } else {
            'X'
        };
        format!("{letter}{}", diagnostic.span().start())
    };
    result.diagnostics.iter().map(code).collect::<Vec<_>>().join(" ")
}

#[test]
fn the_warning_after_a_value_stands_at_the_token_of_the_error() {
    // Whitespace and comments are skipped only if the list trims values, and a paragraph
    // break recorded as a callable never is. Where they are not, they are the unexpected
    // content, and the specials behind them get no warning.
    let (chars, callable) = (ParagraphBreakStyle::Chars, ParagraphBreakStyle::Specials);
    for (gap, trimmed, untrimmed) in [
        ("", ["W9 E9"; 2], ["W9 E9"; 2]),
        (" \n", ["W11 E11"; 2], ["W11 E11"; 2]),
        ("%c\n", ["W12 E12"; 2], ["E9"; 2]),
        (" %c\n ", ["W14 E14"; 2], ["E10"; 2]),
        ("\n\n", ["W11 E11", "E9"], ["E9"; 2]),
    ] {
        let input = format!(r"\kv[k={{a}}{gap},,b]");
        for (trim_value_whitespace, expected) in [(true, trimmed), (false, untrimmed)] {
            let parser = || list_with(Syntax { trim_value_whitespace, ..syntax() });
            for (style, expected) in [chars, callable].into_iter().zip(expected) {
                assert_eq!(
                    codes(parser, &[",,"], style, &input),
                    expected,
                    "{input:?}, trimming: {trim_value_whitespace}, {style:?}"
                );
            }
        }
    }
}

#[test]
fn every_token_after_a_value_gets_its_own_diagnostics() {
    let declares_specials = || {
        let mut inner = Package::new("inner");
        inner.insert_specials(CallableType::Specials, ",,", Arc::new(SpecialsSpec::new(vec![])));
        ParsingStateDelta::new().scope_op(ScopeOp::Push(Arc::new(inner)))
    };
    let parser = || {
        with_code(list(), declares_specials())
            .with_key("own", spec(GroupArgumentParser::new(GroupType::Content)))
            .with_key("see", spec(list()))
    };
    let semicolon = || list_with(Syntax { entry_separator: ';', ..syntax() });
    let cases: [(&dyn Fn() -> KeyVals, &[&str], _, _); 16] = [
        (&parser, &[",,"], r"\kv[k={a},,,,b]", "W9 E9"),
        (&parser, &[",,"], r"\kv[k={a},,b,c={d},,e]", "W9 E9 W18 E18"),
        (&parser, &[",,", "=="], r"\kv[k={a}==,,b]", "E9"),
        // A nested list and the list around it each look at their own tokens.
        (&parser, &[",,"], r"\kv[see=[k={a},,b],,c]", "W14 E14 W18 E18"),
        (&parser, &[",,"], r"\kv[see=[k={a},,b],c]", "W14 E14"),
        // A mandatory value is missing before the specials.
        (&parser, &[",,"], r"\kv[see=,,b]", "X8 W8 E8"),
        // The group parser reads specials as a value of a single expression.
        (&parser, &[",,"], r"\kv[own=,,b]", "E10"),
        (&parser, &[",,"], r"\kv[own=,,,,b]", "W10 E10"),
        // Only the state of the value has the specials: the list reads two separators.
        (&parser, &[], r"\kv[code={a},,b]", ""),
        // The separator itself is specials.
        (&parser, &[","], r"\kv[k={a},b]", "W9 E9"),
        // The end of the list, and a list that is not closed.
        (&parser, &[",,"], r"\kv[k={a},,]", "W9 E9"),
        (&parser, &[",,"], r"\kv[k={a},,", "W9 E9 X3"),
        (&parser, &[",,"], r"\kv[k={a},,b", "W9 E9 X3"),
        // Another entry separator.
        (&semicolon, &[",,", ";;"], r"\kv[k={a};;b]", "W9 E9"),
        (&semicolon, &[",,", ";;"], r"\kv[k={a},,b]", "E9"),
        (&semicolon, &[",,", ";;"], r"\kv[k={a};b,,c]", ""),
    ];
    for (parser, specials, input, expected) in cases {
        assert_eq!(codes(parser, specials, ParagraphBreakStyle::Chars, input), expected, "{input}");
    }
}

#[test]
fn specials_that_begin_with_a_separator_are_a_warning() {
    for recovery in [Recovery::Strict, Recovery::Tolerant] {
        let result =
            parse_with_specials(plain(), &[",,", "=="], r"\kv[a,,b==c,k=d,,e==f]", recovery);
        assert_eq!(
            dump(list_node(&result)),
            "~[(('a' ,,<> 'b' ==<> 'c')), (('k') <'=' *'d' *,,<> *'e' *==<> *'f'>)]"
        );
        let found: Vec<_> = result
            .diagnostics
            .iter()
            .map(|diagnostic| {
                assert_eq!(diagnostic.severity(), Severity::Warning);
                let hidden =
                    diagnostic.data().downcast_ref::<SeparatorReadAsSpecials>().unwrap();
                assert_eq!(at(diagnostic), hidden.specials);
                let frame = titles(diagnostic).last().copied().unwrap();
                (hidden.separator, diagnostic.span().start(), frame)
            })
            .collect();
        // `==` in a value hides nothing: a key-value separator is content there.
        assert_eq!(
            found,
            [(',', 5, "group ‘[’"), ('=', 8, "group ‘[’"), (',', 15, "value of key ‘k’")]
        );
    }
}

#[test]
fn no_warning_for_a_plain_value_nested_specials_or_other_specials() {
    for (parser, input) in [
        (plain(), r"\kv[a,,b]"),
        (list(), r"\kv[{a,,b},\b{,,}=c{d,,e},f=\b{,,}]"),
        (list(), r"\kv[a;;b,c]"),
    ] {
        let result = parse_with_specials(parser, &[",,", ";;"], input, Recovery::Strict);
        assert!(result.diagnostics.is_empty(), "{input}: {:?}", result.diagnostics);
    }
}

#[test]
fn no_warning_where_only_the_value_reads_specials() {
    let delta = || {
        let mut inner = Package::new("inner");
        inner.insert_specials(CallableType::Specials, ",,", Arc::new(SpecialsSpec::new(vec![])));
        ParsingStateDelta::new().scope_op(ScopeOp::Push(Arc::new(inner)))
    };
    let result = check(
        || with_code(list(), delta()),
        "[code=a,,b,c]",
        "~[(('code') <'=' *'a' *,,<> *'b'>), (('c'))]",
    );
    assert!(result.diagnostics.is_empty());
    // The same value with the specials in the list's own state.
    let result =
        parse_with_specials(with_code(list(), delta()), &[",,"], r"\kv[code=a,,b]", Recovery::Strict);
    assert_eq!(result.diagnostics.len(), 1);
}

// --- paragraph breaks recorded as callables ---------------------------------------------------------

#[test]
fn a_paragraph_break_recorded_as_a_callable_is_content() {
    let language = Language::new(
        LatexlikeDriver::new(Recovery::Tolerant)
            .with_paragraph_break_style(ParagraphBreakStyle::Specials),
        ParsingState::lang_initial_with_packages([package(spec(list()))]).unwrap(),
    );
    for (input, tree, errors) in [
        ("\\kv[a,\n\nb]", "~[(('a')), ((\n\n<> 'b'))]", 0),
        ("\\kv[a=\n\n{b}]", "~[(('a') <'=' *\n\n<> *{'b'}>)]", 0),
        ("\\kv[a={b}\n\n,c]", "~[(('a') <'=' {*'b'}> \n\n<>), (('c'))]", 1),
    ] {
        let result = try_parse(&language, input).unwrap();
        assert_eq!(dump(list_node(&result)), tree);
        assert_eq!(result.diagnostics.len(), errors, "{input:?}");
        assert!(result.diagnostics.iter().all(|d| at(d) == "\n\n"));
    }

    let language = Language::new(
        LatexlikeDriver::new(Recovery::Tolerant)
            .with_paragraph_break_style(ParagraphBreakStyle::Specials),
        ParsingState::lang_initial_with_packages([package(spec(
            list().with_keys_as_plain_characters(),
        ))])
        .unwrap(),
    );
    let result = try_parse(&language, "\\kv[a,\n\nb]").unwrap();
    let diagnostic = only_diagnostic(&result);
    assert!(diagnostic.data().is::<KeyNotPlainCharacters>());
    assert_eq!(at(diagnostic), "\n\n");
}

#[test]
fn an_argument_without_paragraph_rules_reads_blank_lines_as_whitespace() {
    for style in [ParagraphBreakStyle::Specials, ParagraphBreakStyle::Chars] {
        let layout = ParsingStateDelta::new().rules(TokenRulesOverrides {
            paragraphs: ParagraphOverrides::disable(),
            ..TokenRulesOverrides::default()
        });
        let parser = list().optional().with_key("see", spec(list()));
        let argument = ArgumentSpec::new_unnamed(parser).with_state_delta(layout);
        let language = Language::new(
            LatexlikeDriver::new(Recovery::Strict).with_paragraph_break_style(style),
            ParsingState::lang_initial_with_packages([package(Arc::new(argument))]).unwrap(),
        );
        for (input, tree) in [
            // Around keys, values and separators.
            ("\\kv[\n\na\n\n,\n\nb]", "~[('\n\n' ('a') '\n\n'), ('\n\n' ('b'))]"),
            (
                "\\kv[a\n\n=\n\n{b}\n\n,c]",
                "~[(('a') <'\n\n' '=' '\n\n' {*'b'}> '\n\n'), (('c'))]",
            ),
            ("\\kv[a=\n\nb\n\n]", "~[(('a') <'=' '\n\n' *'b' '\n\n'>)]"),
            // Inside a key or a value.
            ("\\kv[a\n\nb=c\n\nd]", "~[(('a\n\nb') <'=' *'c\n\nd'>)]"),
            // Groups inherit the state: braces do not bring the paragraph break back.
            ("\\kv[a={b\n\nc}]", "~[(('a') <'=' {*'b\n\nc'}>)]"),
            ("\\kv[a=\\b{x\n\ny}]", "~[(('a') <'=' *b<{'x\n\ny'}>>)]"),
            // A nested list inherits it as well.
            (
                "\\kv[see=\n\n[x\n\n,y]\n\n]",
                "~[(('see') <'=' '\n\n' ~[*(('x') '\n\n'), *(('y'))]> '\n\n')]",
            ),
            // The state holds for the argument's opening delimiter, too.
            ("\\kv\n\n[a,b]", "~[(('a')), (('b'))]"),
        ] {
            let result = try_parse(&language, input).unwrap();
            assert_eq!(dump(list_node(&result)), tree, "{input:?}");
            assert!(result.diagnostics.is_empty());
        }
        // With the paragraph rules on, a blank line keeps the list from opening.
        let with_rules = Language::new(
            LatexlikeDriver::new(Recovery::Strict).with_paragraph_break_style(style),
            ParsingState::lang_initial_with_packages([package(spec(list()))]).unwrap(),
        );
        let error = expect_error(try_parse(&with_rules, "\\kv\n\n[a,b]"));
        assert!(error.data().is::<MissingMandatoryArgument>());
        // Outside the argument, the paragraph rules are what they were.
        let result = try_parse(&language, "\\kv[a]b\n\nc").unwrap();
        let is_specials = matches!(style, ParagraphBreakStyle::Specials);
        assert_eq!(
            result.tree.root().children().iter().any(|n| dump(n) == "\n\n<>"),
            is_specials
        );
    }
}

// --- the state of the content --------------------------------------------------------------------

/// Commands and specials off: `\n` and `--` are characters.
fn characters() -> Delta {
    ParsingStateDelta::new().rules(TokenRulesOverrides {
        commands: CommandOverrides::disable(),
        specials: SpecialsOverrides::disable(),
        ..TokenRulesOverrides::default()
    })
}

fn specials_off() -> Delta {
    ParsingStateDelta::new().rules(TokenRulesOverrides {
        specials: SpecialsOverrides::disable(),
        ..TokenRulesOverrides::default()
    })
}

fn comments_off() -> Delta {
    ParsingStateDelta::new().rules(TokenRulesOverrides {
        comments: CommentOverrides::disable(),
        ..TokenRulesOverrides::default()
    })
}

fn group_overrides(groups: GroupOverrides<Latexlike>) -> Delta {
    ParsingStateDelta::new()
        .rules(TokenRulesOverrides { groups, ..TokenRulesOverrides::default() })
}

/// A delta that cannot be applied: every derivation records one [`ScopeOpFailed`].
fn failing() -> Delta {
    ParsingStateDelta::new().scope_op(ScopeOp::Unload { name: "nowhere".into() })
}

/// The list in braces, a group of the class form.
fn braces_with(syntax: Syntax) -> KeyVals {
    KeyVals::new(GroupType::Content, syntax)
        .with_standalone_arguments_form(standalone_arguments_form())
}

/// The delimiters of a list, the brace pair of its values, and its constructor.
type ListForm = (&'static str, &'static str, ValueGroup, fn(Syntax) -> KeyVals);

/// Every combination of the form of the list and of the brace pair of its values.
fn list_forms() -> Vec<ListForm> {
    let mut forms: Vec<ListForm> = Vec::new();
    for value_group in value_groups() {
        forms.push(("[", "]", value_group.clone(), list_with));
        forms.push(("{", "}", value_group, braces_with));
    }
    forms
}

/// The dump of the arguments of `\kv` and the diagnostics (as [`found`]), where `--` and
/// `,,` are specials.
fn read_with_specials(parser: KeyVals, input: &str) -> (String, Vec<(Severity, String)>) {
    let input = format!(r"\kv{input}");
    let result = parse_with_specials(parser, &["--", ",,"], &input, Recovery::Tolerant);
    let diagnostics =
        found(&result).into_iter().map(|(severity, text, _)| (severity, text.into())).collect();
    (dump_children(result.tree.root().child(0).unwrap()), diagnostics)
}

#[test]
fn the_content_delta_does_not_change_how_the_list_opens() {
    let deltas: [fn() -> Delta; 4] =
        [comments_off, || group_overrides(GroupOverrides::disable()), characters, raw_text];
    for delta in deltas {
        for (open, close, value_group, form) in list_forms() {
            let without = || form(Syntax::new(value_group.clone()));
            let with = || without().with_content_state_delta(delta());
            // The comment, the whitespace and the delimiter are read as without the delta.
            for (noise, tree) in [("", ""), (" ", ""), ("% c\n ", "% "), ("% c\n% d\n", "% % ")] {
                let input = format!("{noise}{open}a,b{close}");
                let tree = format!("{tree}~{open}(('a')), (('b')){close}");
                check(without, &input, &tree);
                check(with, &input, &tree);
                check(|| with().optional(), &input, &tree);
            }
            let input = format!("{open}a{close}");
            check(|| with().require_adjacent(), &input, &format!("~{open}(('a')){close}"));
            // An optional argument that is not there, and a mandatory one that is missing.
            let after_noise = format!("% c\n{open}a{close}");
            for (parser, input) in [
                (&with as &dyn Fn() -> KeyVals, " x"),
                (&|| with().require_adjacent(), &after_noise),
            ] {
                let result = check_errors(parser, input, "");
                assert!(only_diagnostic(&result).data().is::<MissingMandatoryArgument>());
                check(|| parser().optional(), input, "");
            }
        }
    }
    // The delta does apply after the opening delimiter.
    check(|| list().with_content_state_delta(comments_off()), "% c\n[%a]", "% ~[(('%a'))]");
}

#[test]
fn the_content_state_is_derived_once_and_only_for_a_list_that_is_there() {
    let parser = || list().optional().with_content_state_delta(failing());
    check(parser, " x", "");
    let result = check_errors(parser, "[a={b},c]", "~[(('a') <'=' {*'b'}>), (('c'))]");
    let diagnostic = only_diagnostic(&result);
    assert!(diagnostic.data().is::<ScopeOpFailed>());
    assert_eq!(diagnostic.span().start(), 4, "right after the opening delimiter");
}

#[test]
fn the_content_state_is_the_state_of_the_list_group_and_of_its_nodes() {
    let math = || list().with_content_state_delta(ParsingStateDelta::new().mode(Mode::Math));
    let result = check(math, "% c\n[a,b={c}]", "% ~[(('a')), (('b') <'=' {*'c'}>)]");
    let kv = result.tree.root().child(0).unwrap();
    assert_eq!(kv.child(0).unwrap().parsing_state().mode(), Mode::Text);
    assert!(list_node(&result).descendants().all(|n| n.parsing_state().mode() == Mode::Math));
    // The group itself, which is not one of its descendants. Under both settings, too.
    let both = || math().without_content_state_delta_in_nested_groups();
    for result in [result, check(both, "[a,{b}]", "~[(('a')), (({'b'}))]")] {
        assert_eq!(list_node(&result).parsing_state().mode(), Mode::Math);
    }
}

#[test]
fn the_content_delta_covers_the_whole_content() {
    for (open, close, value_group, form) in list_forms() {
        let parser = || {
            form(Syntax::new(value_group.clone())).with_content_state_delta(characters())
        };
        for (input, tree) in [
            // A key, a value without delimiters, and a value in its own.
            (r"\n--,b", r"(('\n--')), (('b'))"),
            (r"\n--=\n--", r"(('\n--') <'=' *'\n--'>)"),
            (r"k={\n--}", r"(('k') <'=' {*'\n--'}>)"),
            // `,,` is two separators, in a key, in a value and after a value.
            ("a,,b", "(('a')), (), (('b'))"),
            ("k=a,,b", "(('k') <'=' *'a'>), (), (('b'))"),
            ("k={a},,b", "(('k') <'=' {*'a'}>), (), (('b'))"),
        ] {
            let actual = read_with_specials(parser(), &format!("{open}{input}{close}"));
            assert_eq!(actual, (format!("~{open}{tree}{close}"), vec![]), "{input}");
        }
        // The plain form.
        let input = format!(r"{open}\n--{close}");
        let actual = read_with_specials(parser().with_plain_form(None), &input);
        assert_eq!(actual, (format!(r"{open}'\n--'{close}"), vec![]));
        // After a value.
        let input = format!(r"{open}k={{a}}\n--,b{close}");
        let tree = format!(r"~{open}(('k') <'=' {{*'a'}}> '\n--'), (('b')){close}");
        let actual = read_with_specials(parser(), &input);
        assert_eq!(actual, (tree, vec![(Severity::Error, String::from(r"\"))]));
    }
    // The noise after a value: with comments off, `%` is unexpected content.
    let no_comments = || list().with_content_state_delta(comments_off());
    let result = check_errors(no_comments, "[a={b}%c]", "~[(('a') <'=' {*'b'}> '%c')]");
    assert!(only_diagnostic(&result).data().is::<UnexpectedContentAfterValue>());
}

#[test]
fn the_delta_of_a_value_is_applied_on_top_of_the_content_delta() {
    let commands_on = ParsingStateDelta::new().rules(TokenRulesOverrides {
        commands: CommandOverrides { enabled: Some(true), ..CommandOverrides::default() },
        ..TokenRulesOverrides::default()
    });
    let parser = || {
        let math = ParsingStateDelta::new().mode(Mode::Math);
        let math = ArgumentSpec::new(list().value_parser(), "math").with_state_delta(math);
        with_code(list(), commands_on.clone())
            .with_key("math", Arc::new(math))
            .with_content_state_delta(characters())
    };
    let input = r"[code=\n x,k=\n x,code={\n},math=\n]";
    let tree = "~[(('code') <'=' *n<> *'x'>), (('k') <'=' *'\\n x'>), (('code') <'=' {*n<>}>), \
                (('math') <'=' *'\\n'>)]";
    let result = check(parser, input, tree);
    let math = values(list_node(&result))[3].argument_content_nodes(0).unwrap();
    assert_eq!(math.first().unwrap().parsing_state().mode(), Mode::Math);
}

#[test]
fn nested_groups_inherit_the_content_delta_at_every_depth() {
    for (open, close, value_group, form) in list_forms() {
        let parser = || {
            form(Syntax::new(value_group.clone())).with_content_state_delta(characters())
        };
        for (input, tree) in [
            (r"a{\n{\n}},b", r"(('a' {'\n' {'\n'}})), (('b'))"),
            (r"k=a{\n{\n}}", r"(('k') <'=' *'a' *{'\n' {'\n'}}>)"),
            (r"k={\n{\n}}", r"(('k') <'=' {*'\n' *{'\n'}}>)"),
        ] {
            let input = format!("{open}{input}{close}");
            check(parser, &input, &format!("~{open}{tree}{close}"));
        }
        let input = format!(r"{open}{{\n{{\n}}}}{close}");
        let tree = format!(r"{open}{{'\n' {{'\n'}}}}{close}");
        check(|| parser().with_plain_form(Some(GroupType::Content)), &input, &tree);
    }
}

#[test]
fn nested_groups_can_be_read_without_the_content_delta() {
    for (open, close, value_group, form) in list_forms() {
        let parser = || {
            form(Syntax::new(value_group.clone()))
                .with_content_state_delta(characters())
                .without_content_state_delta_in_nested_groups()
        };
        for (input, tree) in [
            // In a key. Outside the group, the delta is in force.
            (r"\n{\n},b", r"(('\n' {n<>})), (('b'))"),
            (r"\n{\n}=\n", r"(('\n' {n<>}) <'=' *'\n'>)"),
            // In a value without delimiters, and around a value.
            (r"k=\n{\n}\n", r"(('k') <'=' *'\n' *{n<>} *'\n'>)"),
            (r"k={\n},\n", r"(('k') <'=' {*n<>}>), (('\n'))"),
            // Deeper groups inherit the state of the one around them.
            (r"a{\n{\n}}", r"(('a' {n<> {n<>}}))"),
            (r"k=a{\n{\n}}", r"(('k') <'=' *'a' *{n<> {n<>}}>)"),
            (r"k={\n{\n}}", r"(('k') <'=' {*n<> *{n<>}}>)"),
            // The delimiters of the list are protected as ever.
            (r"a{b]c},k={b]c}", r"(('a' {'b]c'})), (('k') <'=' {*'b]c'}>)"),
            (r"k=a{b]c{]}}", r"(('k') <'=' *'a' *{'b]c' {']'}}>)"),
        ] {
            let input = format!("{open}{input}{close}");
            check(parser, &input, &format!("~{open}{tree}{close}"));
        }
        // After a value.
        let input = format!(r"{open}k={{a}}\n{{\n}},b{close}");
        let tree = format!(r"~{open}(('k') <'=' {{*'a'}}> '\n' {{n<>}}), (('b')){close}");
        let result = check_errors(parser, &input, &tree);
        assert!(only_diagnostic(&result).data().is::<UnexpectedContentAfterValue>());
        // The plain form: a group in it, and the lone group that it looks through.
        let plain = || parser().with_plain_form(Some(GroupType::Content));
        let (input, tree) = (r"\n{\n}", r"'\n' {n<>}");
        check(plain, &format!("{open}{input}{close}"), &format!("{open}{tree}{close}"));
        let input = format!(r"{open}{{\n}}{close}");
        let result = check(plain, &input, &format!("{open}{{n<>}}{close}"));
        let kv = result.tree.root().child(0).unwrap();
        assert_eq!(dump(kv.argument_content_nodes(0).unwrap().get(0).unwrap()), "n<>");
    }
}

#[test]
fn nested_groups_in_the_delimiters_of_the_list_are_read_without_the_content_delta() {
    for value_group in value_groups() {
        let parser = || {
            list_with(Syntax::new(value_group.clone()))
                .with_content_state_delta(characters())
                .without_content_state_delta_in_nested_groups()
        };
        check(parser, r"[a,[b,\n[\n]],c]", r"~[(('a')), ((['b,' n<> [n<>]])), (('c'))]");
        check(parser, r"[k=\n[b,\n[\n]],c]", r"~[(('k') <'=' *'\n' *['b,' n<> [n<>]]>), (('c'))]");
        check(|| parser().with_plain_form(None), r"[\n[\n,]]", r"['\n' [n<> ',']]");
    }
}

#[test]
fn a_group_in_a_value_keeps_the_delta_of_the_value() {
    for (open, close, value_group, form) in list_forms() {
        let parser = |delta: Delta| {
            with_code(form(Syntax::new(value_group.clone())), delta)
                .with_content_state_delta(characters())
                .without_content_state_delta_in_nested_groups()
        };
        for (input, tree) in [
            (r"code=%{%\n{%\n}}", r"(('code') <'=' *'%' *{'%' n<> {'%' n<>}}>)"),
            (r"code={%\n{%\n}}", r"(('code') <'=' {*'%' *n<> *{'%' n<>}}>)"),
        ] {
            let input = format!("{open}{input}{close}");
            check(|| parser(comments_off()), &input, &format!("~{open}{tree}{close}"));
        }
        for input in ["code=a{b}", "code={b}"] {
            let input = format!(r"\kv{open}{input}{close}");
            let argument = spec(parser(ParsingStateDelta::new().mode(Mode::Math)));
            let result = try_parse(&language(Recovery::Strict, package(argument)), &input).unwrap();
            let b = result.tree.descendants().find(|n| n.chars() == Some("b")).unwrap();
            assert_eq!(b.parsing_state().mode(), Mode::Math, "{input}");
        }
    }
}

/// The brace pair of the values where the delta changes who declares it: the state of the
/// groups, not that of the value, decides whether the pair is one of the parser's own.
#[test]
fn nested_groups_where_the_content_delta_changes_the_group_rules() {
    // The delta takes the declared braces away. In a key, they are characters.
    let raw = || {
        list()
            .with_content_state_delta(raw_text())
            .without_content_state_delta_in_nested_groups()
    };
    for (input, tree) in [
        (r"[k={\n]{]}\b{]}},c]", r"~[(('k') <'=' {*n<> *']' *{']'} *b<{']'}>}>), (('c'))]"),
        (r"[k=%{\n]{]}},c]", r"~[(('k') <'=' *'%' *{n<> ']' {']'}}>), (('c'))]"),
        (r"[{\n},c]", r"~[(('{\n}')), (('c'))]"),
    ] {
        check(raw, input, tree);
    }
    // The delta declares braces that the state of the argument does not have.
    let angles = || {
        group_overrides(GroupOverrides {
            rules: Some(vec![pair("<", ">")]),
            ..GroupOverrides::default()
        })
    };
    let adds_braces = || {
        group_overrides(GroupOverrides {
            rules: Some(vec![pair("{", "}")]),
            ..GroupOverrides::default()
        })
    };
    for (input, tree) in [
        ("[k={a]<]>{]}},c]", "~[(('k') <'=' {*'a]' *<']'> *{']'}}>), (('c'))]"),
        ("[k=<{a]<]>{]}},c]", "~[(('k') <'=' *'<' *{'a]' <']'> {']'}}>), (('c'))]"),
    ] {
        let parser = list()
            .with_content_state_delta(adds_braces())
            .without_content_state_delta_in_nested_groups();
        let argument = ArgumentSpec::new_unnamed(parser).with_state_delta(angles());
        let language = language(Recovery::Strict, package(Arc::new(argument)));
        let result = try_parse(&language, &format!(r"\kv{input}")).unwrap();
        assert_eq!(dump(list_node(&result)), tree, "{input}");
    }
}

#[test]
fn only_the_groups_that_the_list_opens_are_read_without_the_content_delta() {
    for (open, close, value_group, form) in list_forms() {
        let parser = || {
            let syntax = Syntax::new(value_group.clone());
            let default = list().value_parser();
            form(syntax)
                .with_key("group", spec(GroupArgumentParser::new(GroupType::Content)))
                .with_key("list", spec(braces_with(Syntax::new(value_group.clone()))))
                .with_key("wrapped", spec(Delegates(default)))
                .with_content_state_delta(specials_off())
                .without_content_state_delta_in_nested_groups()
        };
        for (input, tree) in [
            // An argument of a callable, against a group beside it.
            (r"\b{--}{--}", "((b<{'--'}> {--<>}))"),
            (r"k=\b{--}{--}", "(('k') <'=' *b<{'--'}> *{--<>}>)"),
            // Values of other parsers.
            ("group={--{--}}", "(('group') <'=' {*'--' *{'--'}}>)"),
            ("list={a{--},k={--}}", "(('list') <'=' ~{*(('a' {'--'})), *(('k') <'=' {*'--'}>)}>)"),
            ("wrapped={--}", "(('wrapped') <'=' {*'--'}>)"),
        ] {
            let actual = read_with_specials(parser(), &format!("{open}{input}{close}"));
            assert_eq!(actual, (format!("~{open}{tree}{close}"), vec![]), "{input}");
        }
        // After a value.
        let input = format!(r"{open}k={{a}}\b{{--}}{{--}}{close}");
        let tree = format!("~{open}(('k') <'=' {{*'a'}}> b<{{'--'}}> {{--<>}}){close}");
        assert_eq!(read_with_specials(parser(), &input).0, tree);
    }
}

/// A value parser of another type that calls the default one.
#[derive(Debug)]
struct Delegates(Arc<KeyValsValueArgumentParser<Latexlike>>);

impl ArgumentParser<Latexlike> for Delegates {
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, Latexlike>,
        spec: &ArgumentSpec<Latexlike>,
    ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
        self.0.parse_argument(cx, spec)
    }
}

/// The delta of a value is applied once more, for all its groups together, only where there
/// is a content delta to leave out and a group to read.
#[test]
fn the_state_of_the_groups_in_a_value_is_derived_only_where_it_differs() {
    let failures = |parser: KeyVals| {
        let language = language(Recovery::Tolerant, package(spec(parser)));
        let result = try_parse(&language, r"\kv[code={a},code=a{b}{c},code=d,code=,c]").unwrap();
        assert!(result.diagnostics.iter().all(|d| d.data().is::<ScopeOpFailed>()));
        result.diagnostics.len()
    };
    let parser = || with_code(list(), failing());
    assert_eq!(failures(parser()), 4);
    assert_eq!(failures(parser().without_content_state_delta_in_nested_groups()), 4);
    assert_eq!(failures(parser().with_content_state_delta(characters())), 4);
    let both = parser()
        .with_content_state_delta(characters())
        .without_content_state_delta_in_nested_groups();
    assert_eq!(failures(both), 6);
}

/// A language whose session records what [`ParseDriver::observe_transition`] sees.
#[derive(Debug, Clone, Copy)]
struct ObservedLang;
impl Lang for ObservedLang {
    type Features = crate::state::AllLangFeatures;
    type GroupTypeId = u32;
    type CallableTypeId = u32;
    type ModeId = ();
    type StateExt = ();
    type Event = ();
    type SessionExt = Vec<String>;
    type SourceOrigin = Option<String>;
    type Tokenization = crate::token::StdTokenization;
    type NodeExts = ();
    type InvocationSyntax = ();
    type Driver = ObservingDriver;
    fn make_node_ext(
        _kind: &NodeKind<Self>,
        _span: &SourceSpan,
        _state: &Arc<ParsingState<Self>>,
        _children: crate::node::StagedChildren<'_, Self>,
    ) -> Result<(), crate::node::NodeBuildError> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct ObservingDriver;
impl ParseDriver<ObservedLang> for ObservingDriver {
    fn recovery(&self) -> Recovery {
        Recovery::Strict
    }
    /// Names a transition by what its delta sets: `content` for commands (the content state
    /// delta of the test), `value` for comments (the delta of the value), `own [` for
    /// temporary group rules, and `in [` for the interior of a group.
    fn observe_transition(
        &self,
        seen: &mut Vec<String>,
        _diagnostics: &mut crate::error::Diagnostics,
        _prev: &ParsingState<ObservedLang>,
        _new: &ParsingState<ObservedLang>,
        delta: &ParsingStateDelta<ObservedLang>,
    ) -> Result<(), ParseError> {
        if delta.rules.commands.enabled.is_some() {
            seen.push("content".into());
        }
        if delta.rules.comments.enabled.is_some() {
            seen.push("value".into());
        }
        if let Some(rules) = &delta.rules.groups.temporary {
            let open: Vec<_> = rules.iter().map(|rule| &*rule.open).collect();
            seen.push(format!("own {}", open.join("")));
        }
        if let Some(Some(rule)) = &delta.rules.groups.expecting_close {
            seen.push(format!("in {}", rule.open));
        }
        Ok(())
    }
}

/// What a driver observes: the two settings add the derivations that they need, and none
/// where they are off or have no effect.
#[test]
fn a_driver_observes_only_the_derivations_that_are_needed() {
    let pair = |open: &str, close: &str| {
        Arc::new(GroupRule { group_type: 0, open: open.into(), close: close.into() })
    };
    type Parser = KeyValsArgumentParser<ObservedLang>;
    let observe = |declared: bool, value_delta: bool, settings: fn(Parser) -> Parser, input| {
        let mut list: Parser = KeyValsArgumentParser::any_of(
            [pair("[", "]")],
            KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")])),
        )
        .optional()
        .with_standalone_arguments_form(StandaloneArgumentsForm {
            callable_type: 0,
            invocation_syntax: (),
        });
        if value_delta {
            let delta = ParsingStateDelta::new().rules(TokenRulesOverrides {
                comments: CommentOverrides::disable(),
                ..TokenRulesOverrides::default()
            });
            let value = ArgumentSpec::new_unnamed(list.value_parser()).with_state_delta(delta);
            list = list.with_unknown_key_value(Arc::new(value));
        }
        let argument = ArgumentSpec::new_unnamed(settings(list));
        let rules = if declared { vec![pair("{", "}")] } else { vec![] };
        let state = ParsingState::<ObservedLang>::lang_initial()
            .unwrap()
            .derived(&ParsingStateDelta::new().rules(TokenRulesOverrides {
                groups: GroupOverrides {
                    enabled: Some(true),
                    rules: Some(rules),
                    ..GroupOverrides::default()
                },
                ..TokenRulesOverrides::default()
            }))
            .unwrap();
        let source: Arc<Source> = Arc::new(Source::new(input));
        let mut reader = StdTokenReader::new(&source);
        let mut session = ParserSession::new();
        let driver = ObservingDriver;
        let mut cx = ParseContext::new(&mut reader, Arc::new(state), &mut session, &driver);
        argument.parser.parse_argument(&mut cx, &argument).unwrap();
        session.ext.join(", ")
    };
    fn content(list: Parser) -> Parser {
        list.with_content_state_delta(ParsingStateDelta::new().rules(TokenRulesOverrides {
            commands: CommandOverrides::disable(),
            ..TokenRulesOverrides::default()
        }))
    }
    fn option(list: Parser) -> Parser {
        list.without_content_state_delta_in_nested_groups()
    }
    let neither: fn(Parser) -> Parser = |list| list;
    let both: fn(Parser) -> Parser = |list| option(content(list));

    // An absent argument is only probed.
    assert_eq!(observe(true, true, both, "x"), "own [");
    // The language declares the braces, and the value has no delta: for the groups of the
    // value, nothing is derived.
    let input = "[a={b},c{d}=e{f}]";
    let before = "own [, in [, in {, in {, in {";
    for settings in [neither, option] {
        assert_eq!(observe(true, false, settings, input), before);
    }
    for settings in [content, both] {
        assert_eq!(observe(true, false, settings, input), before.replacen("in", "content, in", 1));
    }
    // The delta of a value is applied a second time for its groups, but not for a value
    // without a group.
    let input = "[a={b},c=d]";
    assert_eq!(observe(true, true, neither, input), "own [, in [, value, in {, value");
    assert_eq!(observe(true, true, option, input), "own [, in [, value, in {, value");
    assert_eq!(observe(true, true, content, input), "own [, content, in [, value, in {, value");
    assert_eq!(
        observe(true, true, both, input),
        "own [, content, in [, value, value, in {, value"
    );
    // The groups of a value without delimiters share one state.
    let input = "[c=d{e}{f}]";
    assert_eq!(observe(true, true, content, input), "own [, content, in [, value, in {, in {");
    assert_eq!(
        observe(true, true, both, input),
        "own [, content, in [, value, value, in {, in {"
    );
    // So is the delta that adds the brace pair, where the language does not declare it. The
    // state for the inside of a protected value is derived from the last of these states.
    let input = "[a={b}]";
    assert_eq!(observe(false, false, neither, input), "own [, in [, own [{, own {, in {");
    assert_eq!(
        observe(false, false, both, input),
        "own [, content, in [, own [{, own [{, own {, in {"
    );
}

#[test]
fn an_unclosed_list_under_a_content_delta() {
    let parsers: [fn() -> KeyVals; 2] = [
        || list().with_content_state_delta(characters()),
        || {
            list()
                .with_content_state_delta(characters())
                .without_content_state_delta_in_nested_groups()
        },
    ];
    for (parser, group) in parsers.into_iter().zip([r"{'\n'}", "{n<>}"]) {
        for (input, tree) in [
            (
                r"[\n, b={\n}",
                format!(r"~[(('\n')), (' ' ('b') <'=' {}>)", group.replace('{', "{*")),
            ),
            (r"[a{\n}", format!("~[(('a' {group}))")),
            (r"[k={a}", String::from("~[(('k') <'=' {*'a'}>)")),
        ] {
            let result = check_errors(parser, input, &tree);
            let unclosed = only_diagnostic(&result);
            assert!(unclosed.data().is::<UnclosedGroup>());
            assert_eq!(at(unclosed), "[");
        }
        // A closing delimiter of a group around the list.
        let input = r"{\kv[\n,a{\n}} x";
        let argument = || spec(parser());
        let result = try_parse(&language(Recovery::Tolerant, package(argument())), input).unwrap();
        let kv = result.tree.root().child(0).unwrap().child(0).unwrap();
        assert_eq!(dump_children(kv), format!(r"~[(('\n')), (('a' {group}))"));
        let stray = only_diagnostic(&result);
        let unclosed = stray.data().downcast_ref::<UnclosedGroup>().unwrap();
        assert_eq!(unclosed.found, UnclosedGroupFound::StrayClose);
        let error =
            expect_error(try_parse(&language(Recovery::Strict, package(argument())), input));
        assert_eq!(error.span().range(), stray.span().range());
    }
    // A list whose delta turns groups off still ends at its closing delimiter.
    for (open, close, value_group, form) in list_forms() {
        let parser = || {
            form(Syntax::new(value_group.clone()))
                .with_content_state_delta(group_overrides(GroupOverrides::disable()))
        };
        check(parser, &format!("{open}a,b{close}"), &format!("~{open}(('a')), (('b')){close}"));
    }
}

#[test]
fn a_content_delta_can_make_blank_lines_whitespace() {
    let layout = ParsingStateDelta::new().rules(TokenRulesOverrides {
        paragraphs: ParagraphOverrides::disable(),
        ..TokenRulesOverrides::default()
    });
    let inherits = list().with_content_state_delta(layout);
    let language = |parser: KeyVals| {
        Language::new(
            LatexlikeDriver::new(Recovery::Strict)
                .with_paragraph_break_style(ParagraphBreakStyle::Specials),
            ParsingState::lang_initial_with_packages([package(spec(parser))]).unwrap(),
        )
    };
    let language = language(inherits);
    let result = try_parse(&language, "\\kv[a={b\n\nc}\n\n,\n\nd]").unwrap();
    assert_eq!(
        dump(list_node(&result)),
        "~[(('a') <'=' {*'b\n\nc'}> '\n\n'), ('\n\n' ('d'))]"
    );
    // The paragraph break before the list is still one.
    let error = expect_error(try_parse(&language, "\\kv\n\n[a]"));
    assert!(error.data().is::<MissingMandatoryArgument>());
}

// --- limits and configuration -------------------------------------------------------------------------

#[test]
fn nested_lists_are_counted_by_the_descent_guard() {
    // Every level is a list as the value of the unknown key, so no level runs inside a
    // content loop of another.
    #[derive(Debug)]
    struct Recursive;
    impl ArgumentParser<Latexlike> for Recursive {
        fn parse_argument(
            &self,
            cx: &mut ParseContext<'_, '_, Latexlike>,
            spec: &ArgumentSpec<Latexlike>,
        ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
            let value = Arc::new(ArgumentSpec::new_unnamed(Recursive));
            list().optional().with_unknown_key_value(value).parse_argument(cx, spec)
        }
    }
    let run = |depth: usize, limit: usize| {
        let input = format!(r"\kv{}{}", "[a=".repeat(depth), "]".repeat(depth));
        let language = Language::new(
            LatexlikeDriver::new(Recovery::Tolerant),
            ParsingState::lang_initial_with_packages([package(spec(Recursive))]).unwrap(),
        )
        .with_descent_guard_init(StdDescentGuardInit::depth_limit(limit));
        try_parse(&language, &input)
    };
    assert!(run(20, 40).is_ok());
    let error = expect_error(run(60, 40));
    assert!(error.data().is::<super::DescentLimitExceeded>(), "{error}");
}

#[test]
fn misconfigurations_are_implementation_errors() {
    let value = || spec(MarkerArgumentParser::new("*"));
    let no_form = |syntax| KeyVals::any_of([pair("[", "]")], syntax);
    for (parser, detail) in [
        (list().with_key("a", value()).with_key("a", value()), "the key ‘a’ is given twice"),
        (list_with(Syntax { entry_separator: '=', ..syntax() }), "may not both be ‘=’"),
        (list_with(Syntax { entry_separator: ' ', ..syntax() }), "whitespace"),
        (list_with(Syntax { key_value_separator: Some('\n'), ..syntax() }), "whitespace"),
        (no_form(syntax()), "with_standalone_arguments_form"),
        (KeyVals::any_of([], syntax()), "‘KeyValsArgumentParser::any_of’"),
        (list_with(Syntax::new(ValueGroup::Rules(vec![]))), "‘KeyValsValueGroup::Rules’"),
    ] {
        // Reported although the argument would be absent.
        let argument = spec(parser.optional());
        for recovery in [Recovery::Strict, Recovery::Tolerant] {
            let language = language(recovery, package(Arc::clone(&argument)));
            let error = expect_error(try_parse(&language, r"\kv x"));
            let condition = error.data().downcast_ref::<ImplementationError>().unwrap();
            assert_eq!(condition.kind, ImplementationErrorKind::MisconfiguredParser);
            assert!(condition.detail.contains(detail), "{}", condition.detail);
        }
    }
    // Without values, neither the form nor the brace pair is needed.
    let bare = || {
        no_form(Syntax {
            key_value_separator: None,
            ..Syntax::new(ValueGroup::Rules(vec![]))
        })
    };
    check(bare, "[a,b]", "~[(('a')), (('b'))]");
}

/// What is wrong with the answers of [`FaultyDriver`].
#[derive(Debug, Clone, Copy)]
enum DriverFault {
    /// The nodes parser names a node condition that was not asked for.
    NodeCondition,
    /// The nodes parser always names a token condition, whether or not one matched, with the
    /// position before the token as the one past it.
    TokenCondition,
    /// The nodes parser names a token condition where none matched.
    UnmatchedTokenCondition,
    /// The nodes parser names the position before a matched `,` as the one past it.
    EntrySeparatorEnd,
    /// The nodes parser returns a state delta.
    Delta,
    /// The content of a paragraph break is a span outside the source.
    ParagraphBreakSpan,
}

#[derive(Debug, Clone, Copy)]
struct FaultyDriver(DriverFault);

#[derive(Debug, Clone, Copy)]
struct FaultyLang;
impl Lang for FaultyLang {
    type Features = crate::state::AllLangFeatures;
    type GroupTypeId = u32;
    type CallableTypeId = u32;
    type ModeId = ();
    type StateExt = ();
    type Event = ();
    type SessionExt = ();
    type SourceOrigin = Option<String>;
    type Tokenization = crate::token::StdTokenization;
    type NodeExts = ();
    type InvocationSyntax = ();
    type Driver = FaultyDriver;
    fn make_node_ext(
        _kind: &NodeKind<Self>,
        _span: &SourceSpan,
        _state: &Arc<ParsingState<Self>>,
        _children: crate::node::StagedChildren<'_, Self>,
    ) -> Result<(), crate::node::NodeBuildError> {
        Ok(())
    }
}

/// The standard nodes parser, with the wrong answers that are its own.
struct FaultyNodesParser<'p> {
    fault: DriverFault,
    inner: NodesParser<'p, FaultyLang>,
}

impl ConstructParser<FaultyLang> for FaultyNodesParser<'_> {
    type Output = NodesOutcome<FaultyLang>;
    fn parse(
        &mut self,
        cx: &mut ParseContext<'_, '_, FaultyLang>,
    ) -> ConstructParserResult<
        FaultyLang,
        (Self::Output, Option<alloc::boxed::Box<ParsingStateDelta<FaultyLang>>>),
    > {
        let (mut outcome, _) = self.inner.parse(cx)?;
        let mut delta = None;
        match self.fault {
            DriverFault::NodeCondition => outcome.stop = StopCause::NodeCondition,
            DriverFault::TokenCondition => {
                outcome.stop = StopCause::TokenCondition {
                    span: cx.here(),
                    after: cx.tokens.position_here(),
                };
            }
            DriverFault::UnmatchedTokenCondition => {
                if !matches!(outcome.stop, StopCause::TokenCondition { .. }) {
                    outcome.stop = StopCause::TokenCondition {
                        span: cx.here(),
                        after: cx.tokens.position_here(),
                    };
                }
            }
            DriverFault::EntrySeparatorEnd => {
                if let StopCause::TokenCondition { span, after } = &mut outcome.stop {
                    if span.content() == "," {
                        *after = cx.tokens.position_here();
                    }
                }
            }
            DriverFault::Delta => delta = Some(alloc::boxed::Box::new(ParsingStateDelta::new())),
            DriverFault::ParagraphBreakSpan => {}
        }
        Ok((outcome, delta))
    }
}

impl ParseDriver<FaultyLang> for FaultyDriver {
    fn recovery(&self) -> Recovery {
        Recovery::Tolerant
    }
    fn make_nodes_parser<'p>(
        &'p self,
        stop: StopSpec<'p, FaultyLang>,
        child_states: ChildStateSpec<'p, FaultyLang>,
    ) -> Result<
        alloc::boxed::Box<
            dyn ConstructParser<FaultyLang, Output = NodesOutcome<FaultyLang>> + 'p,
        >,
        ParseError,
    > {
        let inner = NodesParser::new(stop).with_child_states(child_states);
        Ok(alloc::boxed::Box::new(FaultyNodesParser { fault: self.0, inner }))
    }
    fn make_paragraph_break_node(
        &self,
        _state: &ParsingState<FaultyLang>,
        break_span: &SourceSpan,
    ) -> NodeKind<FaultyLang> {
        let end = match self.0 {
            DriverFault::ParagraphBreakSpan => break_span.end() + 1000,
            _ => break_span.end(),
        };
        NodeKind::chars(TextContent::Spanned(Span::new(break_span.start(), end)))
    }
}

#[test]
fn wrong_answers_of_a_driver_are_implementation_errors() {
    let pair = |open: &str, close: &str| {
        Arc::new(GroupRule { group_type: 0, open: open.into(), close: close.into() })
    };
    let argument: ArgumentSpec<FaultyLang> = ArgumentSpec::new_unnamed(
        KeyValsArgumentParser::any_of(
            [pair("[", "]")],
            KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")])),
        )
        .with_standalone_arguments_form(StandaloneArgumentsForm {
            callable_type: 0,
            invocation_syntax: (),
        }),
    );
    for (fault, input, kind) in [
        (DriverFault::NodeCondition, "[a]", ImplementationErrorKind::InvalidStopCause),
        // No condition matched: in a key, and after a value.
        (DriverFault::TokenCondition, "[a]", ImplementationErrorKind::InvalidStopCause),
        (
            DriverFault::UnmatchedTokenCondition,
            "[a={b}]",
            ImplementationErrorKind::InvalidStopCause,
        ),
        // A separator without an end past it: after a key, and after a value. The list parser
        // must not read the same separator forever.
        (DriverFault::EntrySeparatorEnd, "[a,b]", ImplementationErrorKind::InvalidStopCause),
        (DriverFault::EntrySeparatorEnd, "[a={b},c]", ImplementationErrorKind::InvalidStopCause),
        (DriverFault::TokenCondition, "[a={b}]", ImplementationErrorKind::InvalidStopCause),
        (DriverFault::Delta, "[a]", ImplementationErrorKind::UnexpectedStateDelta),
        // In a key, before a value and after a value.
        (DriverFault::ParagraphBreakSpan, "[a\n\nb]", ImplementationErrorKind::NodeBuildFailed),
        (DriverFault::ParagraphBreakSpan, "[a=\n\nb]", ImplementationErrorKind::NodeBuildFailed),
        (DriverFault::ParagraphBreakSpan, "[a={b}\n\n]", ImplementationErrorKind::NodeBuildFailed),
    ] {
        let state = ParsingState::<FaultyLang>::lang_initial().unwrap();
        let state = state
            .derived(&ParsingStateDelta::new().rules(TokenRulesOverrides {
                groups: GroupOverrides { enabled: Some(true), ..GroupOverrides::default() },
                whitespace: WhitespaceOverrides { enabled: Some(true), chars: Some(" \n".into()) },
                paragraphs: ParagraphOverrides { enabled: Some(true) },
                ..TokenRulesOverrides::default()
            }))
            .unwrap();
        let source: Arc<Source> = Arc::new(Source::new(input));
        let mut reader = StdTokenReader::new(&source);
        let mut session = ParserSession::new();
        let driver = FaultyDriver(fault);
        let mut cx = ParseContext::new(&mut reader, Arc::new(state), &mut session, &driver);
        let error = argument.parser.parse_argument(&mut cx, &argument).err().unwrap();
        let condition = error.data().downcast_ref::<ImplementationError>().unwrap();
        assert_eq!(condition.kind, kind, "{fault:?}, {input:?}: {error}");
    }
}
