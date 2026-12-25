//! The standard [`ArgumentParser`] implementations and the helpers they share.
//!
//! Each parser accepts one shape of source syntax at the position that follows a
//! callable's trigger:
//!
//! | parser | accepts | when it is not there |
//! |---|---|---|
//! | [`GroupArgumentParser`] | a delimited group — `{…}`, or the pair it was configured with, say `(…)` — with a single-expression fallback (`\frac12`) that is on for a group class and off for a configured pair | reports a missing mandatory argument |
//! | [`OptionalGroupArgumentParser`] | a delimited group whose delimiter pair is minted for this argument, typically `[…]` | absent, silently |
//! | [`MarkerArgumentParser`] | a literal marker, such as the `*` of `\section*` | absent, silently |
//! | [`ExpressionParser`] | exactly one node: a group, a whole callable invocation, or a single character | reports that an expression was expected |
//! | [`KeyValsArgumentParser`](super::KeyValsArgumentParser) | a delimited list of keys and values, such as `[width=5cm, draft]` | reports a missing mandatory argument, or absent, silently, if configured as optional |
//!
//! No delimiter spelling is built into these parsers: `{…}` and `[…]` are what the
//! latexlike preset configures them with, and any group class or delimiter pair works
//! the same way. Delimited verbatim arguments (`\verb|…|`) have their own parser,
//! [`VerbatimArgumentParser`](super::VerbatimArgumentParser).
//!
//! The latexlike argument codes select most of these parsers: `"m"` and `"{"` build a
//! [`GroupArgumentParser`], `"o"` and `"["` an [`OptionalGroupArgumentParser`], `"s"`
//! and `"*"` a [`MarkerArgumentParser`], `"r()"` a [`GroupArgumentParser`] delimited by
//! `(`…`)`. The complete code table is on
//! [`argument_specs`](crate::latexlike::argument_specs), and the guide introduces it
//! under [argument codes](crate::guide::specs#argument-codes). Constructing a parser
//! directly and attaching it to an [`ArgumentSpec`] is always available, and is how the
//! settings that no code selects — such as the adjacency requirement below — are
//! reached.
//!
//! # The argument's region
//!
//! An argument parser owns the entire region of its argument, the whitespace and
//! comments that precede it included: it scans them itself with
//! [`scan_argument_noise`] and stages them as ordinary nodes ahead of the argument's
//! syntax. The scan runs under the argument's own parsing state — the caller,
//! [`StdInvocationParser`](super::StdInvocationParser), has already applied the
//! [`ArgumentSpec::parsing_state_delta`] on top of the invocation's base state — so the
//! argument's own rules decide what counts as whitespace or a comment.
//!
//! Which of the staged nodes are the argument's *content* is decided as the argument is
//! parsed ([`ContentNodes`]). Where a group's delimiters are argument syntax, the
//! content is the group's children; where the argument is a single node — the `1` of
//! `\frac 1 2`, a `*` marker — that node is itself the content.
//!
//! A literal marker is the spec's own syntax, and is matched against the raw characters
//! of the source rather than against the tokens of the argument's state: the parsers
//! that read one — [`MarkerArgumentParser`] and the embellishments parser — probe it
//! under the state [`marker_scan_state_delta`] derives, where no specials trigger, group
//! delimiter or command escape can claim a marker character. The leading scan still
//! runs first, under the argument's state, so a comment ahead of a marker is noise.
//!
//! # Requiring an adjacent argument
//!
//! Because the leading scan is the parser's own step, a parser can decline it. The
//! group parsers' [`require_adjacent`](GroupArgumentParser::require_adjacent) opt-in
//! ([`OptionalGroupArgumentParser::require_adjacent`] for the optional flavor) replaces
//! the scan with [`peek_adjacent_argument`], which accepts the argument only when
//! nothing — no whitespace, no comment — separates it from what precedes (pylatexenc's
//! `allow_pre_space=False`). This is a setting on the parser rather than a parsing-state
//! delta because a delta governs the whole argument, contents included, while adjacency
//! constrains the argument's leading edge alone.
//!
//! # What "absent" means
//!
//! An absent argument consumes nothing. The reader is repositioned to where the leading
//! scan started, so the whitespace and comments it probed are parsed again as content of
//! the enclosing construct, and the nodes the parser staged speculatively are never
//! claimed (the tree builder drops them). An absent optional argument probed just before
//! a present mandatory one therefore scans the same whitespace twice, which is intended.
//!
//! # What is diagnosed here
//!
//! A missing *mandatory* argument is diagnosed at the position where it was expected:
//! under tolerant recovery a [`MissingMandatoryArgument`] diagnostic is recorded and the
//! argument is reported absent; under strict recovery the parse aborts. A missing
//! optional argument or marker is silent. An unresolvable command in expression position
//! takes the same recovery as in ordinary content: a diagnostic, and the trigger kept as
//! characters.
//!
//! A tokenizer error met while probing is neither consumed nor diagnosed here. The
//! argument is reported absent, and the enclosing content loop reads the error again and
//! applies its own token recovery, so the error is reported once rather than twice. Under
//! strict recovery the probe aborts with the token error, exactly as the content loop
//! would.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::mem;

use crate::error::DiagnosticInfo;
use crate::node::{
    ArgumentExt, BuildId, ContentNodes, NodeKind, ParsedArgument, ParsedArguments,
    ParsedSlots,
};
use crate::source::{SourceSpan, TextContent};
use crate::spec::{ArgumentParser, ArgumentSpec, ParsedArgumentNodes};
use crate::engine::{CommandResolution, ParseDriver};
use crate::state::{
    CommandOverrides, CommentOverrides, FeaturePresence, GroupOverrides, Lang, LangFeatures,
    LangHasGroups, ParsingState, ParsingStateDelta, SpecialsOverrides, TokenRulesOverrides,
};
use crate::token::{GroupRule, StreamPosition, Token, TokenEdge, TokenKind};

use super::child_state::ChildStateSpec;
use super::nodes_parser::{
    CommandResolutionFailed, ExpressionCallableRequiresContent, UnresolvableCommand,
};
use super::{
    ImplementationErrorKind,
    comment_node_kind, ConstructParserResult, FromInvocation, Invocation, ParseContext,
};

/// The error that is reported when a mandatory argument of a callable is missing (id
/// `core.arguments.missing-mandatory-argument`).
///
/// Reported by [`GroupArgumentParser`],
/// [`CharsGroupArgumentParser`](super::CharsGroupArgumentParser) and
/// [`KeyValsArgumentParser`](super::KeyValsArgumentParser) when no group of the
/// accepted form opens at the position of the argument, and the parser has no
/// single-expression fallback or the fallback finds no expression either.
///
/// Whitespace and comments before the argument are skipped, except by a parser that is
/// configured to require an adjacent argument
/// ([`GroupArgumentParser::require_adjacent`],
/// [`KeyValsArgumentParser::require_adjacent`](super::KeyValsArgumentParser::require_adjacent)).
/// For such a parser, whitespace or a comment before the argument means that the argument
/// is missing.
///
/// The span of the diagnostic is the token that follows the skipped whitespace and
/// comments, or the end of the input if nothing follows. The span is empty, at the
/// position where the argument would begin, in two cases: the argument of a
/// `require_adjacent` parser is not adjacent, or in a tolerant parse the token at this
/// position cannot be read.
///
/// In a tolerant parse, the argument is absent, and the parser consumes nothing. The
/// invocation continues with its next argument. A strict parse stops at this error.
///
/// The condition contains no name of the callable: the traceback of the diagnostic shows
/// the invocation that the argument belongs to.
#[derive(Debug, Clone, PartialEq, Eq, DiagnosticInfo)]
#[non_exhaustive]
#[diagnostic(id = "core.arguments.missing-mandatory-argument")]
pub struct MissingMandatoryArgument {
    /// The name of the argument ([`ArgumentSpec::name`]), if its spec declares one.
    pub argument_name: Option<String>,
}

// Hand-written wording: the name is appended only when the spec declares one (a
// conditional, which the message format string cannot express).
impl fmt::Display for MissingMandatoryArgument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Missing mandatory argument")?;
        if let Some(name) = &self.argument_name {
            write!(f, " ‘{}’", name)?;
        }
        Ok(())
    }
}

/// The error that is reported when an [`ExpressionParser`] argument is missing (id
/// `core.arguments.expected-expression-argument`).
///
/// An [`ExpressionParser`] argument is a single expression: a character, a group or a
/// callable invocation, as the `1` in `\frac12`, the `{a}` in `\frac{a}2` or the `\alpha`
/// in `\frac\alpha2`. Whitespace and comments before the expression are skipped.
///
/// Reported by [`ExpressionParser`] when the input ends, or when a paragraph break or a
/// closing delimiter follows, at the position of the argument. In a tolerant parse, it is
/// also reported when the token at this position cannot be read. The span of the
/// diagnostic is the token that follows the skipped whitespace and comments, or the end
/// of the input if the input ends. If the token cannot be read, the span is empty, at the
/// position where the argument would begin.
///
/// In a tolerant parse, the argument is absent, and the parser consumes nothing. The
/// invocation continues with its next argument. A strict parse stops at this error.
#[derive(Debug, Clone, PartialEq, Eq, DiagnosticInfo)]
#[non_exhaustive]
#[diagnostic(id = "core.arguments.expected-expression-argument")]
pub struct ExpectedExpressionArgument {
    /// The name of the argument ([`ArgumentSpec::name`]), if its spec declares one.
    pub argument_name: Option<String>,
}

// Hand-written wording: same conditional shape as [`MissingMandatoryArgument`].
impl fmt::Display for ExpectedExpressionArgument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Missing argument")?;
        if let Some(name) = &self.argument_name {
            write!(f, " ‘{}’", name)?;
        }
        write!(f, " (expected a single character, group or command)")
    }
}

/// The argument's declared name as an owned payload field
/// ([`MissingMandatoryArgument::argument_name`]).
fn argument_name<L: Lang>(spec: &ArgumentSpec<L>) -> Option<String> {
    spec.name.as_deref().map(String::from)
}

// --- the shared noise scan ----------------------------------------------------------

/// The outcome of scanning the whitespace and comments that precede an argument.
///
/// Returned by [`scan_argument_noise`] and by [`peek_adjacent_argument`]. It holds the
/// nodes staged for that leading noise, the position to return to if the argument turns
/// out to be absent ([`rewind`](ArgumentNoise::rewind)), and the first token that is not
/// noise.
pub struct ArgumentNoise<L: Lang> {
    /// The staged noise nodes (comment nodes, whitespace-only `Chars` nodes), in source
    /// order — the leading part of the argument's region if the argument turns out
    /// present; unclaimed (and dropped by the tree builder) otherwise.
    pub nodes: Vec<BuildId>,
    /// The stream position before the scan: where [`rewind`](ArgumentNoise::rewind)
    /// returns to when the argument is absent.
    pub start: StreamPosition<L>,
    /// The first non-noise token, peeked and left unconsumed.
    ///
    /// Its pre-space is *not* staged yet; the parser stages it with [`stage_pre_space`]
    /// once it commits to the argument being present.
    ///
    /// `None` tells the parser to take its absent path. Under tolerant recovery that is
    /// the answer when a tokenizer error sits at the position: the error is neither
    /// consumed nor diagnosed here, and the enclosing content loop reads it again and
    /// recovers it. [`peek_adjacent_argument`] also answers `None` when the next token
    /// is not adjacent — it carries pre-space, or it is a comment.
    pub next: Option<Token<L>>,
}

impl<L: Lang> ArgumentNoise<L> {
    /// Reposition the reader to where the scan started, so that the whitespace and
    /// comments it probed are parsed again as content of the enclosing construct.
    ///
    /// Called by an argument parser on its absent path. The noise nodes it staged are
    /// simply never claimed, and the tree builder drops them.
    pub fn rewind(&self, cx: &mut ParseContext<'_, '_, L>) {
        cx.tokens.move_to_position(&self.start);
    }
}

impl<L: Lang> fmt::Debug for ArgumentNoise<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArgumentNoise")
            .field("nodes", &self.nodes)
            .field("start", &self.start)
            .field("next", &self.next)
            .finish()
    }
}

/// Scans the whitespace and comments that precede an argument, staging each as an
/// ordinary node, and stops at the first token that is not one of them.
///
/// That stop token is peeked and left unconsumed. The nodes are staged under the
/// context's current state, which is the argument's own state, so the argument's rules
/// decide what counts as whitespace or a comment.
///
/// This is the first step of every standard argument parser, and custom
/// [`ArgumentParser`] implementations with ordinary leading-whitespace behavior use it
/// the same way. It is deliberately not run by the invocation parser on a parser's
/// behalf: a parser whose own syntax uses the whitespace or comment characters — a
/// delimited verbatim argument, for instance — skips it and reads raw tokens instead,
/// and a parser that requires an adjacent argument calls [`peek_adjacent_argument`] in
/// its place.
pub fn scan_argument_noise<'s, L: Lang>(
    cx: &mut ParseContext<'_, 's, L>,
) -> ConstructParserResult<L, ArgumentNoise<L>> {
    let start = cx.tokens.position_here();
    let mut nodes = Vec::new();
    let state = Arc::clone(&cx.state); // staging noise nodes never changes the state
    loop {
        let Some(token) = cx.probe_token(&state)? else {
            return Ok(ArgumentNoise { nodes, start, next: None });
        };
        match cx.tokens.token_kind(&token) {
            TokenKind::Comment { .. } => {
                stage_pre_space(cx, &mut nodes, &token)?;
                let (kind, span) = comment_node_kind(cx, &token);
                nodes.push(stage(cx, kind, span)?);
                cx.tokens.move_to(&token, TokenEdge::EndPastPostSpace);
            }
            _ => return Ok(ArgumentNoise { nodes, start, next: Some(token) }),
        }
    }
}

/// Peeks the next token and answers it only when the argument is *adjacent* — when no
/// whitespace and no comment separate it from what precedes.
///
/// The counterpart of [`scan_argument_noise`] for an argument that must immediately
/// follow the preceding token (pylatexenc's `allow_pre_space=False`). A token is
/// adjacent when it carries no pre-space and is not a comment; otherwise
/// [`next`](ArgumentNoise::next) is `None`, the token is left where it is, and nothing
/// has been staged or consumed, so the calling parser reports the argument absent
/// through its ordinary absent path — silently for an optional argument, as a missing
/// mandatory argument otherwise. The [`nodes`](ArgumentNoise::nodes) list is always
/// empty: an adjacent token has no pre-space to stage.
///
/// Adjacency is judged by the token reader's own classification, so whatever the
/// language attaches to the *preceding* token does not count as separation. A named
/// command's post-space belongs to the command token, so `\cmd {x}` is adjacent; a
/// single-character command takes no post-space, so `\\ [x]` is not — the line-break
/// idiom this requirement exists for, where `[x]` is content rather than an argument.
///
/// Used by the `require_adjacent` opt-in of the group argument parsers and of the
/// key-value list ([`GroupArgumentParser::require_adjacent`],
/// [`OptionalGroupArgumentParser::require_adjacent`],
/// [`KeyValsArgumentParser::require_adjacent`](super::KeyValsArgumentParser::require_adjacent));
/// custom [`ArgumentParser`] implementations with the same requirement use it in place of
/// the noise scan.
pub fn peek_adjacent_argument<'s, L: Lang>(
    cx: &mut ParseContext<'_, 's, L>,
) -> ConstructParserResult<L, ArgumentNoise<L>> {
    let start = cx.tokens.position_here();
    let state = Arc::clone(&cx.state);
    let next = match cx.probe_token(&state)? {
        Some(token) => {
            let has_pre_space = cx.tokens.position_at(&token, TokenEdge::StartBeforePreSpace)
                != cx.tokens.position_at(&token, TokenEdge::Start);
            let is_comment =
                matches!(cx.tokens.token_kind(&token), TokenKind::Comment { .. });
            (!has_pre_space && !is_comment).then_some(token)
        }
        None => None,
    };
    Ok(ArgumentNoise { nodes: Vec::new(), start, next })
}

