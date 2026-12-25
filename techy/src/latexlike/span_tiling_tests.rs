//! Preset-side parse tests for a language whose reader serves one parse from **several
//! sources** — a member of the latexlike family declaring
//! [`Lang::OBEYS_SPAN_TILING`](crate::core::Lang::OBEYS_SPAN_TILING) `= false`.
//!
//! [`RelaxedScriptedLatexlike`] is the demonstration the plan's rule R7 asks for: the
//! preset's parsers, driver, specs and node-ext types are generic over the family, so
//! they serve a member over a *custom tokenization*
//! ([`ScriptedTokenization`](crate::token::ScriptedTokenization), the multi-source test
//! reader) unchanged. Nothing in the preset had to be relaxed to instantiate it.
//!
//! The scripts are written as in `constructs::span_tiling_tests`: segments in stream
//! order, each a source and a byte range of it, with a **seam** wherever the next token
//! comes from a different source than the previous one. `Language::parse` is not the
//! route here — a script is runtime data and
//! [`Tokenization::make_token_reader`](crate::core::token::Tokenization::make_token_reader)
//! sees only a source — so the tests build the reader and run the preset's content loop
//! through a [`ParseContext`], exactly as the two-reader agreement suites drive parsers.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;

use crate::constructs::{
    InvalidReferenceReason, InvalidSourceReferenceArgument, KeyValsArgumentParser,
    KeyValsSyntax, KeyValsValueGroup, NodesParser, ParseContext, StopSpec,
    UnexpectedContentAfterValue,
};
use crate::engine::{Language, ParseResult, ParserSession};
use crate::error::{DiagnosticInfo, ParseError, Recovery};
use crate::extract::{content_as_chars, keyvals_argument, KeyValsArgument};
use crate::node::{NodeKind, NodeRef};
use crate::recompose::TreeRecomposer;
use crate::scopes::Package;
use crate::source::{MapResolver, Source, TextContent};
use crate::spec::ArgumentSpec;
use crate::state::{Lang, ParsingState};
use crate::token::ScriptedReader;

use super::test_support::{RelaxedLatexlike, RelaxedScriptedLatexlike};
use super::{
    check_latexlike_tree_invariants, source_recomposer, standalone_arguments_form, CallableType,
    GroupType, Latexlike, LatexlikeDriver, MacroSpec,
};

/// A primary source.
fn source(content: &str) -> Arc<Source> {
    Arc::new(Source::new(content))
}

/// One segment of a script, as the tests write them.
type Segment<'s> = (&'s Arc<Source>, Range<usize>);

/// The seed state of [`RelaxedScriptedLatexlike`] with `package` pushed innermost.
fn seed(
    package: Package<RelaxedScriptedLatexlike>,
) -> Arc<ParsingState<RelaxedScriptedLatexlike>> {
    Arc::new(ParsingState::lang_initial_with_packages([Arc::new(package)]).expect("seed state"))
}