/// Stages `tok`'s pre-space as a whitespace-only `Chars` node and appends it to `nodes`.
///
/// Does nothing when `tok` carries no pre-space. An argument parser calls this once it
/// has committed to the argument being present: [`scan_argument_noise`] leaves the stop
/// token's own pre-space unstaged, so that a parser taking its absent path stages
/// nothing for it.
pub fn stage_pre_space<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    nodes: &mut Vec<BuildId>,
    tok: &Token<L>,
) -> ConstructParserResult<L, ()> {
    let pre_space = cx.tokens.source_span_between(
        tok,
        TokenEdge::StartBeforePreSpace,
        TokenEdge::Start,
    );
    if !pre_space.is_empty() {
        nodes.push(stage(cx, NodeKind::chars(pre_space.span()), pre_space)?);
    }
    Ok(())
}

/// The parsing state change under which a spec-declared literal marker — the `*` of
/// `\section*`, the `^` and `_` of an embellishments argument — is matched against the
/// raw characters of the source.
///
/// The four recognizers that could claim a marker character are turned off: specials,
/// commands, comments and group delimiters. Everything else is inherited from the
/// argument's state. Whitespace scanning and paragraph breaks stay on, so that the
/// contiguity of a multi-character marker and the whitespace tolerated after a marker
/// are judged by the enclosing rules, and a paragraph break ahead of a marker still
/// ends the scan. The forbidden-character set stays, so the scan rejects exactly what
/// the argument's state rejects. The expected close of an enclosing group is recognized
/// regardless of the groups gate
/// ([`scan_group_delimiter`](crate::core::token::scan_group_delimiter)), so a marker
/// scan never consumes the closer the parser inside the group waits for; any other
/// group delimiter reads as a plain character and can be a marker.
///
/// Markers are matched this way because they are the spec's own syntax, like the
/// delimiters of a verbatim argument: a language's specials definitions — a `''`
/// typography ligature, a `` ` `` trigger — must not switch off a declared `'` or
/// `` ` `` marker. Only the marker itself is read under the derived state. What follows
/// it (an embellishment's expression) parses under the argument's own state, and so
/// does what precedes it: the marker parsers run [`scan_argument_noise`] first, so a
/// comment ahead of a marker is noise, and a token the argument's state cannot read
/// takes the argument's absent path — it is never re-read as a marker. The scan state
/// recognizes less and rejects nothing more than the argument's state, which is what
/// keeps the probe protocol of [`ParseContext::probe_token`] sound under tolerant
/// recovery: a token the scan state cannot read, the enclosing content loop cannot read
/// either, and it is the one to diagnose it.
///
/// [`MarkerArgumentParser`] and
/// [`EmbellishmentsArgumentParser`](super::EmbellishmentsArgumentParser) derive their
/// scan state from this delta with [`ParseContext::derive_state`] and probe under it
/// with [`ParseContext::probe_token`], once per argument parse; a custom marker-shaped
/// parser does the same. The delta carries feature gates only — no rule payloads — so
/// the session memoizes the derived state per base state and the derivation costs a
/// lookup from its second use on.
pub fn marker_scan_state_delta<L: Lang>() -> ParsingStateDelta<L> {
    // Gates only, no payloads: a payload-carrying block (`disable_all()`'s cleared
    // forbidden set is a fresh `Arc<str>` per call) would be keyed by identity and
    // never hit the memo.
    ParsingStateDelta::new().rules(TokenRulesOverrides {
        groups: <L::Features as LangFeatures>::Groups::store_with(GroupOverrides::disable),
        commands: <L::Features as LangFeatures>::Commands::store_with(
            CommandOverrides::disable,
        ),
        comments: <L::Features as LangFeatures>::Comments::store_with(
            CommentOverrides::disable,
        ),
        specials: <L::Features as LangFeatures>::Specials::store_with(
            SpecialsOverrides::disable,
        ),
        ..TokenRulesOverrides::default()
    })
}

/// Stage a childless node under the context's current state.
pub(super) fn stage<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    kind: NodeKind<L>,
    span: SourceSpan<L::SourceOrigin>,
) -> ConstructParserResult<L, BuildId> {
    cx.stage_node(kind, span.clone(), Arc::clone(&cx.state), Vec::new())
        .map_err(|error| cx.staging_error(error, span))
}

// --- the expression core --------------------------------------------------------------

/// Parses the single expression node beginning at `next`, an unconsumed noise-scan stop
/// token: a delimited group of any class in scope (consumed whole), a full callable
/// invocation, or a single content character.
///
/// `next`'s pre-space is staged into `nodes` first, then the expression's own nodes.
/// Returns `Ok(None)`, with nothing consumed and nothing staged, when `next` cannot
/// begin an expression — end of input, a paragraph break, or a group close, all of which
/// belong to the enclosing construct.
///
/// Invocations dispatch through the spec's full `make_invocation_parser` factory path,
/// takeover parsers included, under the current state. No child-state policy applies at
/// this site, because a [`ChildStateSpec`](super::ChildStateSpec) reaches one level deep
/// only. Two rules apply:
///
/// - A callable whose invocation **requires content**
///   ([`CallableSpec::requires_content`](crate::core::specs::CallableSpec::requires_content):
///   some declared argument cannot match empty, or a body-bearing takeover spec
///   overrides it) cannot be *used* bare as a single-token expression (pylatexenc's
///   requires-arguments diagnostic). Tolerant recovery stages the **bare single-token
///   callable** — the trigger alone, every declared argument absent, no slots —
///   consuming nothing beyond the trigger: exactly the single token the expression
///   position asked for, so a `\frac\sqrt2`-shaped source leaves `2` for `\frac`'s
///   next argument rather than letting `\sqrt` consume it. A callable all of whose
///   arguments can match empty (`\mymacro` taking one optional argument) dispatches in
///   full — pylatexenc parity.
/// - An after-effect delta returned by the invocation parser is **dropped**: an
///   argument scopes no state beyond its own extent, and
///   [`ArgumentParser::parse_argument`] deliberately has no delta channel.
pub(super) fn parse_expression_node<'s, L: Lang>(
    cx: &mut ParseContext<'_, 's, L>,
    next: &Token<L>,
    nodes: &mut Vec<BuildId>,
) -> ConstructParserResult<L, Option<BuildId>>
where
    L::InvocationSyntax: FromInvocation<L>,
{
    let kind = cx.tokens.token_kind(next);
    match kind {
        TokenKind::Char(_) => {
            stage_pre_space(cx, nodes, next)?;
            let span = cx.tokens.source_span_of(next);
            cx.tokens.move_to(next, TokenEdge::EndPastPostSpace);
            let id = stage(cx, NodeKind::chars(span.span()), span)?;
            nodes.push(id);
            Ok(Some(id))
        }

        TokenKind::GroupOpen { rule, .. } => {
            stage_pre_space(cx, nodes, next)?;
            let rule = Arc::clone(rule);
            cx.tokens.move_to(next, TokenEdge::EndPastPostSpace);
            let base = Arc::clone(&cx.state);
            // A group's after-effect (the `\gdef` shape) is dropped on the argument
            // route: an argument parser has no delta channel to its caller.
            let (id, _delta) =
                cx.parse_group(base, next, rule, ChildStateSpec::inherit(), None)?;
            nodes.push(id);
            Ok(Some(id))
        }

        TokenKind::Command { name, escape_char } => {
            // Resolution under the current state, coherent with the state that
            // tokenized the token ([§dd-dr:parsers-engine]). A hook Err aborts
            // under any policy (resolve_command's contract).
            let resolved = cx
                .driver
                .resolve_command(&cx.state, next, &*cx.tokens)
                .map_err(|error| cx.attach_hook_frames(error))?;
            match resolved {
                CommandResolution::Resolved(resolved) => {
                    let invocation = Invocation {
                        callable_type: resolved.callable_type,
                        name,
                        spec: &resolved.spec,
                        token: next,
                    };
                    dispatch_expression_invocation(cx, nodes, invocation)
                }
                CommandResolution::Unresolved { detail } => {
                    // The decided unresolvable-command recovery ([§dd-dr:errors]), in expression
                    // position: diagnostic + span-backed chars fallback, the token
                    // consumed whole — mirroring the content loop.
                    let span = cx.tokens.source_span_of(next);
                    cx.recover(UnresolvableCommand::new(name, escape_char, detail), span.clone())?;
                    stage_pre_space(cx, nodes, next)?;
                    cx.tokens.move_to(next, TokenEdge::EndPastPostSpace);
                    let id = stage(cx, NodeKind::chars(span.span()), span)?;
                    nodes.push(id);
                    Ok(Some(id))
                }
                CommandResolution::Failed { detail } => {
                    // Operational resolver failure ([§dd-dr:errors]), in expression position: a
                    // distinct condition from a clean miss, same span-backed recovery.
                    let span = cx.tokens.source_span_of(next);
                    cx.recover(CommandResolutionFailed::new(name, escape_char, detail), span.clone())?;
                    stage_pre_space(cx, nodes, next)?;
                    cx.tokens.move_to(next, TokenEdge::EndPastPostSpace);
                    let id = stage(cx, NodeKind::chars(span.span()), span)?;
                    nodes.push(id);
                    Ok(Some(id))
                }
            }
        }

        TokenKind::Specials { callable_type, name, spec } => {
            // Recognition = resolution: the token carries the full resolution.
            let invocation = Invocation { callable_type, name, spec, token: next };
            dispatch_expression_invocation(cx, nodes, invocation)
        }

        // No expression starts here; the caller decides what absence means.
        TokenKind::ParagraphBreak
        | TokenKind::GroupClose { .. }
        | TokenKind::EndOfStream
        | TokenKind::Comment { .. } => Ok(None),
    }
}

/// The invocation half of [`parse_expression_node`] (see its docs for the two rules).
fn dispatch_expression_invocation<'s, L: Lang>(
    cx: &mut ParseContext<'_, 's, L>,
    nodes: &mut Vec<BuildId>,
    invocation: Invocation<'_, L>,
) -> ConstructParserResult<L, Option<BuildId>>
where
    L::InvocationSyntax: FromInvocation<L>,
{
    let token = invocation.token;
    if invocation.spec.requires_content() {
        // The trigger's written spelling, built only on this cold branch (the hot
        // dispatch path stays allocation-free).
        let spelling = match cx.tokens.token_kind(token) {
            TokenKind::Command { name, escape_char } => {
                format!("{}{}", escape_char, name)
            }
            _ => invocation.name.into(),
        };
        let span = cx.tokens.source_span_of(token);
        cx.recover(ExpressionCallableRequiresContent::new(spelling), span)?;
        stage_pre_space(cx, nodes, token)?;
        cx.tokens.move_to(token, TokenEdge::EndPastPostSpace);
        // The bare single-token callable: every declared argument absent, no slots —
        // the record stays self-describing (each entry keeps its spec). Staged via
        // the transcription-case shorthand (childless: the trigger's own span).
        let arguments: Vec<ParsedArgument<L>> = invocation
            .spec
            .arguments()
            .iter()
            .map(|argument_spec| ParsedArgument::absent(Arc::clone(argument_spec)))
            .collect();
        let id = cx.stage_invocation(
            &invocation,
            ParsedArguments::from(arguments),
            ParsedSlots::empty(),
            Vec::new(),
            None,
        )?;
        nodes.push(id);
        return Ok(Some(id));
    }

    stage_pre_space(cx, nodes, token)?;
    // The invocation's traceback frame (the expression-position dispatch site, [§dd-dr:errors]).
    let frame = super::invocation_frame(cx, &invocation);
    // Consume the trigger whole before the parser runs (the dispatch contract, [§dd-dr:parsers-engine]);
    // the parser comes from the driver's interception seam (Phase 7.2).
    cx.tokens.move_to(token, TokenEdge::EndPastPostSpace);
    // A factory Err aborts under any policy ("could not build the parser"), with
    // the live traceback attached here.
    let driver = cx.driver;
    let mut parser = driver
        .make_invocation_parser(invocation)
        .map_err(|error| cx.attach_hook_frames(error))?;
    // The descent runs through the single entry point (its MUST contract); `None`
    // scopes a clone of the current state — same swap/restore as the content loop's
    // dispatch site.
    let result = cx.parse_construct(&mut *parser, None, Some(frame));
    drop(parser);
    let (id, _delta) = result?; // after-effect deltas have no scope here (fn docs)
    nodes.push(id);
    Ok(Some(id))
}

// --- the standard argument parsers ----------------------------------------------------

/// An argument that is exactly one node: `{a b}`, a whole invocation such as
/// `\alpha`, or a single character such as the `1` of `\frac12`.
///
/// The node that was parsed is itself the argument's content, delimiters included where
/// it has any. Whitespace and comments may precede it and become the region's leading
/// nodes. pylatexenc calls this parser `LatexExpressionParser`.
///
/// No latexlike argument code selects it on its own — attach it to an [`ArgumentSpec`]
/// yourself — but the embellishments code `e{…}` reads each marker's value this way, and
/// so does the fallback described below.
///
/// **The content designation differs from [`GroupArgumentParser`]'s on the same input.**
/// On `{ab}` this parser designates the `Group` node as the content, braces and all,
/// where [`GroupArgumentParser`] designates the group's children (`ab`) because it reads
/// the braces as argument syntax. The two agree only where no group opens and a single
/// node is taken (`\frac12`).
///
/// # When no expression is there
///
/// The expression is mandatory. If nothing at the position can begin one — end of input,
/// a paragraph break, the close delimiter of an enclosing group — the parser records an
/// [`ExpectedExpressionArgument`] diagnostic under tolerant recovery, or aborts the parse
/// under strict recovery, and in both cases reports the argument absent without consuming
/// anything.
///
/// [`GroupArgumentParser`] uses this same expression parsing for its single-expression
/// fallback.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExpressionParser;

impl ExpressionParser {
    /// Creates the single-expression argument parser; it has no settings.
    pub fn new() -> ExpressionParser {
        ExpressionParser
    }
}

// A standard parser's knowledge about a custom argument ext is "nothing" — the
// `where ArgumentExt<L>: Default` eligibility bound says so ([`NodeExtTypes`]'s
// population-is-initialization rule; same on every standard argument parser).
impl<L: Lang> ArgumentParser<L> for ExpressionParser
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        spec: &ArgumentSpec<L>,
    ) -> ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
        let mut noise = scan_argument_noise(cx)?;
        let expression = match noise.next.clone() {
            Some(next) => parse_expression_node(cx, &next, &mut noise.nodes)?,
            None => None,
        };
        match expression {
            Some(_) => Ok(Some(region_with_last_as_content(noise.nodes))),
            None => {
                let at = match noise.next.as_ref() {
                    Some(token) => cx.tokens.source_span_of(token),
                    None => cx.here(),
                };
                cx.recover(ExpectedExpressionArgument::new(argument_name(spec)), at)?;
                noise.rewind(cx);
                Ok(None)
            }
        }
    }

    /// The expression is mandatory: absent is a diagnosed recovery, not a valid match.
    fn can_match_empty(&self) -> bool {
        false
    }
}

/// A region whose **last** node is the content — the shape of every committed
/// expression (the noise, including the expression's own pre-space, precedes it).
fn region_with_last_as_content<L: Lang>(nodes: Vec<BuildId>) -> ParsedArgumentNodes<L>
where
    ArgumentExt<L>: Default,
{
    debug_assert!(!nodes.is_empty(), "a committed expression staged its node");
    let last = nodes.len() as u32 - 1;
    ParsedArgumentNodes::new(
        nodes,
        ContentNodes::InRegion(last..last + 1),
        Default::default(),
    )
}

/// A mandatory argument delimited by a group — `\emph{text}`, or `\m(text)` for a
/// parser configured with the `(`…`)` pair — falling back by default to a single
/// expression, so that `\frac12` reads as two one-character arguments.
///
/// The group's delimiters are argument *syntax*: they are consumed, and the argument's
/// content is the group's children. This is the parser behind the latexlike argument
/// codes `"m"` and `"{"`, behind `"r<c1><c2>"` (a required pair, as in `"r()"`), and
/// behind the word codes `AnyDelimited` and `BracedOnly`; the full code table is on
/// [`argument_specs`](crate::latexlike::argument_specs).
///
/// # Which groups are accepted
///
/// - **Class form** ([`new`](GroupArgumentParser::new)): any group of the configured
///   class that opens at the position. The delimiter spellings come from the parsing
///   state's own group rules — the language is what declares `{…}` — and the parser is
///   configured only with the group *class* that counts as this argument's delimited
///   form.
/// - **Rule form** ([`with_rule`](GroupArgumentParser::with_rule) for one pair,
///   [`any_of`](GroupArgumentParser::any_of) for several alternatives; pylatexenc's
///   `LatexDelimitedMultiDelimGroupParser`): the parser carries its own [`GroupRule`]s
///   and installs them as temporary group rules for the duration of this argument,
///   exactly as [`OptionalGroupArgumentParser`] does — same balancing of nested
///   delimiters, same protection by an inner group of another class, both documented on
///   that type.
///
///   Where several alternatives are given, whichever pair opens is the argument's, and
///   the contents keep only that pair: inside a matched `<…>` a stray `[` is an ordinary
///   character, while `<…>` still nests. The pair that matched is recorded on the staged
///   group node as always.
///
/// # The single-expression fallback
///
/// When no group of the accepted form opens, the argument is the next single expression
/// instead — `\frac12`, `\frac1\alpha` — and that expression node is the content.
/// [`with_expression_fallback`](GroupArgumentParser::with_expression_fallback) turns the
/// fallback on or off; the constructors default it **on** for the class form and **off**
/// for the rule form, matching pylatexenc, so `\m x` under an `"r()"` code reports a
/// missing argument and leaves `x` alone. The class form with the fallback off — the
/// `BracedOnly` code — accepts a real group or nothing, which is what machine-written
/// arguments usually want.
///
/// The fallback parses under the plain argument state, so in the rule form the minted
/// rule is not in force there and its spellings read as the language reads them: a stray
/// minted closer is an ordinary character, never a stray group close.
///
/// # When the argument is not there
///
/// If no group of the accepted form opens and either the fallback is off or nothing at
/// the position can begin an expression (end of input, a paragraph break, the close
/// delimiter of an enclosing group), the parser records a [`MissingMandatoryArgument`]
/// diagnostic under tolerant recovery, or aborts the parse under strict recovery, and in
/// both cases reports the argument absent without consuming anything. That is the same
/// whether the fallback is on or off.
///
/// # Content, compared with `ExpressionParser`
///
/// This is not [`ExpressionParser`] under another name. Where a group of the accepted
/// form opens, the group's *children* are the content and the delimiters are argument
/// syntax — consumed, but not part of the value; [`ExpressionParser`] on the same `{…}`
/// source makes the group *node* the content, delimiters included. The two agree only on
/// the fallback shapes, where the single node is the content either way.
///
/// # Requiring an adjacent argument
///
/// By default the argument may follow whitespace and comments, which become the leading
/// nodes of its region. [`require_adjacent`](GroupArgumentParser::require_adjacent)
/// (pylatexenc's `allow_pre_space=False`) requires it — delimited form and fallback
/// expression alike — to begin immediately, and whitespace or a comment in between then
/// counts as the argument missing, diagnosed as above with nothing consumed. See
/// [`peek_adjacent_argument`] for what counts as adjacent.
///
/// Requires a language with the groups feature ([`LangHasGroups`]): the accepted form is
/// a group either way, and the rule form installs its minted delimiters as temporary
/// group rules.
pub struct GroupArgumentParser<L: Lang> {
    form: GroupArgumentForm<L>,
    expression_fallback: bool,
    require_adjacent: bool,
}

/// The two delimited forms of [`GroupArgumentParser`] (see the type docs) and of
/// [`KeyValsArgumentParser`](super::KeyValsArgumentParser). `Rules` holds one minted rule
/// per acceptable delimiter pair; a single-element list is the `r<c1><c2>` argument code.
pub(super) enum GroupArgumentForm<L: Lang> {
    Class(L::GroupTypeId),
    Rules(Vec<Arc<GroupRule<L>>>),
}

impl<L: LangHasGroups> GroupArgumentParser<L> {
    /// A mandatory argument delimited by any group rule of class `group_type` — `{…}`
    /// for the latexlike content class — with the single-expression fallback on.
    ///
    /// What the latexlike argument codes `"m"` and `"{"` build.
    pub fn new(group_type: L::GroupTypeId) -> GroupArgumentParser<L> {
        GroupArgumentParser {
            form: GroupArgumentForm::Class(group_type),
            expression_fallback: true,
            require_adjacent: false,
        }
    }

    /// A mandatory argument delimited exactly by `rule` — `\m(text)` for a `(`…`)` rule
    /// — with the single-expression fallback off.
    ///
    /// The rule is installed as a temporary group rule for the duration of this
    /// argument, so its delimiters need not be declared by the language. What the
    /// latexlike argument code `"r<c1><c2>"` builds; [`any_of`](GroupArgumentParser::any_of)
    /// takes several alternative pairs.
    pub fn with_rule(rule: Arc<GroupRule<L>>) -> GroupArgumentParser<L> {
        GroupArgumentParser::any_of([rule])
    }

    /// A mandatory argument delimited by **any** of the given rules: whichever pair
    /// opens at the position becomes the argument's delimiters.
    ///
    /// The contents then keep only that pair, as described on the type. The
    /// single-expression fallback is off. Ties between rules with the same opening
    /// spelling go to the first one listed. What the latexlike word code `AnyDelimited`
    /// builds (pylatexenc's `LatexDelimitedMultiDelimGroupParser`).
    ///
    /// `rules` must not be empty. An empty rule set is not rejected here: it is reported
    /// as an implementation error when the parser runs.
    pub fn any_of(
        rules: impl IntoIterator<Item = Arc<GroupRule<L>>>,
    ) -> GroupArgumentParser<L> {
        let rules: Vec<Arc<GroupRule<L>>> = rules.into_iter().collect();
        GroupArgumentParser {
            form: GroupArgumentForm::Rules(rules),
            expression_fallback: false,
            require_adjacent: false,
        }
    }

    /// Turns the single-expression fallback on or off.
    ///
    /// With it off, only a group of the accepted form is taken, and anything else is a
    /// missing mandatory argument. The constructor defaults are on for the class form
    /// and off for the rule form; the type documents what the fallback accepts.
    pub fn with_expression_fallback(mut self, expression_fallback: bool) -> Self {
        self.expression_fallback = expression_fallback;
        self
    }

    /// Requires the argument to begin immediately: no whitespace and no comment between
    /// the preceding token and the argument's first token (pylatexenc's
    /// `allow_pre_space=False`).
    ///
    /// Off by default. Whitespace or a comment in between then counts as the argument
    /// missing. See [`peek_adjacent_argument`] for exactly what counts as adjacent.
    pub fn require_adjacent(mut self) -> Self {
        self.require_adjacent = true;
        self
    }
}

impl<L: LangHasGroups> ArgumentParser<L> for GroupArgumentParser<L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        spec: &ArgumentSpec<L>,
    ) -> ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
        // Spec-author contract, validated where the parser runs
        // ([§dd-dr:panic-policy]: an outer-layer contract violation is an `Err`).
        if matches!(&self.form, GroupArgumentForm::Rules(rules) if rules.is_empty()) {
            return Err(cx.implementation_error_with_kind(
                ImplementationErrorKind::MisconfiguredParser,
                "Misconfigured argument parser ‘GroupArgumentParser’: \
                 ‘GroupArgumentParser::any_of’ must be given at least one group rule",
                cx.here(),
            ));
        }
        let mut noise = if self.require_adjacent {
            peek_adjacent_argument(cx)?
        } else {
            scan_argument_noise(cx)?
        };

        match &self.form {
            // The rule form: probe with the minted rules in force (the temporary-rule
            // state scoping of `OptionalGroupArgumentParser`, which see).
            GroupArgumentForm::Rules(rules) => {
                if noise.next.is_some() {
                    if let Some(matched) = probe_minted_group(cx, rules)? {
                        let MintedGroupMatch { open, rule, contents_state } = matched;
                        stage_pre_space(cx, &mut noise.nodes, &open)?;
                        cx.tokens.move_to(&open, TokenEdge::EndPastPostSpace);
                        let (id, _delta) = cx.parse_group(
                            contents_state,
                            &open,
                            rule,
                            ChildStateSpec::inherit(),
                            None,
                        )?;
                        let child_count = staged_child_count(cx, id);
                        noise.nodes.push(id);
                        return Ok(Some(ParsedArgumentNodes::new(
                            noise.nodes,
                            ContentNodes::InChildrenOf(id, 0..child_count),
                            Default::default(),
                        )));
                    }
                }
            }
            // The class form: a group open of the configured class.
            GroupArgumentForm::Class(group_type) => {
                if let Some(next) = noise.next.clone() {
                    if let TokenKind::GroupOpen { rule, .. } =
                        cx.tokens.token_kind(&next)
                    {
                        if rule.group_type == *group_type {
                            stage_pre_space(cx, &mut noise.nodes, &next)?;
                            let rule = Arc::clone(rule);
                            cx.tokens.move_to(&next, TokenEdge::EndPastPostSpace);
                            let base = Arc::clone(&cx.state);
                            let (id, _delta) = cx.parse_group(
                                base,
                                &next,
                                rule,
                                ChildStateSpec::inherit(),
                                None,
                            )?;
                            let child_count = staged_child_count(cx, id);
                            noise.nodes.push(id);
                            return Ok(Some(ParsedArgumentNodes::new(
                                noise.nodes,
                                ContentNodes::InChildrenOf(id, 0..child_count),
                                Default::default(),
                            )));
                        }
                    }
                }
            }
        }

        // No delimited open: the single-expression fallback where enabled — under the
        // plain argument state (rule form: the minted rule is not in force here) —
        // else missing-mandatory.
        if self.expression_fallback {
            if let Some(next) = noise.next.clone() {
                if parse_expression_node(cx, &next, &mut noise.nodes)?.is_some() {
                    return Ok(Some(region_with_last_as_content(noise.nodes)));
                }
            }
        }
        missing_mandatory(cx, noise, spec)
    }

    /// The argument is mandatory: absent is a diagnosed recovery, not a valid match.
    fn can_match_empty(&self) -> bool {
        false
    }
}

/// Reports a mandatory argument as missing: a [`MissingMandatoryArgument`] diagnostic at
/// the blocking position under tolerant recovery, an abort under strict recovery.
///
/// Returns `Ok(None)` — the argument is absent and nothing has been consumed.
pub(super) fn missing_mandatory<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    noise: ArgumentNoise<L>,
    spec: &ArgumentSpec<L>,
) -> ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
    let at = match noise.next.as_ref() {
        Some(token) => cx.tokens.source_span_of(token),
        None => cx.here(),
    };
    cx.recover(MissingMandatoryArgument::new(argument_name(spec)), at)?;
    noise.rewind(cx);
    Ok(None)
}

/// The number of children of a staged node, read back from the tree builder.
///
/// Answers zero for an unknown `id` rather than panicking. The ids passed here come from
/// a parse run by the driver's own factory, so a misbehaving custom driver can supply one
/// that was never staged; such an id still lands in the argument's node region, where the
/// tree builder reports it.
// A bogus staged id must degrade rather than panic, cf. [§dd-dr:panic-policy]'s staged-id
// rule; `builder.add` is where it is diagnosed.
pub(super) fn staged_child_count<L: Lang>(cx: &ParseContext<'_, '_, L>, id: BuildId) -> u32 {
    let staged = cx.staged_nodes();
    let Some(view) = staged.get(id) else { return 0 };
    view.children().len() as u32
}

/// A successful minted-group probe ([`probe_minted_group`]): the unconsumed opening
/// token, the rule that matched it, and the state the group's contents parse under.
pub(super) struct MintedGroupMatch<L: Lang> {
    pub(super) open: Token<L>,
    pub(super) rule: Arc<GroupRule<L>>,
    pub(super) contents_state: Arc<ParsingState<L>>,
}

/// The shared minted-delimiter probe of the rule-form argument parsers
/// ([`GroupArgumentParser::any_of`], [`OptionalGroupArgumentParser`],
/// [`KeyValsArgumentParser::any_of`](super::KeyValsArgumentParser::any_of)): peek under a
/// derived state with **all** of `rules` installed as temporary group rules, and
/// report whether one of them opens right here (`Arc` identity — the delta supplied
/// exactly these `Arc`s). Nothing is consumed either way.
///
/// On a match, the returned contents state keeps **only the pair actually
/// encountered** as a temporary rule (the pylatexenc multi-delim subtlety: inside a
/// matched `<…>`, an unmatched alternative like `[` reads as an ordinary character,
/// while the base state's own rules stay live). With a single configured rule the
/// probe state already *is* that state — one derivation, the single-rule
/// behavior unchanged. The `LangHasGroups` bound makes the minted-temporaries delta
/// writable as a plain literal.
pub(super) fn probe_minted_group<'s, L: LangHasGroups>(
    cx: &mut ParseContext<'_, 's, L>,
    rules: &[Arc<GroupRule<L>>],
) -> ConstructParserResult<L, Option<MintedGroupMatch<L>>> {
    let temporaries = |rules: Vec<Arc<GroupRule<L>>>| {
        ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides { temporary: Some(rules), ..GroupOverrides::default() },
            ..TokenRulesOverrides::default()
        })
    };
    let probe_state = cx.derive_state(&temporaries(rules.to_vec()))?;
    let matched = match cx.probe_token(&probe_state)? {
        Some(token) => {
            let rule = match cx.tokens.token_kind(&token) {
                TokenKind::GroupOpen { rule, .. }
                    if rules.iter().any(|candidate| Arc::ptr_eq(rule, candidate)) =>
                {
                    Some(Arc::clone(rule))
                }
                _ => None,
            };
            rule.map(|rule| (token, rule))
        }
        None => None,
    };
    let Some((open, rule)) = matched else { return Ok(None) };
    let contents_state = if rules.len() == 1 {
        probe_state
    } else {
        cx.derive_state(&temporaries(alloc::vec![Arc::clone(&rule)]))?
    };
    Ok(Some(MintedGroupMatch { open, rule, contents_state }))
}

/// An optional argument delimited by a group, typically `[…]` as in
/// `\includegraphics[width=5cm]{fig.png}`.
///
/// The argument is present exactly when one of its opening delimiters comes next, and
/// absent otherwise — silently, with nothing consumed and no diagnostic. Its content is
/// the option group's children; the delimiters are argument syntax. This is the parser
/// behind the latexlike argument codes `"o"`, `"["`, `"d<c1><c2>"` and the word code
/// `AnyDelimitedOptional`; the full code table is on
/// [`argument_specs`](crate::latexlike::argument_specs).
///
/// # The minted delimiters
///
/// The delimiter pair need not be declared by the language: the parser carries its own
/// [`GroupRule`]s — one ([`new`](OptionalGroupArgumentParser::new)), or several
/// alternatives ([`any_of`](OptionalGroupArgumentParser::any_of); pylatexenc's
/// `LatexDelimitedMultiDelimGroupParser` with `optional=True`) — and installs them as
/// temporary group rules ([`TokenRules::temporary_group_rules`]) in a state derived for
/// the probing peek. A temporary rule wins against a rule of the same spelling.
///
/// When the argument is present, its contents parse under a state that keeps only the
/// pair actually encountered, so an unmatched alternative reads as an ordinary character
/// inside it; with a single configured rule that is the same state.
/// [`GroupArgumentParser::any_of`] mints its delimiters the same way.
///
/// Where a state is derived ([`ParsingState::derived`]) is what scopes the temporary
/// rules:
///
/// - **Nested pairs balance.** Descending into the minted rule's own group keeps the
///   rule, so `[with[recursive[use]of]brackets]` is one argument containing nested group
///   nodes.
/// - **Another group protects, at any depth.** Descending into a group of any *other*
///   class strips the rule for that whole subtree: `]` is an ordinary character inside
///   `[{arg with ]}]`, and equally at depth two in `[a[b{c]}]]`.
///
/// An invocation inside the option inherits the contents state unchanged. Its
/// group-delimited arguments are protected by the same stripping, so `[\m{a]b}]` is one
/// option; but whatever it consumes *without* descending into a group still sees the
/// minted rule in force. That is a narrow difference from pylatexenc, which reverts to
/// the state outside the option.
///
/// **Protection presupposes that the closing spelling is not otherwise special in the
/// argument's state.** If the language's own rules already pair `[` with `]`, the
/// stripped state still reads `]` as a real close delimiter, and `\item[{a]b}]` fails
/// with stray-close unwinding and diagnostics, exactly as `{a]b}` would anywhere else in
/// that language. Stripping restores the language's own reading; it never overrides it.
///
/// # Content
///
/// The content is the option group's children — except that a lone child group of the
/// class given to
/// [`with_unwrap_lone_group`](OptionalGroupArgumentParser::with_unwrap_lone_group)
/// designates *that* group's children instead. That is the protective-braces idiom
/// `[{arg with ]}]`, resolved while parsing rather than by an accessor afterwards as in
/// pylatexenc's `unwrap_double_group`.
///
/// # Requiring an adjacent argument
///
/// By default the opening delimiter may follow whitespace and comments, which become the
/// leading nodes of the argument's region.
/// [`require_adjacent`](OptionalGroupArgumentParser::require_adjacent) (pylatexenc's
/// `allow_pre_space=False`) requires it to come immediately; an opener after whitespace
/// or a comment is then not this argument at all — absent, silently, nothing consumed,
/// the `[` left to the enclosing content. The cases this exists for are `\\` in an
/// alignment, where `A=0 \\ [C,D]=0` must not read `[C,D]` as a spacing argument, and a
/// `\begin{lstlisting} [` whose `[` is verbatim content. See [`peek_adjacent_argument`]
/// for what counts as adjacent.
///
/// Requires a language with the groups feature ([`LangHasGroups`]): the parser installs
/// its minted delimiters as temporary group rules.
///
/// [`ParsingState::derived`]: crate::core::ParsingState::derived
/// [`TokenRules::temporary_group_rules`]: crate::core::token::TokenRules::temporary_group_rules
pub struct OptionalGroupArgumentParser<L: Lang> {
    rules: Vec<Arc<GroupRule<L>>>,
    unwrap_lone_group: Option<L::GroupTypeId>,
    require_adjacent: bool,
}