/// Run the preset's content loop over the scripted stream of `segments` under `state`,
/// stage the nodes under a root `List` spanning what the reader describes for the whole
/// parse, freeze, and run both tree oracles — the all-trees law and the preset's
/// span-tiling oracle, which for this language runs the all-trees law and stops there
/// (plan test **T10**).
fn run_script(
    state: &Arc<ParsingState<RelaxedScriptedLatexlike>>,
    segments: &[Segment<'_>],
    recovery: Recovery,
) -> Result<ParseResult<RelaxedScriptedLatexlike>, ParseError> {
    run_script_with(state, segments, LatexlikeDriver::new(recovery))
}

/// [`run_script`] with a driver the caller configured (an `\input` source resolver).
fn run_script_with(
    state: &Arc<ParsingState<RelaxedScriptedLatexlike>>,
    segments: &[Segment<'_>],
    driver: LatexlikeDriver<RelaxedScriptedLatexlike>,
) -> Result<ParseResult<RelaxedScriptedLatexlike>, ParseError> {
    let mut reader = ScriptedReader::<RelaxedScriptedLatexlike>::new(segments, state);
    let mut session = ParserSession::new();
    let (nodes, root_span) = {
        let mut cx = ParseContext::new(&mut reader, Arc::clone(state), &mut session, &driver);
        let begin = cx.tokens.position_here();
        let mut parser = NodesParser::new(StopSpec::none());
        let (outcome, delta) = crate::constructs::ConstructParser::parse(&mut parser, &mut cx)?;
        assert!(delta.is_none(), "a nodes parser reports no pass-through delta");
        let end = cx.tokens.position_here();
        let root_span = cx.source_span_within(&begin, &end)?;
        (outcome.nodes, root_span)
    };
    let kind = NodeKind::list();
    // The root's node ext, minted through the language's own hook exactly as
    // `ParseContext::stage_node` would (`()` for this language, hence no binding).
    RelaxedScriptedLatexlike::make_node_ext(
        &kind,
        &root_span,
        state,
        session.builder.staged_children(&nodes),
    )
    .expect("mint the root's node ext");
    let root = session
        .builder
        .add(kind, root_span, Arc::clone(state), nodes, (), ())
        .expect("stage the root list");
    let result = session.finish(root).expect("freeze the tree");
    crate::node::validate_tree(&result.tree).expect("the all-trees law holds");
    check_latexlike_tree_invariants(&result.tree);
    Ok(result)
}

/// Re-emit a tree through the preset's source recomposer — "as stored", which for this
/// language is the only thing re-emission can mean (no byte equality with any source is
/// claimed).
fn reemit(result: &ParseResult<RelaxedScriptedLatexlike>) -> String {
    TreeRecomposer::new(&mut source_recomposer::<RelaxedScriptedLatexlike>())
        .recompose(&result.tree, ())
        .expect("the preset re-emits the tree")
}

/// The `List` node of an environment's body slot, and its content nodes.
fn body_nodes<'t>(
    environment: NodeRef<'t, RelaxedScriptedLatexlike>,
) -> Vec<NodeRef<'t, RelaxedScriptedLatexlike>> {
    environment
        .body()
        .expect("the environment has a body slot")
        .iter()
        .collect()
}

/// A package defining `itemize` as a no-argument environment.
fn itemize_package() -> Package<RelaxedScriptedLatexlike> {
    let mut package = Package::new("relaxed-scripted-envs");
    package
        .define_environment("itemize", core::iter::empty::<&str>())
        .expect("no argument codes");
    package
}

// --- T4: an environment whose scaffolding and body lie in different sources -----------

#[test]
fn an_environment_spanning_seams_is_built_and_reemitted_as_stored() {
    // `A[0..15]` = `"\\begin{itemize}"`, `B[0..4]` = `"body"`, `A[15..28]` =
    // `"\\end{itemize}"` — the plan's script: the scaffolding in one source, the body
    // in another.
    let a = source("\\begin{itemize}\\end{itemize}");
    let b = source("body");
    let state = seed(itemize_package());
    let result = run_script(&state, &[(&a, 0..15), (&b, 0..4), (&a, 15..28)], Recovery::Strict)
        .expect("the parse runs");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    let root = result.tree.root();
    assert_eq!(root.children().len(), 1);
    let environment = root.child(0).expect("the environment node");
    assert_eq!(environment.name(), Some("itemize"));
    assert_eq!(environment.environment_name(), Some("itemize"));
    // The node's span is what the reader described for the whole invocation: the
    // scaffolding's source, from the trigger to where the stream left that source.
    assert!(Arc::ptr_eq(environment.span().source(), &a));
    assert_eq!(environment.span().range(), 0..28);

    // The body's content crossed two seams, so it is recorded as the text read.
    let body = body_nodes(environment);
    assert_eq!(body.len(), 1);
    match body[0].kind() {
        NodeKind::Chars { content: TextContent::Owned(text) } => assert_eq!(&text[..], "body"),
        other => panic!("expected owned body content, found {other:?}"),
    }
    assert_eq!(body[0].chars(), Some("body"));
    assert!(Arc::ptr_eq(body[0].span().source(), &b));
    assert_eq!(body[0].span().range(), 0..4);

    // Both scaffolding sides lie in the node's own source, so the node-data rule keeps
    // them span-backed — the same rule, the other arm from the test below.
    let side = |side: &super::StdEnvironmentSideSyntax<RelaxedScriptedLatexlike>| {
        assert!(
            matches!(side.command_word, TextContent::Spanned(_)),
            "the command word lies in the node's own source: {:?}",
            side.command_word
        );
    };
    let syntax = environment_syntax(&environment);
    side(&syntax.begin);
    side(syntax.end.as_ref().expect("the terminator was consumed"));

    // Re-emission reads the recorded payloads only: the scaffolding as recorded, the
    // body as stored.
    assert_eq!(reemit(&result), "\\begin{itemize}body\\end{itemize}");
}