impl<L: LangHasGroups> OptionalGroupArgumentParser<L> {
    /// An optional argument delimited by `rule` — `[`…`]` under a preset's option class
    /// — with no unwrapping of a protective inner group.
    ///
    /// What the latexlike argument codes `"o"`, `"["` and `"d<c1><c2>"` build — each of
    /// them with
    /// [`with_unwrap_lone_group`](OptionalGroupArgumentParser::with_unwrap_lone_group)
    /// applied on top, for the content-group class.
    pub fn new(rule: Arc<GroupRule<L>>) -> OptionalGroupArgumentParser<L> {
        OptionalGroupArgumentParser::any_of([rule])
    }

    /// An optional argument delimited by **any** of the given rules: whichever pair opens
    /// at the position becomes the argument's delimiters.
    ///
    /// What the latexlike word code `AnyDelimitedOptional` builds. Ties between rules
    /// with the same opening spelling go to the first one listed.
    ///
    /// `rules` must not be empty. An empty rule set is not rejected here: it is reported
    /// as an implementation error when the parser runs.
    pub fn any_of(
        rules: impl IntoIterator<Item = Arc<GroupRule<L>>>,
    ) -> OptionalGroupArgumentParser<L> {
        let rules: Vec<Arc<GroupRule<L>>> = rules.into_iter().collect();
        OptionalGroupArgumentParser { rules, unwrap_lone_group: None, require_adjacent: false }
    }

    /// Designates the children of a lone child group of class `group_type` as the
    /// argument's content, instead of the option group's own children.
    ///
    /// The protective-braces idiom: with the content class given here, `[{arg with ]}]`
    /// yields `arg with ]` as the content. Off unless set.
    pub fn with_unwrap_lone_group(mut self, group_type: L::GroupTypeId) -> Self {
        self.unwrap_lone_group = Some(group_type);
        self
    }

    /// Requires the opening delimiter to come immediately: no whitespace and no comment
    /// between the preceding token and the opener (pylatexenc's
    /// `allow_pre_space=False`).
    ///
    /// Off by default. An opener that follows whitespace or a comment is then not this
    /// argument, and is left to the enclosing content. See [`peek_adjacent_argument`] for
    /// exactly what counts as adjacent.
    pub fn require_adjacent(mut self) -> Self {
        self.require_adjacent = true;
        self
    }
}

impl<L: LangHasGroups> ArgumentParser<L> for OptionalGroupArgumentParser<L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        _spec: &ArgumentSpec<L>,
    ) -> ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
        // Spec-author contract, validated where the parser runs
        // ([§dd-dr:panic-policy]: an outer-layer contract violation is an `Err`).
        if self.rules.is_empty() {
            return Err(cx.implementation_error_with_kind(
                ImplementationErrorKind::MisconfiguredParser,
                "Misconfigured argument parser ‘OptionalGroupArgumentParser’: \
                 ‘OptionalGroupArgumentParser::any_of’ must be given at least one group rule",
                cx.here(),
            ));
        }
        let mut noise = if self.require_adjacent {
            peek_adjacent_argument(cx)?
        } else {
            scan_argument_noise(cx)?
        };
        if noise.next.is_none() {
            noise.rewind(cx);
            return Ok(None);
        };

        // The minted rules are *temporary* group rules: they win same-spelling ties
        // (temporaries precede `groups` in the prefix table), and the derivation choke
        // point scopes their lifecycle — kept through descents into the matched rule's
        // own group (nested brackets balance), stripped at the first descent into any
        // other group (brace protection, at any depth). The probe/contents state pair
        // is the shared helper's (`probe_minted_group`, which see).
        let Some(matched) = probe_minted_group(cx, &self.rules)? else {
            noise.rewind(cx);
            return Ok(None);
        };
        let MintedGroupMatch { open, rule, contents_state } = matched;

        stage_pre_space(cx, &mut noise.nodes, &open)?;
        cx.tokens.move_to(&open, TokenEdge::EndPastPostSpace);
        // Plain descent — no `ChildStateSpec` wiring (detached July 2026, superseding
        // the 6.5 policy translation of pylatexenc's `make_child_parsing_state`): the
        // temporary rule's state-scoped lifecycle covers both halves of that policy at
        // every depth (see the type docs).
        let (id, _delta) = cx.parse_group(
            contents_state,
            &open,
            rule,
            ChildStateSpec::inherit(),
            None,
        )?;

        // Content: the option group's children, or a lone protective child group's.
        // The ids come from a driver-factory parse, i.e. through outer-layer hands:
        // a bogus id degrades to a zero-child region rather than panicking — it still
        // lands in the argument's node region, where `builder.add` diagnoses it
        // ([§dd-dr:panic-policy] staged-id rule).
        let (content_parent, content_len) = {
            let staged = cx.staged_nodes();
            let children = staged.get(id).map(|view| view.children()).unwrap_or(&[]);
            let unwrapped = match (self.unwrap_lone_group, children) {
                (Some(protective), [only]) => staged
                    .get(*only)
                    .is_some_and(|inner| {
                        matches!(
                            inner.kind(),
                            NodeKind::Group(data) if data.group_type == Some(protective)
                        )
                    })
                    .then_some(*only),
                _ => None,
            };
            let parent = unwrapped.unwrap_or(id);
            let len = staged
                .get(parent)
                .map(|view| view.children().len() as u32)
                .unwrap_or(0);
            (parent, len)
        };
        noise.nodes.push(id);
        Ok(Some(ParsedArgumentNodes::new(
            noise.nodes,
            ContentNodes::InChildrenOf(content_parent, 0..content_len),
            Default::default(),
        )))
    }

    /// Optional: an absent argument is a valid, silent outcome.
    ///
    /// This is the trait's default answer, stated explicitly because it feeds the
    /// spec-level
    /// [`requires_content`](crate::core::specs::CallableSpec::requires_content), which
    /// decides whether the callable may be used bare in expression position.
    fn can_match_empty(&self) -> bool {
        true
    }
}

/// An optional argument that is a literal marker: the `*` of `\section*{Title}`, or any
/// other fixed run of characters.
///
/// The argument is present exactly when the marker's characters come next, after any
/// whitespace and comments in front of it. They must be consecutive, with nothing
/// between them: for the marker `!!`, `\m !!` matches but `\m ! !` does not. The marker
/// is staged as a single `Chars` node, and that node is the argument's content.
///
/// When the marker is not there the argument is absent — silently, with nothing consumed
/// and no diagnostic. This is the parser behind the latexlike argument codes `"s"`,
/// `"*"` and `"t<c>"` (pylatexenc's `LatexOptionalCharsMarkerParser`); the full code
/// table is on [`argument_specs`](crate::latexlike::argument_specs).
///
/// The marker is matched against the raw characters of the source, under the state
/// [`marker_scan_state_delta`] derives: a character the argument's state would read as
/// a specials trigger, a group delimiter other than the enclosing group's close, or a
/// command escape still matches a marker spelled with it. The whitespace and comments
/// ahead of the marker are scanned under the argument's own state as usual, so a
/// comment there is noise rather than a marker's first character.
pub struct MarkerArgumentParser {
    marker: Box<str>,
}

impl MarkerArgumentParser {
    /// An optional literal marker such as `*`.
    ///
    /// `marker` must not be empty. An empty marker is not rejected here: it is reported
    /// as an implementation error when the parser runs.
    pub fn new(marker: impl Into<Box<str>>) -> MarkerArgumentParser {
        MarkerArgumentParser { marker: marker.into() }
    }
}

impl<L: Lang> ArgumentParser<L> for MarkerArgumentParser
where
    ArgumentExt<L>: Default,
{
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        _spec: &ArgumentSpec<L>,
    ) -> ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
        // Spec-author contract, validated where the parser runs
        // ([§dd-dr:panic-policy]: an outer-layer contract violation is an `Err`).
        let Some(first_char) = self.marker.chars().next() else {
            return Err(cx.implementation_error_with_kind(
                ImplementationErrorKind::MisconfiguredParser,
                "Misconfigured argument parser ‘MarkerArgumentParser’: the marker \
                 may not be empty",
                cx.here(),
            ));
        };
        let mut noise = scan_argument_noise(cx)?;
        // An unusable stop position (end of input, or a tolerated token error the
        // enclosing loop will diagnose) is the absent path, before any raw re-read.
        if noise.next.is_none() {
            noise.rewind(cx);
            return Ok(None);
        }
        // The marker is matched against the raw characters: the noise scan's stop token
        // is re-read under the marker-scan state ([`marker_scan_state_delta`]), where a
        // specials trigger or a group opener spelled like the marker is a plain `Char`.
        let scan_state = cx.derive_state(&marker_scan_state_delta())?;
        let Some(first) = cx.probe_token(&scan_state)? else {
            noise.rewind(cx);
            return Ok(None);
        };
        if !matches!(cx.tokens.token_kind(&first), TokenKind::Char(c) if c == first_char) {
            noise.rewind(cx);
            return Ok(None);
        }
        let start = cx.tokens.position_at(&first, TokenEdge::Start);
        let mut end = cx.tokens.position_at(&first, TokenEdge::EndPastPostSpace);
        cx.tokens.move_to(&first, TokenEdge::EndPastPostSpace);
        for expected in self.marker.chars().skip(1) {
            let Some(token) = cx.probe_token(&scan_state)? else {
                noise.rewind(cx);
                return Ok(None);
            };
            // Consecutive means: same character, and the token's pre-space edge is
            // exactly where the run has reached (no whitespace in between).
            let continues_marker =
                matches!(cx.tokens.token_kind(&token), TokenKind::Char(c) if c == expected)
                    && cx.tokens.position_at(&token, TokenEdge::StartBeforePreSpace) == end
                    && cx.tokens.position_at(&token, TokenEdge::Start) == end;
            if !continues_marker {
                noise.rewind(cx);
                return Ok(None);
            }
            end = cx.tokens.position_at(&token, TokenEdge::EndPastPostSpace);
            cx.tokens.move_to(&token, TokenEdge::EndPastPostSpace);
        }
        let span = cx.source_span_within(&start, &end)?;
        stage_pre_space(cx, &mut noise.nodes, &first)?;
        // The node covers one token per marker character, so its content is not a
        // span for a language with
        // [`OBEYS_SPAN_TILING`](crate::state::Lang::OBEYS_SPAN_TILING) `= false`:
        // there the recorded span is only what the reader *describes* for the stretch,
        // and the marker's tokens need not form one contiguous stretch of one source.
        // What was read is known exactly — every token was checked to spell the
        // expected character, consecutively — so the marker itself is the text.
        let content = match L::OBEYS_SPAN_TILING {
            true => TextContent::Spanned(span.span()),
            false => TextContent::Owned(self.marker.clone()),
        };
        noise.nodes.push(stage(cx, NodeKind::chars(content), span)?);
        Ok(Some(region_with_last_as_content(mem::take(&mut noise.nodes))))
    }

    /// Optional: an absent argument is a valid, silent outcome.
    ///
    /// This is the trait's default answer, stated explicitly because it feeds the
    /// spec-level
    /// [`requires_content`](crate::core::specs::CallableSpec::requires_content), which
    /// decides whether the callable may be used bare in expression position.
    fn can_match_empty(&self) -> bool {
        true
    }
}

// Manual Debug impls where derives would demand `L:` bounds.

impl<L: Lang> fmt::Debug for GroupArgumentParser<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("GroupArgumentParser");
        match &self.form {
            GroupArgumentForm::Class(group_type) => s.field("group_type", group_type),
            GroupArgumentForm::Rules(rules) => s.field("rules", rules),
        };
        s.field("expression_fallback", &self.expression_fallback)
            .field("require_adjacent", &self.require_adjacent)
            .finish()
    }
}

impl<L: Lang> fmt::Debug for OptionalGroupArgumentParser<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OptionalGroupArgumentParser")
            .field("rules", &self.rules)
            .field("unwrap_lone_group", &self.unwrap_lone_group)
            .field("require_adjacent", &self.require_adjacent)
            .finish()
    }
}