#[test]
fn an_environment_terminator_from_another_source_is_recorded_as_text() {
    // `A[0..15]` = `"\\begin{itemize}"`, `B[0..17]` = `"body\\end{itemize}"`: the
    // node's span is described in `A`, so the terminator's spelling facts — which lie
    // in `B` — cannot be span-backed. The node-data rule records them as text, and
    // re-emission is unaffected.
    let a = source("\\begin{itemize}");
    let b = source("body\\end{itemize}");
    let state = seed(itemize_package());
    let result = run_script(&state, &[(&a, 0..15), (&b, 0..17)], Recovery::Strict)
        .expect("the parse runs");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    let environment = result.tree.root().child(0).expect("the environment node");
    assert!(Arc::ptr_eq(environment.span().source(), &a));
    assert_eq!(environment.span().range(), 0..15);

    let syntax = environment_syntax(&environment);
    let end = syntax.end.as_ref().expect("the terminator was consumed");
    match &end.command_word {
        TextContent::Owned(word) => assert_eq!(&word[..], "end"),
        other => panic!("the terminator comes from another source: {other:?}"),
    }
    assert_eq!(reemit(&result), "\\begin{itemize}body\\end{itemize}");
}

#[test]
fn an_environment_name_read_across_a_seam_resolves_the_environment() {
    // `A[0..7]` = `"\\begin{"`, `B[0..7]` = `"itemize"`, `A[7..22]` =
    // `"}x\\end{itemize}"`: the name group's delimiters and its characters lie in two
    // sources, so the span the reader describes for the name is not the name. The
    // parser reads the characters as it consumes them, which is what the lookup, the
    // node's `name` and the diagnostics see.
    let a = source("\\begin{}x\\end{itemize}");
    let b = source("itemize");
    let state = seed(itemize_package());
    let result = run_script(&state, &[(&a, 0..7), (&b, 0..7), (&a, 7..22)], Recovery::Tolerant)
        .expect("the parse runs");
    assert!(
        result.diagnostics.is_empty(),
        "the lookup found the environment: {:?}",
        result.diagnostics
    );

    let environment = result.tree.root().child(0).expect("the environment node");
    assert_eq!(environment.name(), Some("itemize"));
    let body = body_nodes(environment);
    assert_eq!(body.len(), 1);
    assert_eq!(body[0].chars(), Some("x"));
    assert_eq!(reemit(&result), "\\begin{itemize}x\\end{itemize}");
}

/// The environment record of a `Callable` node built by the preset.
fn environment_syntax<'t>(
    node: &NodeRef<'t, RelaxedScriptedLatexlike>,
) -> &'t super::StdEnvironmentSyntax<RelaxedScriptedLatexlike> {
    match &node.callable().expect("a callable node").invocation_syntax {
        super::InvocationSyntaxData::Environment(env) => env,
        other => panic!("expected an environment payload, found {other:?}"),
    }
}

// --- T8: the macro post-space payload --------------------------------------------------

#[test]
fn a_macro_post_space_is_recorded_as_text_where_the_language_does_not_obey_tiling() {
    // `B[0..1]` = `"y"`, `A[0..6]` = `"\\foo z"`: the trigger arrives after a seam,
    // and its syntactic post-space is a reader answer recorded *before* the node's span
    // is known — so it cannot go through the node-data rule, and the text is what is
    // recorded.
    let a = source("\\foo z");
    let b = source("y");
    let mut package = Package::new("relaxed-scripted-macros");
    package.define_macro("foo", core::iter::empty::<&str>()).expect("no argument codes");
    let state = seed(package);
    let result = run_script(&state, &[(&b, 0..1), (&a, 0..6)], Recovery::Strict)
        .expect("the parse runs");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    let root = result.tree.root();
    let shapes: Vec<String> = root.children().iter().map(|node| node.summary()).collect();
    assert_eq!(shapes, ["chars(y)", "Macro(foo)", "chars(z)"], "{shapes:?}");

    let macro_node = root.child(1).expect("the macro node");
    assert!(Arc::ptr_eq(macro_node.span().source(), &a));
    assert_eq!(macro_node.span().range(), 0..5);
    match &macro_node.callable().expect("a callable node").invocation_syntax {
        super::InvocationSyntaxData::Macro { escape_char, post_space } => {
            assert_eq!(*escape_char, '\\');
            match post_space {
                TextContent::Owned(text) => assert_eq!(&text[..], " "),
                other => panic!("expected owned post-space, found {other:?}"),
            }
        }
        other => panic!("expected a macro payload, found {other:?}"),
    }
    assert_eq!(reemit(&result), "y\\foo z");
}

// --- the `\input` reference, read across a seam ---------------------------------------

/// A package defining `\input` under the shipped registration recipe.
fn input_package() -> Package<RelaxedScriptedLatexlike> {
    let mut package = Package::new("relaxed-scripted-inputs");
    package.insert(
        CallableType::Macro,
        "input",
        super::input_macro_spec::<RelaxedScriptedLatexlike>(false, super::BodyMarker::not_body()),
    );
    package
}

/// A driver resolving `chap.tex` to `content`.
fn resolving_driver(content: &str) -> LatexlikeDriver<RelaxedScriptedLatexlike> {
    let mut resolver = MapResolver::new();
    resolver.insert("chap.tex", content);
    LatexlikeDriver::new(Recovery::Tolerant)
        .with_source_resolver(resolver.with_reference_as_origin())
}

#[test]
fn an_input_reference_read_across_seams_resolves() {
    // `A[0..7]` = `"\\input{"`, `B[0..8]` = `"chap.tex"`, `A[7..8]` = `"}"`. The
    // reference drives source resolution, so it must be exact: `\input` reads it out of
    // the staged argument's own node data (chars payloads), never off the span the
    // reader described for the stretch — which here covers `B` alone while the
    // invocation's span lies in `A`.
    let a = source("\\input{}");
    let b = source("chap.tex");
    let state = seed(input_package());
    let result = run_script_with(
        &state,
        &[(&a, 0..7), (&b, 0..8), (&a, 7..8)],
        resolving_driver("included"),
    )
    .expect("the parse runs");
    assert!(
        result.diagnostics.is_empty(),
        "the reference resolved: {:?}",
        result.diagnostics
    );

    let input = result.tree.root().child(0).expect("the input node");
    assert_eq!(input.name(), Some("input"));
    let reference: Vec<_> = input
        .argument_content_nodes_named("reference")
        .expect("a named argument")
        .expect("the argument is provided")
        .iter()
        .collect();
    assert_eq!(reference.len(), 1);
    match reference[0].kind() {
        NodeKind::Chars { content: TextContent::Owned(text) } => {
            assert_eq!(&text[..], "chap.tex")
        }
        other => panic!("expected owned reference content, found {other:?}"),
    }

    // A source *was* attached — which is the proof that the reference the parser read
    // is the one the resolver knows. Its content parses empty here: the attached
    // sub-parse builds its reader through the language's own tokenization, and a
    // scripted tokenization has no script to give it (documented on
    // `ScriptedTokenization`).
    let slots = input.slots().expect("a callable node");
    assert_eq!(slots.len(), 1, "the resolved source was attached");
    assert_eq!(slots.get(0).expect("the attached slot").name(), Some("attached"));
}