impl fmt::Debug for MarkerArgumentParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkerArgumentParser").field("marker", &self.marker).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        ChildStateSpec, ConstructParser, ImplementationError, NodesParser, StopCause, StopSpec,
        UnclosedGroup, UnclosedGroupFound,
    };
    use super::*;
    use crate::source::Span;
    use crate::engine::{ParseResult, ParserSession, ResolvedCallable};
    use crate::error::{ParseError, Recovery};
    use crate::scopes::{CallableQuery, CallableSyntax, Package, ScopeStack};
    use crate::node::NodeRef;
    use crate::source::Source;
    use crate::spec::{CallableSpec, FrameRole, StandaloneArgumentsSpec, StdCallableSpec};
    use crate::state::{ParsingState, StateData};
    use crate::token::{
        CommandRule, CommandRules, CommentRule, CommentRules, ForbiddenCharsRules, GroupRules,
        ParagraphRules, SpecialsRules, StdToken, StdTokenReader, TokenKind,
        TokenListReader, TokenReader, TokenRules, WhitespaceRules,
    };
    use alloc::string::ToString;
    use alloc::vec;

    const GT_BRACE: u32 = 0;
    const GT_OPTION: u32 = 2;
    const GT_PAREN: u32 = 3;
    const CT_MACRO: u32 = 10;

    /// Test lang resolving `Command` tokens against the state's libraries under the
    /// `CT_MACRO` form (the preset resolution pattern of the 6.4 tests).
    #[derive(Debug, Clone, Copy)]
    struct ArgLang;
    impl Lang for ArgLang {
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
        type Driver = ArgDriver;
        fn make_node_ext(
            _kind: &crate::node::NodeKind<Self>,
            _span: &crate::source::SourceSpan<Self::SourceOrigin>,
            _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
            _children: crate::node::StagedChildren<'_, Self>,
        ) -> Result<(), crate::node::NodeBuildError> {
            Ok(())
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct ArgDriver {
        recovery: Recovery,
    }

    impl ParseDriver<ArgLang> for ArgDriver {
        fn recovery(&self) -> Recovery {
            self.recovery
        }

        fn resolve_command(
            &self,
            state: &ParsingState<ArgLang>,
            token: &StdToken<ArgLang>,
            tokens: &dyn TokenReader<'_, ArgLang>,
        ) -> Result<CommandResolution<ArgLang>, crate::error::ParseError> {
            let TokenKind::Command { name, escape_char } = tokens.token_kind(token) else {
                return Ok(CommandResolution::Unresolved { detail: None });
            };
            let query =
                CallableQuery::new(CT_MACRO, name, CallableSyntax::Command { escape_char });
            Ok(match state.scopes().retrieve_spec(&query, state) {
                Ok(resolved) => resolved
                    .map(|spec| ResolvedCallable { callable_type: CT_MACRO, spec })
                    .into(),
                Err(error) => {
                    CommandResolution::Unresolved { detail: Some(error.to_string()) }
                }
            })
        }
    }

    fn rules() -> TokenRules<ArgLang> {
        TokenRules {
            whitespace: WhitespaceRules { enabled: true, chars: " \t\n".into() },
            paragraphs: ParagraphRules { enabled: true },
            groups: GroupRules {
                enabled: true,
                rules: vec![Arc::new(GroupRule {
                    group_type: GT_BRACE,
                    open: "{".into(),
                    close: "}".into(),
                })],
                temporary: Vec::new(),
                expecting_close: None,
            },
            commands: CommandRules {
                enabled: true,
                rules: vec![Arc::new(CommandRule {
                    escape_char: '\\',
                    name_chars: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ".into(),
                })],
            },
            comments: CommentRules {
                enabled: true,
                rules: vec![Arc::new(CommentRule { start: "%".into() })],
            },
            specials: SpecialsRules { enabled: true },
            forbidden_chars: ForbiddenCharsRules { chars: "".into() },
        }
    }

    // --- spec builders ----------------------------------------------------------------

    fn brace_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(GroupArgumentParser::new(GT_BRACE))))
    }

    fn option_rule() -> Arc<GroupRule<ArgLang>> {
        Arc::new(GroupRule { group_type: GT_OPTION, open: "[".into(), close: "]".into() })
    }

    fn optional_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(OptionalGroupArgumentParser::new(option_rule()))))
    }

    fn optional_arg_unwrapping() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(
            OptionalGroupArgumentParser::new(option_rule()).with_unwrap_lone_group(GT_BRACE),
        )))
    }

    fn paren_rule() -> Arc<GroupRule<ArgLang>> {
        Arc::new(GroupRule { group_type: GT_PAREN, open: "(".into(), close: ")".into() })
    }

    fn rule_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(GroupArgumentParser::with_rule(paren_rule()))))
    }

    fn rule_arg_with_fallback() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(
            GroupArgumentParser::with_rule(paren_rule()).with_expression_fallback(true),
        )))
    }

    fn brace_arg_without_fallback() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(
            GroupArgumentParser::new(GT_BRACE).with_expression_fallback(false),
        )))
    }

    fn adjacent_optional_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(
            OptionalGroupArgumentParser::new(option_rule()).require_adjacent(),
        )))
    }

    fn adjacent_brace_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(
            GroupArgumentParser::new(GT_BRACE).require_adjacent(),
        )))
    }

    fn marker_arg(marker: &str) -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(MarkerArgumentParser::new(marker))))
    }

    fn expression_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(ExpressionParser::new())))
    }

    /// A state whose library defines each named macro with the given argument specs.
    fn state_with(
        macros: &[(&str, Vec<Arc<ArgumentSpec<ArgLang>>>)],
    ) -> Arc<ParsingState<ArgLang>> {
        state_with_specs(
            &macros
                .iter()
                .map(|(name, arguments)| {
                    let spec: Arc<dyn CallableSpec<ArgLang>> =
                        Arc::new(StdCallableSpec { arguments: arguments.clone(), ..Default::default() });
                    (*name, spec)
                })
                .collect::<Vec<_>>(),
        )
    }

    fn state_with_specs(
        macros: &[(&str, Arc<dyn CallableSpec<ArgLang>>)],
    ) -> Arc<ParsingState<ArgLang>> {
        let mut lib = Package::new("test-macros");
        for (name, spec) in macros {
            lib.insert(CT_MACRO, *name, Arc::clone(spec));
        }
        let mut scopes = ScopeStack::new();
        scopes.push(Arc::new(lib));
        Arc::new(ParsingState::new(StateData { rules: rules(), scopes, mode: (), ext: () }))
    }

    // --- harness (the 6.2 driving pattern, compact) -------------------------------------

    struct Parsed {
        result: ParseResult<ArgLang>,
        pos: usize,
    }

    impl fmt::Debug for Parsed {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Parsed")
                .field("result", &self.result)
                .field("pos", &self.pos)
                .finish()
        }
    }

    /// Drive a `NodesParser` to end of input over `tokens`, stage the outcome under a
    /// root `List` spanning the parsed extent, freeze, and run the invariant checker.
    fn try_run<'s>(
        source: &'s Arc<Source>,
        tokens: &mut dyn TokenReader<'s, ArgLang>,
        state: &Arc<ParsingState<ArgLang>>,
        recovery: Recovery,
    ) -> Result<Parsed, ParseError> {
        let mut session = ParserSession::new();
        let driver = ArgDriver { recovery };
        let mut cx =
            ParseContext::new(tokens, Arc::clone(state), &mut session, &driver);
        let mut parser = NodesParser::new(StopSpec::none())
            .with_child_states(ChildStateSpec::inherit());
        let (outcome, delta) = parser.parse(&mut cx)?;
        assert_eq!(outcome.stop, StopCause::EndOfInput);
        assert!(delta.is_none());
        // The reader's position, as a byte offset, through its own answer.
        let pos = cx.here().start();
        let root_span = {
            let staged = session.builder.staged_nodes();
            match (outcome.nodes.first(), outcome.nodes.last()) {
                (Some(&first), Some(&last)) => Span::new(
                    staged.get(first).unwrap().span().start(),
                    staged.get(last).unwrap().span().end(),
                ),
                _ => Span::empty(0),
            }
        };
        let root = session.builder.add(
            NodeKind::list(),
            SourceSpan::new(source, root_span),
            Arc::clone(state),
            outcome.nodes, (), (),
        ).unwrap();
        let result = session.finish(root).unwrap();
        crate::node::check_tree_invariants(&result.tree);
        Ok(Parsed { result, pos })
    }

    /// [`try_run`] over a `StdTokenReader` — the driver for tests whose tokenization is
    /// state-dependent (optional-argument probing, per-argument rule deltas): a
    /// pre-scanned token list cannot re-tokenize under momentary states
    /// (`TokenListReader`'s documented fidelity limit).
    fn parse_std(
        content: &str,
        state: &Arc<ParsingState<ArgLang>>,
        recovery: Recovery,
    ) -> Parsed {
        let source: Arc<Source> = Arc::new(Source::new(content));
        let mut reader = StdTokenReader::new(&source);
        try_run(&source, &mut reader, state, recovery).expect("parse")
    }

    /// Run against both readers (report R6) and assert they agree; for content whose
    /// tokenization is state-independent.
    fn parse_both(
        content: &str,
        state: &Arc<ParsingState<ArgLang>>,
        recovery: Recovery,
    ) -> Parsed {
        let source: Arc<Source> = Arc::new(Source::new(content));
        let mut std_reader = StdTokenReader::new(&source);
        let a = try_run(&source, &mut std_reader, state, recovery).expect("std reader");

        let mut scanned = Vec::new();
        let mut scanner = StdTokenReader::new(&source);
        loop {
            let token = TokenReader::next(&mut scanner, state).expect("clean scan");
            let reader: &dyn TokenReader<'_, ArgLang> = &scanner;
            let done = matches!(reader.token_kind(&token), TokenKind::EndOfStream);
            scanned.push(token);
            if done {
                break;
            }
        }
        let mut list_reader = TokenListReader::new(&source, scanned);
        let b = try_run(&source, &mut list_reader, state, recovery).expect("list reader");

        assert_eq!(a.pos, b.pos, "positions disagree on {:?}", content);
        assert_eq!(
            a.result.diagnostics.len(),
            b.result.diagnostics.len(),
            "diagnostics disagree on {:?}",
            content
        );
        assert_eq!(
            a.result.tree.node_count(),
            b.result.tree.node_count(),
            "trees disagree on {:?}",
            content
        );
        a
    }

    fn root_child(parsed: &Parsed, i: usize) -> NodeRef<'_, ArgLang> {
        parsed.result.tree.root().child(i).expect("root child")
    }

    /// The resolved content nodes of argument `i`, asserted present.
    fn content_of(callable: NodeRef<'_, ArgLang>, i: usize) -> Vec<NodeRef<'_, ArgLang>> {
        callable.argument_content_nodes(i).expect("provided argument").iter().collect()
    }

    // --- the delimited form and the expression fallback ---------------------------------

    #[test]
    fn brace_group_arguments_designate_group_children_as_content() {
        let st = state_with(&[("frac", vec![brace_arg(), brace_arg()])]);
        let parsed = parse_both(r"\frac{a}{b} x", &st, Recovery::Strict);

        let frac = root_child(&parsed, 0);
        assert!(frac.is_callable());
        assert_eq!(frac.name(), Some("frac"));
        assert_eq!(frac.span().range(), 0..11);
        // (Trigger post-space now lives in the Lang-owned invocation-syntax
        // payload — `()` here; the latexlike payload tests pin it.)
        // Children = the two argument regions (raw-syntax view).
        assert_eq!(frac.child_count(), 2);
        assert_eq!(frac.child(0).unwrap().group_delimiters(), Some(("{", "}")));

        // Content: the groups' children, braces excluded — parser-designated.
        let content0 = content_of(frac, 0);
        assert_eq!(content0.len(), 1);
        assert_eq!(content0[0].chars(), Some("a"));
        assert_eq!(content_of(frac, 1)[0].chars(), Some("b"));

        // The whitespace after the last argument is sibling content, not post-space.
        assert_eq!(root_child(&parsed, 1).chars(), Some(" x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn single_token_fallback_stages_whitespace_as_region_noise() {
        let st = state_with(&[("frac", vec![brace_arg(), brace_arg()])]);
        let parsed = parse_both(r"\frac 1 2", &st, Recovery::Strict);

        let frac = root_child(&parsed, 0);
        assert_eq!(frac.span().range(), 0..9);
        // The name-terminating whitespace is the recorded post-space — between the
        // name and the first region ([§dd-dr:nodes] invariant 3 as amended).
        // Children: "1", the inter-argument whitespace node, "2".
        assert_eq!(frac.child_count(), 3);
        assert_eq!(frac.child(0).unwrap().chars(), Some("1"));
        assert_eq!(frac.child(1).unwrap().chars(), Some(" "));
        assert_eq!(frac.child(2).unwrap().chars(), Some("2"));

        // Regions: arg 0 = ["1"]; arg 1 = [" ", "2"] with only "2" as content.
        let region1: Vec<_> = frac.argument_nodes(1).unwrap().iter().collect();
        assert_eq!(region1.len(), 2);
        let content1 = content_of(frac, 1);
        assert_eq!(content1.len(), 1);
        assert_eq!(content1[0].chars(), Some("2"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn expression_fallback_dispatches_a_full_invocation() {
        let st =
            state_with(&[("frac", vec![brace_arg(), brace_arg()]), ("alpha", vec![])]);
        let parsed = parse_both(r"\frac1\alpha", &st, Recovery::Strict);

        let frac = root_child(&parsed, 0);
        assert_eq!(frac.span().range(), 0..12);
        let content1 = content_of(frac, 1);
        assert_eq!(content1.len(), 1);
        assert!(content1[0].is_callable());
        assert_eq!(content1[0].name(), Some("alpha"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    // --- the expression-fallback knob (uniform across forms) ----------------------------

    #[test]
    fn class_form_without_fallback_diagnoses_instead_of_taking_an_expression() {
        let st = state_with(&[("m", vec![brace_arg_without_fallback()])]);

        // The delimited path is untouched by the knob.
        let parsed = parse_both(r"\m{ab} x", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        let content = content_of(m, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("ab"));
        assert!(parsed.result.diagnostics.is_empty());

        // Where the class form would fall back (`\frac12`-style), off means missing:
        // diagnosed, absent, the would-be expression left as enclosing content.
        let parsed = parse_both(r"\m x", &st, Recovery::Tolerant);
        let m = root_child(&parsed, 0);
        assert!(!m.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some("x"));
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let diagnostic = parsed.result.diagnostics.iter().next().unwrap();
        assert_eq!(diagnostic.identifier(), MissingMandatoryArgument::IDENTIFIER);

        // Strict aborts on the same shape.
        let source: Arc<Source> = Arc::new(Source::new(r"\m x"));
        let mut reader = StdTokenReader::new(&source);
        let err = try_run(&source, &mut reader, &st, Recovery::Strict).unwrap_err();
        assert_eq!(err.identifier(), MissingMandatoryArgument::IDENTIFIER);
    }

    #[test]
    fn rule_form_with_fallback_takes_a_single_expression() {
        let st = state_with(&[("m", vec![rule_arg_with_fallback()]), ("alpha", vec![])]);

        // The minted-rule delimited path is untouched by the knob.
        let parsed = parse_std(r"\m(ab)", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(m.child(0).unwrap().group_delimiters(), Some(("(", ")")));
        let content = content_of(m, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("ab"));
        assert!(parsed.result.diagnostics.is_empty());

        // No minted opener: the argument is the next single expression
        // (`\frac12`-style), instead of the rule form's default missing-mandatory.
        let parsed = parse_std(r"\m x", &st, Recovery::Strict);
        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("x"));
        assert!(parsed.result.diagnostics.is_empty());

        // A full invocation works as the fallback expression too.
        let parsed = parse_std(r"\m\alpha", &st, Recovery::Strict);
        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].name(), Some("alpha"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn rule_form_fallback_on_a_foreign_group_designates_the_whole_node() {
        // `{ab}` is not the minted `(`…`)` form, so it arrives via the expression
        // fallback: the group *node* is the content, braces included — the
        // designation contrast documented on the type (delimited form: children;
        // fallback: the node).
        let st = state_with(&[("m", vec![rule_arg_with_fallback()])]);
        let parsed = parse_std(r"\m{ab}", &st, Recovery::Strict);

        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 1);
        assert!(content[0].is_group());
        assert_eq!(content[0].group_delimiters(), Some(("{", "}")));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn rule_form_fallback_parses_without_the_minted_rule() {
        // The fallback expression parses under the plain argument state: the minted
        // rule's spellings are ordinary chars there — `)` is a one-char expression,
        // never a stray close of a group that never opened.
        let st = state_with(&[("m", vec![rule_arg_with_fallback()])]);
        let parsed = parse_std(r"\m )x", &st, Recovery::Strict);

        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some(")"));
        assert_eq!(root_child(&parsed, 1).chars(), Some("x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn rule_form_default_diagnoses_missing_without_fallback() {
        // `with_rule`'s default: no fallback (pylatexenc's required-delimited) —
        // `\m x` diagnoses and leaves `x` alone.
        let st = state_with(&[("m", vec![rule_arg()])]);
        let parsed = parse_std(r"\m x", &st, Recovery::Tolerant);

        let m = root_child(&parsed, 0);
        assert!(!m.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some("x"));
        assert_eq!(parsed.result.diagnostics.len(), 1);
    }

    #[test]
    fn comments_between_arguments_are_region_noise() {
        let st = state_with(&[("frac", vec![brace_arg(), brace_arg()])]);
        let parsed = parse_both("\\frac %half\n{1}{2}", &st, Recovery::Strict);

        let frac = root_child(&parsed, 0);
        assert_eq!(frac.span().range(), 0..18);
        // Arg 0's region: the comment node, then the group; content = the group's
        // children only (noise kept, out of content's way).
        let region0: Vec<_> = frac.argument_nodes(0).unwrap().iter().collect();
        assert_eq!(region0.len(), 2);
        assert!(region0[0].is_comment());
        assert_eq!(
            region0[0].comment().map(|data| data.content.resolve(region0[0].source())),
            Some("half")
        );
        assert!(region0[1].is_group());
        let content0 = content_of(frac, 0);
        assert_eq!(content0.len(), 1);
        assert_eq!(content0[0].chars(), Some("1"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    // --- markers -------------------------------------------------------------------------

    #[test]
    fn star_marker_present_is_a_chars_content_node() {
        let st = state_with(&[(
            "section",
            vec![
                Arc::new(
                    ArgumentSpec::new(Arc::new(MarkerArgumentParser::new("*")), "star"),
                ),
                brace_arg(),
            ],
        )]);
        let parsed = parse_both(r"\section*{T}", &st, Recovery::Strict);

        let section = root_child(&parsed, 0);
        assert_eq!(section.span().range(), 0..12);
        assert_eq!(section.child_count(), 2);
        let star = content_of(section, 0);
        assert_eq!(star.len(), 1);
        assert_eq!(star[0].chars(), Some("*"));
        // By-name access through the self-describing record.
        let args = section.arguments().unwrap();
        assert!(args.get_named("star").unwrap().is_provided());
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn absent_marker_is_silent() {
        let st = state_with(&[("section", vec![marker_arg("*"), brace_arg()])]);
        let parsed = parse_both(r"\section{T}", &st, Recovery::Strict);

        let section = root_child(&parsed, 0);
        let args = section.arguments().unwrap();
        assert!(!args.get(0).unwrap().is_provided());
        assert!(args.get(1).unwrap().is_provided());
        assert_eq!(section.child_count(), 1); // only the title group
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn marker_after_whitespace_stages_the_noise_node() {
        // The marker's pre-space becomes region noise (`\x{a} *`: the space belongs to
        // the marker's region, the marker node is the content).
        let st = state_with(&[("x", vec![brace_arg(), marker_arg("*")])]);
        let parsed = parse_both(r"\x{a} *", &st, Recovery::Strict);

        let x = root_child(&parsed, 0);
        assert_eq!(x.span().range(), 0..7);
        let region1: Vec<_> = x.argument_nodes(1).unwrap().iter().collect();
        assert_eq!(region1.len(), 2);
        assert_eq!(region1[0].chars(), Some(" "));
        let content1 = content_of(x, 1);
        assert_eq!(content1.len(), 1);
        assert_eq!(content1[0].chars(), Some("*"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn multi_char_marker_matches_whole_or_not_at_all() {
        let st = state_with(&[("m", vec![marker_arg("**")])]);

        let parsed = parse_both(r"\m**z", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(content_of(m, 0)[0].chars(), Some("**"));
        assert_eq!(root_child(&parsed, 1).chars(), Some("z"));

        // A partial match consumes nothing: `*z` stays sibling content.
        let parsed = parse_both(r"\m*z", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert!(!m.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(m.child_count(), 0);
        assert_eq!(root_child(&parsed, 1).chars(), Some("*z"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    // --- optional groups (StdTokenReader only: the probe re-tokenizes) ------------------

    #[test]
    fn optional_group_present() {
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed = parse_std(r"\item[label] x", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..12);
        assert_eq!(item.child_count(), 1);
        let option = item.child(0).unwrap();
        assert_eq!(option.group_type(), Some(GT_OPTION));
        assert_eq!(option.group_delimiters(), Some(("[", "]")));
        let content = content_of(item, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("label"));
        assert_eq!(root_child(&parsed, 1).chars(), Some(" x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_group_absent_is_silent_and_consumes_nothing() {
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed = parse_std(r"\item x", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        // The trigger's own post-space; the argument-less span is the trigger's.
        assert_eq!(item.span().range(), 0..6);
        assert!(!item.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some("x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn absent_optional_probe_rewinds_and_noise_reparses_as_enclosing_content() {
        // The probe/rewind case from [§dd-dr:nodes]: the scan consumes the comment while looking
        // for `[`, finds `x`, rewinds — the same comment re-parses as sibling content,
        // and the speculatively staged nodes are dropped by the builder.
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed = parse_std("\\item % c\nx", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..6);
        assert_eq!(item.child_count(), 0);
        let comment = root_child(&parsed, 1);
        assert!(comment.is_comment());
        assert_eq!(
            comment.comment().map(|data| data.content.resolve(comment.source())),
            Some(" c")
        );
        assert_eq!(root_child(&parsed, 2).chars(), Some("x"));
        // Exactly root + callable + comment + chars: the abandoned probe nodes are gone.
        assert_eq!(parsed.result.tree.node_count(), 4);
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_lone_protective_group_designates_inner_content() {
        // `[{arg with ]}]`: the braces protect the `]`; the parser designates the
        // *inner* group's children as content at parse time ([§dd-dr:nodes] — the parse-time
        // resolution of pylatexenc's unwrap_double_group accessor hack).
        let st = state_with(&[("item", vec![optional_arg_unwrapping()])]);
        let parsed = parse_std(r"\item[{arg with ]}]", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..19);
        let content = content_of(item, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("arg with ]"));
        // The content parent is the inner brace group.
        let region = item.arguments().unwrap().get(0).unwrap().region.as_ref().unwrap();
        let parent = parsed.result.tree.node(region.content_parent());
        assert_eq!(parent.group_type(), Some(GT_BRACE));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_lone_group_with_whitespace_is_not_unwrapped() {
        // `[ {a} ]` has three interior nodes (ws, group, ws): no lone protective group,
        // content = the option group's own children.
        let st = state_with(&[("item", vec![optional_arg_unwrapping()])]);
        let parsed = parse_std(r"\item[ {a} ]", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        let content = content_of(item, 0);
        assert_eq!(content.len(), 3);
        assert!(content[1].is_group());
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_unwrap_is_opt_in() {
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed = parse_std(r"\item[{a}]", &st, Recovery::Strict);

        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 1);
        assert!(content[0].is_group());
        assert!(parsed.result.diagnostics.is_empty());
    }

    // --- the adjacency requirement (pylatexenc's `allow_pre_space=False`) --------------

    #[test]
    fn adjacent_optional_present_when_the_opener_is_immediate() {
        // The AMS `\\[2mm]` idiom: a single-character command takes no post-space, so
        // `[` directly after it is adjacent.
        let st = state_with(&[("\\", vec![adjacent_optional_arg()])]);
        let parsed = parse_std(r"\\[2mm]x", &st, Recovery::Strict);

        let linebreak = root_child(&parsed, 0);
        assert_eq!(linebreak.span().range(), 0..7);
        let content = content_of(linebreak, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("2mm"));
        assert_eq!(root_child(&parsed, 1).chars(), Some("x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn adjacent_optional_absent_after_whitespace_leaves_the_bracket_alone() {
        // pylatexenc's motivating case: `A=0 \\ [C,D]=0` in an alignment — `[C,D]`
        // is content, not a spacing argument. Silent, nothing consumed.
        let st = state_with(&[("\\", vec![adjacent_optional_arg()])]);
        let parsed = parse_std(r"A=0 \\ [C,D]=0", &st, Recovery::Strict);

        assert_eq!(root_child(&parsed, 0).chars(), Some("A=0 "));
        let linebreak = root_child(&parsed, 1);
        assert!(linebreak.is_callable());
        assert_eq!(linebreak.span().range(), 4..6);
        assert!(!linebreak.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 2).chars(), Some(" [C,D]=0"));
        assert_eq!(parsed.result.tree.node_count(), 4);
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn adjacent_optional_absent_after_a_comment() {
        // A comment separates as much as whitespace does (pylatexenc: the comment is
        // the first token, and it is no opening delimiter).
        let st = state_with(&[("\\", vec![adjacent_optional_arg()])]);
        let parsed = parse_std("\\\\%c\n[x]", &st, Recovery::Strict);

        let linebreak = root_child(&parsed, 0);
        assert_eq!(linebreak.span().range(), 0..2);
        assert!(!linebreak.arguments().unwrap().get(0).unwrap().is_provided());
        assert!(root_child(&parsed, 1).is_comment());
        assert_eq!(root_child(&parsed, 2).chars(), Some("[x]"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn adjacency_is_the_readers_classification_a_named_commands_post_space_does_not_separate() {
        // `\item [a]`: the space is the command token's own post-space (a named command
        // swallows it), so `[` carries no pre-space and is adjacent — as in pylatexenc,
        // whose tokenizer attaches the same post_space to the macro token. After a
        // brace argument, by contrast, the space belongs to nobody but the `[`.
        let st = state_with(&[
            ("item", vec![adjacent_optional_arg()]),
            ("m", vec![brace_arg(), adjacent_optional_arg()]),
        ]);

        let parsed = parse_std(r"\item [a]", &st, Recovery::Strict);
        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..9);
        assert_eq!(content_of(item, 0)[0].chars(), Some("a"));
        assert!(parsed.result.diagnostics.is_empty());

        let parsed = parse_std(r"\m{x} [a]", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..5);
        assert!(!m.arguments().unwrap().get(1).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some(" [a]"));
        assert!(parsed.result.diagnostics.is_empty());

        let parsed = parse_std(r"\m{x}[a]", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..8);
        assert_eq!(content_of(m, 1)[0].chars(), Some("a"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn adjacent_mandatory_after_whitespace_is_missing_and_nothing_is_consumed() {
        // The mandatory counterpart: whitespace before `{b}` makes the argument
        // missing — diagnosed, absent, `{b}` re-parsed as a sibling group; strict
        // aborts.
        let st = state_with(&[("m", vec![adjacent_brace_arg(), adjacent_brace_arg()])]);

        let parsed = parse_std(r"\m{a}{b}", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..8);
        assert_eq!(content_of(m, 1)[0].chars(), Some("b"));
        assert!(parsed.result.diagnostics.is_empty());

        let parsed = parse_std(r"\m{a} {b}", &st, Recovery::Tolerant);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..5);
        assert!(m.arguments().unwrap().get(0).unwrap().is_provided());
        assert!(!m.arguments().unwrap().get(1).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some(" "));
        assert!(root_child(&parsed, 2).is_group());
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let diagnostic = parsed.result.diagnostics.iter().next().unwrap();
        assert_eq!(diagnostic.identifier(), MissingMandatoryArgument::IDENTIFIER);
        // Reported where the argument should have begun: right after `{a}`.
        assert_eq!(diagnostic.span().range(), 5..5);

        let source: Arc<Source> = Arc::new(Source::new(r"\m{a} {b}"));
        let mut reader = StdTokenReader::new(&source);
        let err = try_run(&source, &mut reader, &st, Recovery::Strict).unwrap_err();
        assert_eq!(err.identifier(), MissingMandatoryArgument::IDENTIFIER);
    }

    #[test]
    fn adjacent_mandatory_fallback_expression_must_be_adjacent_too() {
        // Adjacency governs the argument whatever its form: `\m{a}b` takes `b` through
        // the expression fallback, `\m{a} b` and a comment in between do not.
        let st = state_with(&[("m", vec![brace_arg(), adjacent_brace_arg()])]);

        let parsed = parse_std(r"\m{a}bc", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..6);
        assert_eq!(content_of(m, 1)[0].chars(), Some("b"));
        assert_eq!(root_child(&parsed, 1).chars(), Some("c"));
        assert!(parsed.result.diagnostics.is_empty());

        let parsed = parse_std(r"\m{a} bc", &st, Recovery::Tolerant);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..5);
        assert!(!m.arguments().unwrap().get(1).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some(" bc"));
        assert_eq!(parsed.result.diagnostics.len(), 1);

        let parsed = parse_std("\\m{a}%c\nb", &st, Recovery::Tolerant);
        let m = root_child(&parsed, 0);
        assert_eq!(m.span().range(), 0..5);
        assert!(!m.arguments().unwrap().get(1).unwrap().is_provided());
        assert!(root_child(&parsed, 1).is_comment());
        assert_eq!(root_child(&parsed, 2).chars(), Some("b"));
        assert_eq!(parsed.result.diagnostics.len(), 1);
    }

    #[test]
    fn optional_brackets_balance_into_nested_groups() {
        // User-decided (July 2026, 6.5 review): pylatexenc parity — the minted rule is
        // in force for the group's contents, so nested brackets balance into ONE
        // argument with nested group nodes (shape verified against pylatexenc 3.0a33
        // on this exact input; supersedes the briefly-shipped first-`]`-closes rule).
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed =
            parse_std(r"\item[with[recursive[use]of]brackets] x", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..37);
        assert_eq!(item.child_count(), 1);
        let option = item.child(0).unwrap();
        assert_eq!(option.span().range(), 5..37);
        assert_eq!(option.group_type(), Some(GT_OPTION));

        // Content = the option group's children: chars, nested group, chars.
        let content = content_of(item, 0);
        assert_eq!(content.len(), 3);
        assert_eq!(content[0].chars(), Some("with"));
        assert_eq!(content[2].chars(), Some("brackets"));
        let nested = content[1];
        assert!(nested.is_group());
        assert_eq!(nested.span().range(), 10..28);
        assert_eq!(nested.group_type(), Some(GT_OPTION));
        assert_eq!(nested.child_count(), 3);
        assert_eq!(nested.child(0).unwrap().chars(), Some("recursive"));
        assert_eq!(nested.child(2).unwrap().chars(), Some("of"));
        let deep = nested.child(1).unwrap();
        assert_eq!(deep.span().range(), 20..25);
        assert_eq!(deep.child(0).unwrap().chars(), Some("use"));

        assert_eq!(root_child(&parsed, 1).chars(), Some(" x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_brace_protection_reaches_nested_bracket_levels() {
        // The temporary-rule lifecycle (user-decided July 2026, DESIGN_RATIONALE.md
        // [§dd-dr:parsers-engine]): the brace descent at bracket depth two strips the minted rule, so its
        // `]` is an ordinary character — beyond pylatexenc, whose one-level policy
        // mangles exactly this shape (3.0a33-checked: childless nested group, leaked
        // `]`).
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed = parse_std(r"\item[a[b{c]}]] x", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..15);
        let content = content_of(item, 0);
        assert_eq!(content.len(), 2);
        assert_eq!(content[0].chars(), Some("a"));
        let nested = content[1];
        assert_eq!(nested.span().range(), 7..14);
        assert_eq!(nested.group_type(), Some(GT_OPTION));
        assert_eq!(nested.child_count(), 2);
        assert_eq!(nested.child(0).unwrap().chars(), Some("b"));
        let brace = nested.child(1).unwrap();
        assert_eq!(brace.span().range(), 9..13);
        assert_eq!(brace.group_type(), Some(GT_BRACE));
        assert_eq!(brace.child(0).unwrap().chars(), Some("c]"));

        assert_eq!(root_child(&parsed, 1).chars(), Some(" x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_brackets_still_balance_after_a_protective_group() {
        // Stripping happens in the *interior* derivation; the contents level keeps its
        // own state structurally, so the minted rule is back in force after a brace
        // group closes — nothing needs restoring.
        let st = state_with(&[("item", vec![optional_arg()])]);
        let parsed = parse_std(r"\item[a{b}[c]d] x", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..15);
        let content = content_of(item, 0);
        assert_eq!(content.len(), 4);
        assert_eq!(content[0].chars(), Some("a"));
        assert_eq!(content[1].group_type(), Some(GT_BRACE));
        assert_eq!(content[1].span().range(), 7..10);
        assert_eq!(content[2].group_type(), Some(GT_OPTION));
        assert_eq!(content[2].span().range(), 10..13);
        assert_eq!(content[3].chars(), Some("d"));

        assert_eq!(root_child(&parsed, 1).chars(), Some(" x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn optional_child_invocation_brace_arguments_protect_by_stripping() {
        // The invocation inherits the contents state (no ChildStateSpec revert since
        // the July 2026 detach — its non-group tokens see the minted rule, the decided
        // narrow divergence from pylatexenc); its *brace argument* installs a
        // non-temporary expected close, so the derivation strips the minted rule and
        // `]` inside the braces is an ordinary character that cannot close the option.
        let st = state_with(&[("item", vec![optional_arg()]), ("m", vec![brace_arg()])]);
        let parsed = parse_std(r"\item[\m{a]b}] x", &st, Recovery::Strict);

        let item = root_child(&parsed, 0);
        assert_eq!(item.span().range(), 0..14);
        let content = content_of(item, 0);
        assert_eq!(content.len(), 1);
        let m = content[0];
        assert_eq!(m.name(), Some("m"));
        assert_eq!(content_of(m, 0)[0].chars(), Some("a]b"));
        assert_eq!(root_child(&parsed, 1).chars(), Some(" x"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn brackets_as_language_groups_defeat_brace_protection_by_design() {
        // User-decided (July 2026, Action-06 review; DESIGN_RATIONALE [§dd-dr:parsers-engine]): brace
        // protection works because the *reverted* argument state reads `]` as an
        // ordinary character. When the language's own base rules class `[`/`]` as a
        // genuine group pairing, the reverted state reads `]` as a real group-close
        // token — `\item[{a]b}]` must then genuinely fail (stray-close unwinding, with
        // diagnostics), exactly like `{a]b}` anywhere else in that language.
        const GT_BRACKET: u32 = 3;
        let mut bracket_rules = rules();
        bracket_rules.groups.rules.push(Arc::new(GroupRule {
            group_type: GT_BRACKET,
            open: "[".into(),
            close: "]".into(),
        }));
        let mut lib = Package::new("test-macros");
        lib.insert(
            CT_MACRO,
            "item",
            Arc::new(StdCallableSpec { arguments: vec![optional_arg_unwrapping()], ..Default::default() })
                as Arc<dyn CallableSpec<ArgLang>>,
        );
        let mut scopes = ScopeStack::new();
        scopes.push(Arc::new(lib));
        let st = Arc::new(ParsingState::new(StateData {
            rules: bracket_rules,
            scopes,
            mode: (),
            ext: (),
        }));

        // The plain case is unaffected: the minted option rule is prepended and wins
        // the same-spelling tie in the contents state.
        let clean = parse_std(r"\item[a] x", &st, Recovery::Strict);
        assert!(clean.result.diagnostics.is_empty());
        assert_eq!(content_of(root_child(&clean, 0), 0)[0].chars(), Some("a"));

        // The would-be-protected case fails for real.
        let content = r"\item[{a]b}]";
        let source: Arc<Source> = Arc::new(Source::new(content));
        let mut reader = StdTokenReader::new(&source);
        let mut session = ParserSession::new();
        let driver = ArgDriver { recovery: Recovery::Tolerant };
        let mut cx = ParseContext::new(
            &mut reader,
            Arc::clone(&st),
            &mut session,
            &driver);
        let mut parser =
            NodesParser::new(StopSpec::none()).with_child_states(ChildStateSpec::inherit());
        let (outcome, _delta) = parser.parse(&mut cx).expect("tolerant parse");

        // The brace group closed early at the stray `]` (which the option level then
        // claimed as its close), so the later `}` has no owner and escapes to this
        // root loop — the input does not silently hold together.
        assert!(matches!(
            outcome.stop,
            StopCause::UnexpectedGroupClose { .. }
        ));
        drop(cx);
        assert!(session.diagnostics.has_errors());
        assert!(session.diagnostics.conditions::<UnclosedGroup>().any(|c| {
            c.expected_close == "}" && c.found == UnclosedGroupFound::StrayClose
        }));
    }

    // --- missing-mandatory recovery ------------------------------------------------------

    #[test]
    fn missing_mandatory_is_diagnosed_and_absent() {
        let st = state_with(&[(
            "frac",
            vec![
                brace_arg(),
                Arc::new(ArgumentSpec::new(
                    GroupArgumentParser::new(GT_BRACE),
                    "denominator",
                )),
            ],
        )]);
        let parsed = parse_std(r"\frac{a}", &st, Recovery::Tolerant);

        let frac = root_child(&parsed, 0);
        assert_eq!(frac.span().range(), 0..8);
        let args = frac.arguments().unwrap();
        assert!(args.get(0).unwrap().is_provided());
        assert!(!args.get(1).unwrap().is_provided());
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let condition = parsed
            .result
            .diagnostics
            .iter()
            .next()
            .unwrap()
            .data()
            .downcast_ref::<MissingMandatoryArgument>()
            .unwrap();
        assert_eq!(condition.argument_name.as_deref(), Some("denominator"));

        // Strict mode aborts instead.
        let source: Arc<Source> = Arc::new(Source::new(r"\frac{a}"));
        let mut reader = StdTokenReader::new(&source);
        let err = try_run(&source, &mut reader, &st, Recovery::Strict).unwrap_err();
        let condition = err.data().downcast_ref::<MissingMandatoryArgument>().unwrap();
        assert_eq!(condition.argument_name.as_deref(), Some("denominator"));
    }

    #[test]
    fn missing_mandatory_at_an_enclosing_group_close() {
        // `{\frac}`: the close is the enclosing group's business — both arguments are
        // reported missing without consuming it, and the group closes normally.
        let st = state_with(&[("frac", vec![brace_arg(), brace_arg()])]);
        let parsed = parse_std(r"{\frac}", &st, Recovery::Tolerant);

        let group = root_child(&parsed, 0);
        assert!(group.is_group());
        assert_eq!(group.span().range(), 0..7);
        assert_eq!(group.group_delimiters(), Some(("{", "}")));
        let frac = group.child(0).unwrap();
        assert!(frac.is_callable());
        assert_eq!(frac.span().range(), 1..6);
        assert!(frac.arguments().unwrap().iter().all(|arg| !arg.is_provided()));
        assert_eq!(parsed.result.diagnostics.len(), 2);
    }

    #[test]
    fn unrecoverable_token_error_while_probing_aborts_even_tolerant() {
        // The probe_token recoverability rule ([§dd-dr:errors]): a token error carrying no recovery
        // must abort even under Tolerant — reporting the argument absent instead would
        // record a spurious missing-argument diagnostic before the enclosing loop's
        // re-read aborted anyway.
        use crate::source::SourcePos;
        use crate::token::{
            EndOfStreamAfterEscape, StdStreamPosition, StdToken, StdTokenReader, TokenEdge,
            TokenError, TokenErrorKind, TokenKind, TokenResult,
        };

        /// Every read fails, unrecoverably; everything else is the inner reader's.
        struct BrokenReader<'s> {
            inner: StdTokenReader<'s>,
        }

        impl<'s> BrokenReader<'s> {
            /// Delegation goes through a `dyn` view: the inner reader's `TokenReader` impl is
            /// generic over the language, which plain method syntax cannot infer here.
            fn inner(&self) -> &dyn TokenReader<'s, ArgLang> {
                &self.inner
            }

            fn inner_mut(&mut self) -> &mut dyn TokenReader<'s, ArgLang> {
                &mut self.inner
            }
        }

        impl<'s> TokenReader<'s, ArgLang> for BrokenReader<'s> {
            fn peek(
                &mut self,
                _state: &Arc<ParsingState<ArgLang>>,
            ) -> TokenResult<ArgLang, StdToken<ArgLang>> {
                Err(TokenError::new(
                    TokenErrorKind::EndOfStreamAfterEscape(EndOfStreamAfterEscape::new(
                        '\\',
                    )),
                    SourceSpan::new(self.inner.source(), Span::new(0, 1)),
                    None, // unrecoverable
                ))
            }


            fn move_to(&mut self, tok: &StdToken<ArgLang>, edge: TokenEdge) {
                self.inner_mut().move_to(tok, edge);
            }

            fn move_to_position(&mut self, at: &StdStreamPosition) {
                self.inner_mut().move_to_position(at);
            }

            fn token_kind<'t>(&self, tok: &'t StdToken<ArgLang>) -> TokenKind<'t, ArgLang>
            where
                's: 't,
            {
                self.inner().token_kind(tok)
            }

            fn source_span_between(
                &self,
                tok: &StdToken<ArgLang>,
                a: TokenEdge,
                b: TokenEdge,
            ) -> SourceSpan {
                self.inner().source_span_between(tok, a, b)
            }

            fn position_here(&self) -> StdStreamPosition {
                self.inner().position_here()
            }

            fn position_at(&self, tok: &StdToken<ArgLang>, edge: TokenEdge) -> StdStreamPosition {
                self.inner().position_at(tok, edge)
            }

            fn source_position_at(&self, at: &StdStreamPosition) -> SourcePos {
                self.inner().source_position_at(at)
            }

            fn source_span_within(
                &self,
                begin: &StdStreamPosition,
                end: &StdStreamPosition,
            ) -> Option<SourceSpan> {
                self.inner().source_span_within(begin, end)
            }

            fn source_span_describing(
                &self,
                begin: &StdStreamPosition,
                end: &StdStreamPosition,
            ) -> SourceSpan {
                self.inner().source_span_describing(begin, end)
            }
        }

        let source: Arc<Source> = Arc::new(Source::new("x"));
        let st = state_with(&[]);
        let mut reader = BrokenReader { inner: StdTokenReader::new(&source) };
        let mut session = ParserSession::new();
        let driver = ArgDriver { recovery: Recovery::Tolerant };
        let mut cx = ParseContext::new(
            &mut reader,
            Arc::clone(&st),
            &mut session,
            &driver);

        let spec = brace_arg();
        let err = spec
            .parser
            .parse_argument(&mut cx, &spec)
            .expect_err("an unrecoverable token error must abort the probe");
        assert_eq!(err.identifier(), EndOfStreamAfterEscape::IDENTIFIER);
        // No spurious absent-argument diagnostic was recorded on the way out.
        assert!(session.diagnostics.is_empty());
    }

    #[test]
    fn argument_diagnostics_carry_argument_and_invocation_frames() {
        // `\frac{a}` (tolerant): the missing second argument is diagnosed under two
        // frames — the argument's (innermost) and the invocation's — titled through the
        // spec's defaulted stack_frame_title hook at snapshot time.
        let st = state_with(&[("frac", vec![brace_arg(), brace_arg()])]);
        let spec = StdCallableSpec::<ArgLang>::default();
        let expected_titles = [
            spec.stack_frame_title(FrameRole::Argument { index: 1 }, "\\frac"),
            spec.stack_frame_title(FrameRole::Invocation, "\\frac"),
        ];
        let parsed = parse_std(r"\frac{a}", &st, Recovery::Tolerant);

        let diagnostic = parsed
            .result
            .diagnostics
            .with_identifier(MissingMandatoryArgument::IDENTIFIER)
            .next()
            .unwrap();
        let titles: Vec<&str> = diagnostic.frames().iter().map(|f| f.title()).collect();
        assert_eq!(titles, expected_titles);
        // The innermost frame numbers the missing second argument from 1. The number is
        // read from the rendered title, since a recorded frame holds it nowhere else.
        // Reading it from a library text is a single exception approved by the
        // maintainer, not a pattern for other tests.
        let number: usize = titles[0]
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .expect("the argument title carries a number");
        assert_eq!(number, 2, "{}", titles[0]);
        // The argument frame is anchored where the argument's region starts; the
        // invocation frame at the trigger.
        assert_eq!(diagnostic.frames()[0].span().range(), 8..8);
        assert_eq!(diagnostic.frames()[1].span().range(), 0..5);

        // A strict abort carries the same snapshot on the ParseError.
        let source: Arc<Source> = Arc::new(Source::new(r"\frac{a}"));
        let mut reader = StdTokenReader::new(&source);
        let err = try_run(&source, &mut reader, &st, Recovery::Strict).unwrap_err();
        let titles: Vec<&str> = err.frames().iter().map(|f| f.title()).collect();
        assert_eq!(titles, expected_titles);
    }

    // --- expression-position rules -------------------------------------------------------

    #[test]
    fn callable_requiring_arguments_cannot_be_an_expression() {
        // pylatexenc's requires-arguments diagnostic: `\b` (which takes an argument)
        // used as `\a`'s single-token argument stages bare — trigger alone, its
        // argument absent — leaving `{x}` as sibling content.
        let st = state_with(&[("a", vec![brace_arg()]), ("b", vec![brace_arg()])]);
        let parsed = parse_both(r"\a\b{x}", &st, Recovery::Tolerant);

        let a = root_child(&parsed, 0);
        assert_eq!(a.span().range(), 0..4);
        let content = content_of(a, 0);
        assert_eq!(content.len(), 1);
        let b = content[0];
        assert_eq!(b.name(), Some("b"));
        assert_eq!(b.child_count(), 0);
        assert!(!b.arguments().unwrap().get(0).unwrap().is_provided());
        // `{x}` was not swallowed by `\b`.
        assert!(root_child(&parsed, 1).is_group());
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let condition = parsed
            .result
            .diagnostics
            .iter()
            .next()
            .unwrap()
            .data()
            .downcast_ref::<ExpressionCallableRequiresContent>()
            .unwrap();
        assert_eq!(condition.callable, "\\b");
    }

    #[test]
    fn unresolvable_command_in_expression_takes_the_chars_fallback() {
        let st = state_with(&[("frac", vec![brace_arg(), brace_arg()])]);
        let parsed = parse_std(r"\frac{a}\nope", &st, Recovery::Tolerant);

        let frac = root_child(&parsed, 0);
        assert_eq!(frac.span().range(), 0..13);
        let content1 = content_of(frac, 1);
        assert_eq!(content1.len(), 1);
        assert_eq!(content1[0].chars(), Some("\\nope"));
        assert_eq!(parsed.result.diagnostics.len(), 1);
    }

    #[test]
    fn expression_parser_standalone() {
        let st = state_with(&[("e", vec![expression_arg()])]);
        let parsed = parse_both(r"\e {x}y", &st, Recovery::Strict);

        let e = root_child(&parsed, 0);
        assert_eq!(e.span().range(), 0..6);
        // The expression node itself is the content (its braces are part of the value).
        let content = content_of(e, 0);
        assert_eq!(content.len(), 1);
        assert!(content[0].is_group());
        assert_eq!(root_child(&parsed, 1).chars(), Some("y"));

        // Missing expression: diagnosed, absent.
        let parsed = parse_std(r"\e", &st, Recovery::Tolerant);
        let e = root_child(&parsed, 0);
        assert!(!e.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let condition = parsed
            .result
            .diagnostics
            .iter()
            .next()
            .unwrap()
            .data()
            .downcast_ref::<ExpectedExpressionArgument>()
            .unwrap();
        assert_eq!(condition.argument_name, None);
    }

    // --- state scoping -------------------------------------------------------------------

    #[test]
    fn per_argument_state_delta_scopes_the_arguments_extent() {
        // The argument's delta (comments disabled) is in force for its whole extent —
        // `%b` inside the group is plain chars — and reverted after: ` %c` is a
        // comment again at the sibling level.
        let delta = ParsingStateDelta::new().rules(TokenRulesOverrides {
            comments: crate::state::CommentOverrides::disable(),
            ..TokenRulesOverrides::default()
        });
        let arg = Arc::new(
            ArgumentSpec::new_unnamed(Arc::new(GroupArgumentParser::new(GT_BRACE)))
                .with_state_delta(delta),
        );
        let st = state_with(&[("m", vec![arg])]);
        let parsed = parse_std("\\m{a%b} %c", &st, Recovery::Strict);

        let m = root_child(&parsed, 0);
        let content = content_of(m, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("a%b"));
        assert_eq!(root_child(&parsed, 1).chars(), Some(" "));
        assert!(root_child(&parsed, 2).is_comment());
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn expression_invocation_after_effect_delta_is_dropped() {
        // A takeover parser used *as an argument expression* returns an after-effect
        // delta (comments disabled); the argument has no delta channel, so it must not
        // leak to the enclosing loop: ` %c` is still a comment.
        #[derive(Debug)]
        struct DefSpec;
        impl crate::serialize::SerializableObject<ArgLang> for DefSpec {}
        impl CallableSpec<ArgLang> for DefSpec {
            fn make_invocation_parser<'a>(
                &'a self,
                invocation: Invocation<'a, ArgLang>,
            ) -> Result<
                alloc::boxed::Box<dyn ConstructParser<ArgLang, Output = BuildId> + 'a>,
                ParseError,
            >
            {
                struct DefParser<'a> {
                    invocation: Invocation<'a, ArgLang>,
                }
                impl ConstructParser<ArgLang> for DefParser<'_> {
                    type Output = BuildId;
                    fn parse(
                        &mut self,
                        cx: &mut ParseContext<'_, '_, ArgLang>,
                    ) -> ConstructParserResult<
                        ArgLang,
                        (BuildId, Option<Box<ParsingStateDelta<ArgLang>>>),
                    > {
                        let span = cx.tokens.source_span_of(self.invocation.token);
                        let id = cx.stage_node(
                            NodeKind::chars(span.span()),
                            span,
                            Arc::clone(&cx.state),
                            vec![],
                        ).unwrap();
                        let delta = ParsingStateDelta::new().rules(TokenRulesOverrides {
                            comments: crate::state::CommentOverrides::disable(),
                            ..TokenRulesOverrides::default()
                        });
                        Ok((id, Some(Box::new(delta))))
                    }
                }
                Ok(alloc::boxed::Box::new(DefParser { invocation }))
            }
        }

        let w: Arc<dyn CallableSpec<ArgLang>> =
            Arc::new(StdCallableSpec { arguments: vec![brace_arg()], ..Default::default() });
        let def: Arc<dyn CallableSpec<ArgLang>> = Arc::new(DefSpec);
        let st = state_with_specs(&[("w", w), ("def", def)]);
        let parsed = parse_std("\\w\\def %c", &st, Recovery::Strict);

        let w = root_child(&parsed, 0);
        let content = content_of(w, 0);
        // The takeover staged its node over the trigger's whole span (post-space
        // bytes included — the token span convention).
        assert_eq!(content[0].chars(), Some("\\def "));
        assert!(root_child(&parsed, 1).is_comment());
        assert!(parsed.result.diagnostics.is_empty());
    }

    // --- the arguments owner ([§dd-dr:standalone-arguments]) ------------------------------

    /// The owners that the [`OwnerProbe`]s of one test saw, in the order of the reads.
    type SeenOwners = Arc<std::sync::Mutex<Vec<Option<Arc<dyn CallableSpec<ArgLang>>>>>>;

    /// Reads a brace-group argument and records [`ParseContext::arguments_owner`] before
    /// and after it.
    #[derive(Debug)]
    struct OwnerProbe {
        seen: SeenOwners,
        inner: GroupArgumentParser<ArgLang>,
    }

    impl ArgumentParser<ArgLang> for OwnerProbe {
        fn parse_argument(
            &self,
            cx: &mut ParseContext<'_, '_, ArgLang>,
            spec: &ArgumentSpec<ArgLang>,
        ) -> ConstructParserResult<ArgLang, Option<ParsedArgumentNodes<ArgLang>>> {
            self.seen.lock().unwrap().push(cx.arguments_owner());
            let parsed = self.inner.parse_argument(cx, spec)?;
            self.seen.lock().unwrap().push(cx.arguments_owner());
            Ok(parsed)
        }
    }

    /// A callable with `count` arguments read by an [`OwnerProbe`].
    fn probed_spec(count: usize, seen: &SeenOwners) -> Arc<dyn CallableSpec<ArgLang>> {
        Arc::new(StdCallableSpec::new((0..count).map(|_| {
            ArgumentSpec::new_unnamed(OwnerProbe {
                seen: Arc::clone(seen),
                inner: GroupArgumentParser::new(GT_BRACE),
            })
        })))
    }

    /// Asserts that the recorded owners are exactly `expected`, by `Arc` identity.
    fn assert_seen(seen: &SeenOwners, expected: &[&Arc<dyn CallableSpec<ArgLang>>]) {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), expected.len());
        for (i, (owner, expected)) in seen.iter().zip(expected).enumerate() {
            let owner = owner.as_ref().expect("an argument has an owner");
            assert!(Arc::ptr_eq(owner, expected), "read #{i}");
        }
    }

    #[test]
    fn the_arguments_owner_is_the_innermost_callable_being_parsed() {
        let seen = SeenOwners::default();
        let outer = probed_spec(2, &seen);
        let inner = probed_spec(1, &seen);
        let st = state_with_specs(&[("outer", Arc::clone(&outer)), ("inner", Arc::clone(&inner))]);
        parse_std(r"\outer{a\inner{b}c}{d} \inner{e}", &st, Recovery::Strict);

        assert_seen(
            &seen,
            &[
                // The first argument of `\outer`, around the argument of `\inner`.
                &outer, &inner, &inner, &outer,
                // Its second argument.
                &outer, &outer,
                // The sibling `\inner`.
                &inner, &inner,
            ],
        );
    }

    #[test]
    fn a_parse_leaves_no_arguments_owner_behind() {
        // `\outer{\inner}`: the argument of `\inner` is missing, two owners deep. A
        // tolerant parse goes on to the end of the input, a strict one aborts there.
        for (recovery, aborts) in [(Recovery::Tolerant, false), (Recovery::Strict, true)] {
            let seen = SeenOwners::default();
            let outer = probed_spec(1, &seen);
            let inner = probed_spec(1, &seen);
            let st =
                state_with_specs(&[("outer", Arc::clone(&outer)), ("inner", Arc::clone(&inner))]);
            let source: Arc<Source> = Arc::new(Source::new(r"\outer{\inner}"));
            let mut reader = StdTokenReader::new(&source);
            let mut session = ParserSession::new();
            let driver = ArgDriver { recovery };
            let mut cx = ParseContext::new(&mut reader, st, &mut session, &driver);

            assert!(cx.arguments_owner().is_none(), "no argument is being parsed yet");
            let result = NodesParser::new(StopSpec::none()).parse(&mut cx);
            assert_eq!(result.is_err(), aborts);
            assert!(cx.arguments_owner().is_none());
            assert!(session.arguments_owner().is_none());

            if aborts {
                // Neither probe returned to its second read.
                assert_seen(&seen, &[&outer, &inner]);
            } else {
                assert_seen(&seen, &[&outer, &inner, &inner, &outer]);
            }
        }
    }

    #[test]
    fn with_arguments_owner_scopes_the_owner_to_the_closure() {
        let source: Arc<Source> = Arc::new(Source::new(""));
        let mut reader = StdTokenReader::new(&source);
        let mut session = ParserSession::new();
        let driver = ArgDriver { recovery: Recovery::Strict };
        let mut cx = ParseContext::new(&mut reader, state_with(&[]), &mut session, &driver);
        let outer: Arc<dyn CallableSpec<ArgLang>> = Arc::new(StdCallableSpec::default());
        let inner: Arc<dyn CallableSpec<ArgLang>> = Arc::new(StdCallableSpec::default());

        let is_owner = |cx: &ParseContext<'_, '_, ArgLang>, expected| {
            cx.arguments_owner().is_some_and(|owner| Arc::ptr_eq(&owner, expected))
        };
        let result: Result<(), ParseError> = cx.with_arguments_owner(&outer, |cx| {
            assert!(is_owner(cx, &outer));
            let result: Result<(), ParseError> = cx.with_arguments_owner(&inner, |cx| {
                assert!(is_owner(cx, &inner));
                Err(cx.implementation_error("test", cx.here()))
            });
            assert!(is_owner(cx, &outer), "restored on the `Err` path");
            result
        });
        assert!(result.is_err());
        assert!(cx.arguments_owner().is_none());
    }

    #[test]
    fn invoking_a_standalone_arguments_spec_is_an_implementation_error() {
        // Registered under a name, against its documentation: the parse aborts, also
        // under tolerant recovery.
        let misplaced: Arc<dyn CallableSpec<ArgLang>> =
            Arc::new(StandaloneArgumentsSpec::new(None, [optional_arg()]));
        let st = state_with_specs(&[("misplaced", misplaced)]);
        let source: Arc<Source> = Arc::new(Source::new(r"a \misplaced b"));
        let mut reader = StdTokenReader::new(&source);
        let error = try_run(&source, &mut reader, &st, Recovery::Tolerant).unwrap_err();

        let condition = error.data().downcast_ref::<ImplementationError>().unwrap();
        assert_eq!(condition.kind, ImplementationErrorKind::MisconfiguredParser);
        assert!(condition.detail.contains("misplaced"), "{condition}");
        // The error is at the trigger, as is the invocation's frame.
        assert_eq!(error.span().range(), 2..13);
        assert!(error.span().same_source(&SourceSpan::entire(&source)));
        assert_eq!(error.frames().len(), 1);
        assert_eq!(error.frames()[0].span().range(), 2..13);
        assert!(error.frames()[0].span().same_source(&SourceSpan::entire(&source)));
    }

    // --- the requires_content() guard semantics (slots session, July 2026) --------------

    /// The pylatexenc-parity pin: a callable all of whose arguments can match empty is
    /// *valid* bare in expression position — it dispatches in full (its optional
    /// probed and found absent) instead of taking the old any-declared-arguments
    /// diagnostic. Strict mode passing proves no diagnostic fires at all.
    #[test]
    fn emptiable_arguments_allow_bare_expression_use() {
        // Optional probing is state-dependent: StdTokenReader only.
        let st = state_with(&[("a", vec![brace_arg()]), ("b", vec![optional_arg()])]);
        let parsed = parse_std(r"\a\b x", &st, Recovery::Strict);

        let a = root_child(&parsed, 0);
        let content = content_of(a, 0);
        assert_eq!(content.len(), 1);
        let b = content[0];
        assert_eq!(b.name(), Some("b"));
        // Dispatched in full: the optional argument's entry exists, probed and absent.
        assert!(!b.arguments().unwrap().get(0).unwrap().is_provided());
        assert!(parsed.result.diagnostics.is_empty());

        // ...and when the optional *is* provided, the bare callable swallows it, as in
        // pylatexenc: the expression is the full `\b[x]` invocation.
        let parsed = parse_std(r"\a\b[x]y", &st, Recovery::Strict);
        let b = content_of(root_child(&parsed, 0), 0)[0];
        assert!(b.arguments().unwrap().get(0).unwrap().is_provided());
        assert!(parsed.result.diagnostics.is_empty());
    }

    /// The override channel pin (`\begin`/`\verb` rehearsal): a takeover spec that
    /// declares no arguments but overrides `requires_content()` is diagnosed bare in
    /// expression position and staged as the bare single-token callable — the
    /// deliberate, documented divergence from pylatexenc, which would dispatch the
    /// body-bearing construct as the argument.
    #[test]
    fn requires_content_override_guards_body_bearing_takeovers() {
        #[derive(Debug)]
        struct TakesBodySpec;
        impl crate::serialize::SerializableObject<ArgLang> for TakesBodySpec {}
        impl CallableSpec<ArgLang> for TakesBodySpec {
            fn requires_content(&self) -> bool {
                true
            }
        }

        let a: Arc<dyn CallableSpec<ArgLang>> =
            Arc::new(StdCallableSpec { arguments: vec![brace_arg()], ..Default::default() });
        let env: Arc<dyn CallableSpec<ArgLang>> = Arc::new(TakesBodySpec);
        let st = state_with_specs(&[("a", a), ("env", env)]);
        let parsed = parse_both(r"\a\env{x}", &st, Recovery::Tolerant);

        // `\a`'s argument is the bare `\env` callable — trigger alone, nothing consumed
        // past it; `{x}` stays sibling content (never handed to `\env`).
        let a = root_child(&parsed, 0);
        let content = content_of(a, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].name(), Some("env"));
        assert_eq!(content[0].child_count(), 0);
        assert!(root_child(&parsed, 1).is_group());
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let diagnostic = parsed.result.diagnostics.iter().next().unwrap();
        assert_eq!(
            diagnostic.identifier(),
            ExpressionCallableRequiresContent::IDENTIFIER
        );
    }

    // --- the multi-rule (any_of) form -----------------------------------------------------

    const GT_ANGLE: u32 = 4;

    fn angle_rule() -> Arc<GroupRule<ArgLang>> {
        Arc::new(GroupRule { group_type: GT_ANGLE, open: "<".into(), close: ">".into() })
    }

    fn any_of_arg() -> Arc<ArgumentSpec<ArgLang>> {
        Arc::new(ArgumentSpec::new_unnamed(Arc::new(GroupArgumentParser::any_of([
            paren_rule(),
            angle_rule(),
            option_rule(),
        ]))))
    }

    #[test]
    fn any_of_matches_any_listed_pair_and_records_it() {
        // Multi-rule probing is state-dependent: StdTokenReader only.
        let st = state_with(&[("m", vec![any_of_arg()])]);

        let parsed = parse_std(r"\m(a) x", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        let group = m.child(0).unwrap();
        assert_eq!(group.group_delimiters(), Some(("(", ")")));
        assert_eq!(group.group_type(), Some(GT_PAREN));
        assert_eq!(content_of(m, 0)[0].chars(), Some("a"));

        let parsed = parse_std(r"\m<a> x", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert_eq!(m.child(0).unwrap().group_delimiters(), Some(("<", ">")));
        assert_eq!(m.child(0).unwrap().group_type(), Some(GT_ANGLE));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn any_of_contents_keep_only_the_matched_pair() {
        let st = state_with(&[("m", vec![any_of_arg()])]);

        // The unmatched alternatives are ordinary characters inside (the pylatexenc
        // multi-delim contents subtlety): one chars run, no nested groups.
        let parsed = parse_std(r"\m<a[b(c>", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        let content = content_of(m, 0);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].chars(), Some("a[b(c"));

        // The matched pair still nests…
        let parsed = parse_std(r"\m<a<b>c>", &st, Recovery::Strict);
        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 3);
        assert_eq!(content[1].group_delimiters(), Some(("<", ">")));

        // …and the base state's braces protect the closer at any depth (the stray
        // `>` reads as a plain character inside `{…}`).
        let parsed = parse_std(r"\m<a{b>}c>", &st, Recovery::Strict);
        let content = content_of(root_child(&parsed, 0), 0);
        assert_eq!(content.len(), 3);
        assert_eq!(content[1].group_delimiters(), Some(("{", "}")));
        assert_eq!(content[1].child(0).unwrap().chars(), Some("b>"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    #[test]
    fn any_of_missing_is_diagnosed_with_nothing_consumed() {
        let st = state_with(&[("m", vec![any_of_arg()])]);
        let parsed = parse_std(r"\m x", &st, Recovery::Tolerant);
        let m = root_child(&parsed, 0);
        assert!(!m.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some("x"));
        assert_eq!(parsed.result.diagnostics.len(), 1);
        let diagnostic = parsed.result.diagnostics.iter().next().unwrap();
        assert_eq!(diagnostic.identifier(), MissingMandatoryArgument::IDENTIFIER);
    }

    #[test]
    fn optional_any_of_matches_listed_pairs_and_stays_silent_otherwise() {
        let optional_any: Arc<ArgumentSpec<ArgLang>> = Arc::new(ArgumentSpec::new_unnamed(
            OptionalGroupArgumentParser::any_of([option_rule(), angle_rule()]),
        ));
        let st = state_with(&[("m", vec![optional_any])]);

        let parsed = parse_std(r"\m<x>", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert!(m.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(m.child(0).unwrap().group_delimiters(), Some(("<", ">")));

        // `(` is not among the alternatives: absent, silent, nothing consumed.
        let parsed = parse_std(r"\m(x)", &st, Recovery::Strict);
        let m = root_child(&parsed, 0);
        assert!(!m.arguments().unwrap().get(0).unwrap().is_provided());
        assert_eq!(root_child(&parsed, 1).chars(), Some("(x)"));
        assert!(parsed.result.diagnostics.is_empty());
    }

    // --- spec-author contract violations are implementation errors ([§dd-dr:panic-policy]) --

    /// Drive a parse expecting the implementation-error abort — under **tolerant**
    /// recovery, deliberately: an implementation error bypasses the recover funnel
    /// and aborts even there.
    fn expect_implementation_error(content: &str, st: &Arc<ParsingState<ArgLang>>) {
        let source: Arc<Source> = Arc::new(Source::new(content));
        let mut reader = StdTokenReader::new(&source);
        let err = try_run(&source, &mut reader, st, Recovery::Tolerant)
            .expect_err("the spec-author contract violation must abort the parse");
        assert_eq!(err.identifier(), super::super::ImplementationError::IDENTIFIER);
    }

    #[test]
    fn empty_any_of_rule_set_is_an_implementation_error() {
        let empty: Arc<ArgumentSpec<ArgLang>> = Arc::new(ArgumentSpec::new_unnamed(
            GroupArgumentParser::any_of(Vec::new()),
        ));
        let st = state_with(&[("m", vec![empty])]);
        expect_implementation_error(r"\m{x}", &st);
    }

    #[test]
    fn empty_optional_any_of_rule_set_is_an_implementation_error() {
        let empty: Arc<ArgumentSpec<ArgLang>> = Arc::new(ArgumentSpec::new_unnamed(
            OptionalGroupArgumentParser::any_of(Vec::new()),
        ));
        let st = state_with(&[("m", vec![empty])]);
        expect_implementation_error(r"\m[x]", &st);
    }

    #[test]
    fn empty_marker_is_an_implementation_error() {
        let st = state_with(&[("m", vec![marker_arg("")])]);
        expect_implementation_error(r"\m*", &st);
    }

    #[test]
    fn staged_child_count_degrades_on_a_foreign_build_id() {
        // A `BuildId` minted by a *different* session (`BuildId` is unbranded Copy —
        // the outer-layer hazard the [§dd-dr:panic-policy] staged-id rule guards,
        // e.g. a custom driver's factory parser returning an id it never staged
        // here): the read-back shared by the group/optional/chars-group argument
        // parsers degrades to a zero-child answer instead of panicking; the bogus
        // id is diagnosed by `builder.add` when the region is staged.
        let content = "x";
        let source: Arc<Source> = Arc::new(Source::new(content));
        let st = state_with(&[]);
        let driver = ArgDriver { recovery: Recovery::Strict };
        let foreign = {
            let mut other_session = ParserSession::new();
            let mut reader = StdTokenReader::new(&source);
            let mut cx = ParseContext::new(
                &mut reader,
                Arc::clone(&st),
                &mut other_session,
                &driver);
            cx.stage_node(
                NodeKind::chars(Span::new(0, 1)),
                SourceSpan::new(&source, 0..1),
                Arc::clone(&st),
                vec![],
            )
            .unwrap()
        };
        // A fresh session that staged nothing: the foreign id resolves to no
        // staged node.
        let mut session = ParserSession::new();
        let mut reader = StdTokenReader::new(&source);
        let cx = ParseContext::new(
            &mut reader,
            Arc::clone(&st),
            &mut session,
            &driver);
        assert_eq!(staged_child_count(&cx, foreign), 0);
    }
}