#[test]
fn an_input_reference_that_is_not_plain_characters_is_an_invalid_reference_argument() {
    // The reference read answers from node data alone: content that is not plain
    // characters (here a protective group, `\input{{chap.tex}}`) carries no such text,
    // so no reference is read — and that is an error in the document, diagnosed as
    // `InvalidSourceReferenceArgument` at the argument's own span. Nothing is resolved
    // and nothing is attached.
    let a = source("\\input{{chap.tex}}");
    let state = seed(input_package());
    let result = run_script_with(&state, &[(&a, 0..18)], resolving_driver("included"))
        .expect("the parse runs");

    let input = result.tree.root().child(0).expect("the input node");
    assert_eq!(input.name(), Some("input"));
    let reference: Vec<_> = input
        .argument_content_nodes_named("reference")
        .expect("a named argument")
        .expect("the argument is provided")
        .iter()
        .collect();
    assert_eq!(reference.len(), 1);
    assert!(reference[0].is_group(), "the content is a group, not characters");

    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    let diagnostic = result.diagnostics.iter().next().expect("the diagnostic");
    assert_eq!(diagnostic.identifier(), InvalidSourceReferenceArgument::IDENTIFIER);
    let condition = diagnostic
        .data()
        .downcast_ref::<InvalidSourceReferenceArgument>()
        .expect("the condition type");
    assert_eq!(condition.reason, InvalidReferenceReason::NotPlainCharacters);
    // Anchored at the argument, delimiters included — `{{chap.tex}}`.
    assert_eq!(diagnostic.span().range(), 6..18);
    assert!(Arc::ptr_eq(diagnostic.span().source(), &a));

    assert!(
        input.slots().expect("a callable node").is_empty(),
        "no source is attached when the reference cannot be read"
    );
}

// --- a key-value list across seams ---------------------------------------------------------

/// The package that declares `\kv` with a mandatory key-value list in braces, for one member
/// of the latexlike family.
macro_rules! keyvals_package {
    ($language:ty) => {{
        let syntax = KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content));
        let list = KeyValsArgumentParser::new(GroupType::Content, syntax)
            .with_standalone_arguments_form(standalone_arguments_form());
        let mut package: Package<$language> = Package::new("keyvals");
        package.insert(
            CallableType::Macro,
            "kv",
            Arc::new(MacroSpec::new(alloc::vec![Arc::new(ArgumentSpec::new(list, "list"))])),
        );
        package
    }};
}

#[test]
fn a_keyvals_list_across_seams_is_reemitted_as_stored() {
    // Seams inside a key, inside a value, and around separators:
    // `\kv{ ke` + `y` + ` =` + ` a` + ` b ,` + `z` + `={q}` + ` !}`.
    let a = source(r"\kv{ ke = b ,={q}");
    let b = source("y a z !}");
    let state = seed(keyvals_package!(RelaxedScriptedLatexlike));
    let segments = [
        (&a, 0..7), (&b, 0..1), (&a, 7..9), (&b, 1..3), (&a, 9..13), (&b, 4..5), (&a, 13..17),
        (&b, 5..8),
    ];
    let result = run_script(&state, &segments, Recovery::Tolerant).expect("the parse runs");
    assert_eq!(reemit(&result), r"\kv{ key = a b ,z={q} !}");
    assert!(run_script(&state, &segments, Recovery::Strict).is_err());

    let kv = result.tree.root().child(0).expect("the list's callable");
    let list = kv.child(0).expect("the list node");
    assert_eq!(kv.argument_content_nodes(0).expect("the argument is provided").len(), 2);
    assert_eq!(list.group_type(), None);
    assert_eq!(list.group_delimiters(), Some(("{", "}")));
    let texts = |node: NodeRef<'_, RelaxedScriptedLatexlike>| -> Vec<Option<String>> {
        node.children().iter().map(|n| n.chars().map(String::from)).collect()
    };
    let chars = |text: &str| Some(String::from(text));
    // The whitespace cut off the key `key` and off the value `a b` is a node of its own.
    let entry = list.child(0).expect("the first entry");
    assert_eq!(entry.group_delimiters(), Some(("", ",")));
    // The separators are recorded as text of their own, not as a place in one of the sources.
    let close = &entry.group().expect("an entry is a group").close;
    assert!(matches!(close, TextContent::Owned(_)), "{close:?}");
    assert_eq!(texts(entry), [chars(" "), None, None]);
    assert_eq!(texts(entry.child(1).expect("the key")), [chars("key")]);
    let value = entry.child(2).expect("the value");
    assert_eq!(
        texts(value),
        [chars(" "), chars("="), chars(" "), chars("a b"), chars(" ")]
    );
    let value_content = value.argument_content_nodes(0).expect("the value is provided");
    assert_eq!(value_content.len(), 1);
    assert_eq!(value_content.get(0).and_then(|node| node.chars()), Some("a b"));

    let entry = list.child(1).expect("the second entry");
    assert_eq!(entry.group_delimiters(), Some(("", "")));
    assert_eq!(texts(entry), [None, None, chars(" !")]);
    assert_eq!(texts(entry.child(1).expect("the value")), [chars("="), None]);
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    let diagnostic = result.diagnostics.iter().next().expect("the diagnostic");
    assert!(diagnostic.data().is::<UnexpectedContentAfterValue>());
    assert_eq!(diagnostic.span().content(), "!");

    // The reader goes by the recorded text and structure, not by the spans.
    let Ok(Some(KeyValsArgument::List(list))) = keyvals_argument(kv, 0) else {
        panic!("the argument reads as a list")
    };
    assert_eq!(list.len(), 2);
    for (key, content) in [("key", "a b"), ("z", "q")] {
        let value = list.get(key).and_then(|entry| entry.value()).expect("the value");
        let nodes = value.content().expect("the value is provided");
        assert_eq!(content_as_chars(nodes).as_deref(), Ok(content), "{key}");
    }
}

/// A tree as text, with the class and the delimiters of every group and the content of every
/// argument. It says nothing of spans.
fn structure<L: Lang>(node: NodeRef<'_, L>) -> String {
    let children: Vec<String> = node.children().iter().map(structure).collect();
    let content = node.argument_content_nodes(0).map(|content| {
        content.iter().map(structure).collect::<Vec<_>>().join(" ")
    });
    let children = children.join(" ");
    match node.kind() {
        NodeKind::Chars { .. } => alloc::format!("{:?}", node.chars()),
        NodeKind::Group(data) => {
            alloc::format!("{:?}{:?}({children})", data.group_type, node.group_delimiters())
        }
        NodeKind::Callable(data) => {
            alloc::format!("{:?}<{children}>{content:?}", data.name)
        }
        _ => alloc::format!("{}({children})", node.summary()),
    }
}

/// A language without span tiling records the same structure as the preset, from the same
/// source, and its separators as text of their own.
#[test]
fn a_keyvals_list_has_the_same_structure_without_span_tiling() {
    const PIECES: [&str; 14] = [
        ",", ",", "=", "=", " ", "\n", "%c\n", "a", "é", "\u{a0}", "{a,b=}", "{}", r"\kv{x= y ,}",
        r"\kv{",
    ];
    macro_rules! language {
        ($language:ty) => {{
            let packages = [keyvals_package!($language)];
            let seed = ParsingState::lang_initial_with_packages(packages).expect("seed state");
            Language::<$language>::new(LatexlikeDriver::new(Recovery::Tolerant), seed)
        }};
    }
    let (tiled, untiled) = (language!(Latexlike), language!(RelaxedLatexlike));
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut below = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 16) as usize % n
    };
    let mut separators = 0;
    for _ in 0..1000 {
        let body: String = (0..below(10)).map(|_| PIECES[below(PIECES.len())]).collect();
        let input = alloc::format!(r"\kv{{{body}}}");
        let expected = tiled.parse(&*input).expect("a tolerant parse");
        let result = untiled.parse(&*input).expect("a tolerant parse");
        crate::node::validate_tree(&result.tree).expect("the all-trees law holds");
        assert_eq!(structure(result.tree.root()), structure(expected.tree.root()), "{input:?}");
        let text: String = TreeRecomposer::new(&mut source_recomposer())
            .recompose(&result.tree, ())
            .expect("the preset re-emits the tree");
        assert_eq!(text, input);
        let found: Vec<_> = result.diagnostics.iter().map(|d| d.to_string()).collect();
        let expected: Vec<_> = expected.diagnostics.iter().map(|d| d.to_string()).collect();
        assert_eq!(found, expected, "{input:?}");
        for node in result.tree.root().descendants() {
            // The closing delimiter of an entry, and the key-value separator of a value.
            let separator = match node.kind() {
                NodeKind::Group(data) if node.group_delimiters() == Some(("", ",")) => &data.close,
                NodeKind::Chars { content }
                    if node.chars() == Some("=")
                        && node.parent().and_then(|parent| parent.name()) == Some("") =>
                {
                    content
                }
                _ => continue,
            };
            assert!(matches!(separator, TextContent::Owned(_)), "{input:?}: {separator:?}");
            separators += 1;
        }
    }
    assert!(separators > 1000, "{separators}");
}
