//! A delimited list of keys and values, read in one pass: [`KeyValsArgumentParser`].
//!
//! The argument is a group — `{…}`, or a delimiter pair of the parser's own such as
//! `[…]` — whose content is a list: `[width=5cm, angle = 90, draft]`. Entries are
//! separated by one character, `,` by default, and an entry is a key alone (a *bare* key)
//! or a key and a value with a second character between them, `=` by default. Every key
//! can have an [`ArgumentSpec`] of its own, and so its own parser and its own parsing
//! state for its value. The content is read as ordinary nodes: a key or a value can hold
//! groups, comments and callables, and a separator inside a group or inside the argument
//! of a callable is content.
//!
//! [`keyvals_argument`](crate::extract::keyvals_argument) reads the recorded argument back.
//! To cut content that is already parsed into keys and values, see
//! [`parse_keyval`](crate::extract::parse_keyval) instead.
//!
//! # Separators
//!
//! A separator is found as an ordinary character
//! ([`TokenKind::Char`](crate::core::token::TokenKind::Char)) at the top level of the
//! list. If the parsing state reads the character as something else — the beginning of
//! specials, a command escape, a comment start, a group delimiter — there is no separator
//! at this place. For specials, for instance if the language declares `,,`, the parser
//! records the warning [`SeparatorReadAsSpecials`].
//!
//! # The tree of a list
//!
//! The argument `[a = 1, b]` is recorded as follows (a delimiter pair stands after each
//! group):
//!
//! ```text
//! group "[" … "]"                 the list
//! ├─ group "" … ","               the entry `a = 1,`
//! │  ├─ group "" … ""             its key
//! │  │  └─ Chars "a"
//! │  └─ callable ""               its value, with the region:
//! │     ├─ Chars " "
//! │     ├─ Chars "="              the key-value separator
//! │     ├─ Chars " "
//! │     └─ Chars "1"              the content
//! └─ group "" … ""                the entry ` b`
//!    ├─ Chars " "
//!    └─ group "" … ""             its key
//!       └─ Chars "b"
//! ```
//!
//! | node | recorded as |
//! |---|---|
//! | the list | a group without a class, with the delimiters of the argument; its children are the entries |
//! | an entry | a group without a class and with an empty opening delimiter; its closing delimiter is the entry separator, or empty if the end of the list ends the entry |
//! | a key | a group without a class and with empty delimiters, over the nodes of the key |
//! | a value | a [`Callable`](NodeKind::Callable) node with an empty name, whose spec is a [`StandaloneArgumentsSpec`] and whose one argument is the value; the key-value separator belongs to the region of this argument, before its content |
//!
//! An entry holds everything between two entry separators, whitespace and comments
//! included. A bare key has no value node, so it differs from a key with an empty value
//! (`draft=`). Where nothing but whitespace and comments stands between two separators, as in
//! `[a, ,b]`, there is a group of the form of an entry that holds no key. The reader does not
//! count it as an entry.
//!
//! The content of the argument is the children of the group. With
//! [`with_plain_form`](KeyValsArgumentParser::with_plain_form), an argument in which no
//! separator stands at the top level is not a list: it is recorded as
//! [`OptionalGroupArgumentParser`](super::OptionalGroupArgumentParser) records an
//! argument. The group then has the class of its delimiters, which tells the two forms
//! apart.
//!
//! # Values
//!
//! The parser of a value begins right after the key-value separator and decides by itself
//! where the value ends. After the value, only whitespace and comments may precede the
//! next entry separator or the end of the list. Anything else is reported as
//! [`UnexpectedContentAfterValue`].
//!
//! The value of a key without a spec of its own is read by the default value parser
//! ([`KeyValsValueArgumentParser`]): a group, as in `title={a, b}`, or everything up to
//! the next entry separator.
//!
//! # The parsing state of the content
//!
//! The content is read under the state that the argument itself is read under, unless the
//! parser has a content state delta
//! ([`with_content_state_delta`](KeyValsArgumentParser::with_content_state_delta)). This
//! delta applies between the delimiters of the list only, and not to the whitespace and
//! comments before the opening delimiter.
//! [`CharsGroupArgumentParser`](super::CharsGroupArgumentParser) makes the same distinction
//! for one group of characters. The two differ in the groups nested in the content: that
//! parser reads them under the outer state by default, and in a list they inherit the content
//! state delta, unless
//! [`without_content_state_delta_in_nested_groups`](KeyValsArgumentParser::without_content_state_delta_in_nested_groups)
//! is set.

use alloc::boxed::Box;
use alloc::collections::btree_map::{BTreeMap, Entry};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::any::Any;
use core::cell::{Cell, RefCell};
use core::fmt;

use crate::engine::{Frame, FrameTitle, ParseDriver};
use crate::error::{Diagnostic, DiagnosticInfo, HookFailed, ParseError, Severity};
use crate::node::{
    ArgumentExt, BuildId, CallableData, ChildRegion, ContentNodes, GroupData, NodeKind,
    ParsedArgument, ParsedArguments, ParsedSlots, StagedNodeView,
};
use crate::serialize::wire::{FromSerialValue, ToSerialValue};
use crate::serialize::{
    DeserializeContext, DeserializeError, SerialValue, SerialValueError, SerializableLang,
    SerializeContext, SerializeError,
};
use crate::source::{SourceSpan, TextContent};
use crate::spec::{
    ArgumentParser, ArgumentSpec, CallableSpec, ParsedArgumentNodes, StandaloneArgumentsSpec,
};
use crate::state::{
    GroupOverrides, Lang, LangHasGroups, ParsingState, ParsingStateDelta, TokenRulesOverrides,
};
use crate::token::{GroupRule, StreamPosition, Token, TokenEdge, TokenKind, TokenReader};

use super::argument_parsers::{
    missing_mandatory, peek_adjacent_argument, probe_minted_group, scan_argument_noise, stage,
    stage_pre_space, staged_child_count, ArgumentNoise, GroupArgumentForm, MintedGroupMatch,
};
use super::child_state::{ChildStateSpec, GroupChildState, InvocationChildState};
use super::group_parser::{UnclosedGroup, UnclosedGroupFound};
use super::nodes_parser::{
    group_close_type, NodesOutcome, StopCause, StopSpec, TokenStopKind,
};
use super::{
    node_text_content, push_token_text, ConstructParser, ConstructParserResult, FromInvocation,
    ImplementationErrorKind, ParseContext,
};

// --- the conditions -------------------------------------------------------------------

/// The error that is reported when something other than whitespace or a comment stands
/// between a value and the next entry separator (id
/// `core.arguments.unexpected-content-after-value`).
///
/// Reported by [`KeyValsArgumentParser`], for instance for `[title={a} b, draft]`: the
/// value of `title` is the group `{a}`, and `b` does not belong to it. If the list does
/// not trim whitespace around values
/// ([`KeyValsSyntax::trim_value_whitespace`]), whitespace and comments after a value are
/// reported as well. A paragraph break counts as whitespace if the language records it as
/// characters. The span of the diagnostic is the first token that may not stand
/// there. If whitespace alone is the problem, the span is this whitespace. The span is
/// empty, at the position after the value, if in a tolerant parse the token there cannot
/// be read.
///
/// What follows a value is read under the parsing state of the list's content, whatever state
/// the value itself has. If the language reads the entry separator there as the beginning of
/// specials, as in `[title={a},,b]` with the specials `,,`, the specials are unexpected
/// content, and the warning [`SeparatorReadAsSpecials`] is recorded before this error.
///
/// In a tolerant parse, the parser reads on to the next entry separator or to the end of
/// the list, and keeps the nodes in the entry, after its value. A strict parse stops at
/// this error.
#[derive(Debug, Clone, PartialEq, Eq, DiagnosticInfo)]
#[non_exhaustive]
#[diagnostic(
    id = "core.arguments.unexpected-content-after-value",
    message = "Unexpected content after the value of key ‘{key}’"
)]
pub struct UnexpectedContentAfterValue {
    /// The text of the key that the value belongs to. For a key that contains a callable,
    /// and so has no text, the key as written in the source.
    pub key: String,
}

/// The error that is reported when a key contains anything other than characters, in a
/// list that requires plain characters (id `core.arguments.key-not-plain-characters`).
///
/// Reported by a [`KeyValsArgumentParser`] that is configured with
/// [`with_keys_as_plain_characters`](KeyValsArgumentParser::with_keys_as_plain_characters),
/// for a key that contains a group, a callable or a comment, as in `[{a b}=1]`. The span
/// of the diagnostic is the first such node of the key.
///
/// In a tolerant parse, the entry is recorded as if the key were allowed. A strict parse
/// stops at this error.
#[derive(Debug, Clone, PartialEq, Eq, DiagnosticInfo)]
#[non_exhaustive]
#[diagnostic(
    id = "core.arguments.key-not-plain-characters",
    message = "Invalid key: a key of this list must consist of plain characters"
)]
pub struct KeyNotPlainCharacters;

/// The warning that is recorded when the language reads a separator of a key-value list as
/// the beginning of specials (id `core.arguments.separator-read-as-specials`).
///
/// If a language declares, say, `,,` as specials, then `[a,,b]` holds these specials and
/// no separator, and `a,,b` is one key. [`KeyValsArgumentParser`] records this warning
/// because the author of the document or of the language probably did not intend it. The
/// span of the diagnostic is the specials.
///
/// The warning is recorded for specials at the top level of a key. In a value that the
/// default value parser reads without delimiters, it is recorded only for specials that
/// begin with the entry separator, because the key-value separator has no meaning there. It
/// is not recorded for an argument that turns out to be a plain value
/// ([`with_plain_form`](KeyValsArgumentParser::with_plain_form)), nor for specials that
/// only the parsing state of one value declares.
///
/// After a value, the warning is recorded if the unexpected content that
/// [`UnexpectedContentAfterValue`] reports begins with such specials. Here, too, only the
/// entry separator counts, the one separator that can stand after a value.
/// `[title={a},,b]` gives the warning and then the error, both at `,,`. Specials further on
/// in the unexpected content get no warning.
///
/// The warning does not change the result of the parse, and does not stop a strict parse.
#[derive(Debug, Clone, PartialEq, Eq, DiagnosticInfo)]
#[non_exhaustive]
#[diagnostic(
    id = "core.arguments.separator-read-as-specials",
    message = "The separator ‘{separator}’ is not recognized here, because ‘{specials}’ \
               is read as specials"
)]
pub struct SeparatorReadAsSpecials {
    /// The separator character of the list.
    pub separator: char,
    /// The specials as written, which begin with the separator.
    pub specials: String,
}

// --- the configuration ----------------------------------------------------------------

/// The syntax of a key-value list: its separators, how it treats whitespace, and which
/// delimiters can protect a value.
///
/// A [`KeyValsArgumentParser`] is created from this value and the syntax cannot be changed
/// afterwards, because the parser builds its default value parser from it. Start from
/// [`new`](KeyValsSyntax::new) and set the fields that should differ:
///
/// ```
/// use techy::core::constructs::{KeyValsSyntax, KeyValsValueGroup};
/// use techy::latexlike::{GroupType, Latexlike};
///
/// let syntax: KeyValsSyntax<Latexlike> = KeyValsSyntax {
///     entry_separator: ';',
///     key_value_separator: None,
///     ..KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content))
/// };
/// assert!(syntax.trim_key_whitespace);
/// ```
pub struct KeyValsSyntax<L: Lang> {
    /// The character between two entries.
    ///
    /// It may not be whitespace, and it must differ from the key-value separator. The list
    /// parser reports a violation as an implementation error when it runs.
    pub entry_separator: char,
    /// The character between a key and its value. With `None`, entries have no values, and
    /// every entry is a bare key.
    ///
    /// The same restrictions as for the entry separator apply.
    pub key_value_separator: Option<char>,
    /// Whether whitespace and comments at both ends of a key are left out of the key.
    ///
    /// Whitespace means [`char::is_whitespace`]. A paragraph break counts as whitespace if
    /// the language records it as characters, and as content of the key if the language
    /// records it as a callable.
    ///
    /// Whitespace at the ends of text that a construct parser generated, and that is
    /// therefore not in the source, stays in the key, unless the text is whitespace alone.
    /// Only a language without span tiling
    /// ([`Lang::OBEYS_SPAN_TILING`](crate::core::Lang::OBEYS_SPAN_TILING)) trims it as well.
    ///
    /// The whitespace and comments that are left out are nodes of the entry, before and after
    /// the key; those between a key and its key-value separator are nodes of the value.
    ///
    /// If `false`, the whitespace and comments around a key are part of it. Whitespace and
    /// comments alone between two entry separators are not an entry in either case.
    pub trim_key_whitespace: bool,
    /// Whether whitespace and comments may surround a value without being part of it.
    ///
    /// If `false`, they belong to a value that the default value parser reads without
    /// delimiters. Delimiters that protect a value must then follow the key-value
    /// separator immediately, and the next entry separator must follow the value
    /// immediately.
    ///
    /// What counts as whitespace, and what is not trimmed, is the same as for
    /// [`trim_key_whitespace`](KeyValsSyntax::trim_key_whitespace).
    pub trim_value_whitespace: bool,
    /// The groups that can protect a value, as the braces do in `title={a, b}`. See
    /// [`KeyValsValueArgumentParser`].
    pub value_group: KeyValsValueGroup<L>,
}

impl<L: Lang> KeyValsSyntax<L> {
    /// The usual syntax: entries separated by `,`, a key and its value by `=`, and
    /// whitespace trimmed around keys and values.
    ///
    /// `value_group` has no default, because the core library knows no delimiters.
    pub fn new(value_group: KeyValsValueGroup<L>) -> KeyValsSyntax<L> {
        KeyValsSyntax {
            entry_separator: ',',
            key_value_separator: Some('='),
            trim_key_whitespace: true,
            trim_value_whitespace: true,
            value_group,
        }
    }
}

/// The groups that can protect a value of a key-value list
/// ([`KeyValsSyntax::value_group`]).
pub enum KeyValsValueGroup<L: Lang> {
    /// Any group of this class that the parsing state of the value declares among its group
    /// rules ([`TokenRules::group_rules`](crate::core::token::TokenRules::group_rules)).
    ///
    /// Temporary group rules do not count. The delimiters that a list brings itself
    /// ([`any_of`](KeyValsArgumentParser::any_of)) are such rules, so in a `[…]` list the
    /// value of `key=[x]y` is `[x]y`, whatever the class of the `[…]` pair is.
    ///
    /// Under a parsing state that reads the delimiters as characters, a value has no such
    /// protection.
    Class(L::GroupTypeId),
    /// Delimiter pairs of the list's own.
    ///
    /// The default value parser adds the pairs that the parsing state of the value does
    /// not already recognize, as temporary group rules. A protected value then works under
    /// a parsing state that reads the delimiters as characters, too.
    ///
    /// There is one limit under such a parsing state. In the argument of a callable, as in
    /// `title=\textbf{…}`, these delimiters protect a separator, but not the closing
    /// delimiter that the list itself brings ([`any_of`](KeyValsArgumentParser::any_of)):
    /// the `]` in `[title=\textbf{a]b}]` ends the list.
    ///
    /// The rules may not be empty if the list has a key-value separator. The list parser
    /// reports a violation as an implementation error when it runs.
    Rules(Vec<Arc<GroupRule<L>>>),
}

/// What a language records on a callable node that stands for arguments without an
/// invocation, such as the value of a [`KeyValsArgumentParser`] entry.
///
/// Such a node has an empty name and a [`StandaloneArgumentsSpec`]. Its callable type and
/// its invocation syntax belong to the vocabulary of the language, so the language supplies
/// them here. For a language of the latexlike family, use
/// [`standalone_arguments_form`](crate::latexlike::standalone_arguments_form).
pub struct StandaloneArgumentsForm<L: Lang> {
    /// The callable type of the node ([`CallableData::callable_type`]).
    pub callable_type: L::CallableTypeId,
    /// The invocation syntax of the node ([`CallableData::invocation_syntax`]).
    pub invocation_syntax: L::InvocationSyntax,
}

/// An argument that is a list of keys and values, as in
/// `\includegraphics[width=5cm, angle=90, draft]{fig.png}`.
///
/// The list is delimited by a group: any group of a class
/// ([`new`](KeyValsArgumentParser::new)), or a delimiter pair of the parser's own
/// ([`any_of`](KeyValsArgumentParser::any_of)), as for
/// [`GroupArgumentParser`](super::GroupArgumentParser). The argument is mandatory unless
/// [`optional`](KeyValsArgumentParser::optional) is set, and there is no single-expression
/// fallback. A missing mandatory argument is reported as
/// [`MissingMandatoryArgument`](super::MissingMandatoryArgument), and a list without its
/// closing delimiter as [`UnclosedGroup`].
///
/// Read the argument back with
/// [`extract::keyvals_argument`](crate::extract::keyvals_argument), which returns the
/// entries, keys and values as a view of the tree. To split content that another parser has
/// already read, see [`extract::parse_keyval`](crate::extract::parse_keyval).
///
/// # Example
///
/// An optional argument `[…]` in which the key `title` has a value parser of its own:
///
/// ```
/// use std::sync::Arc;
/// use techy::core::constructs::{
///     GroupArgumentParser, KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup,
/// };
/// use techy::core::specs::{ArgumentSpec, Package};
/// use techy::core::token::GroupRule;
/// use techy::core::{Language, ParsingState};
/// use techy::error::Recovery;
/// use techy::extract::{self, KeyValsArgument};
/// use techy::latexlike::{
///     standalone_arguments_form, CallableType, GroupType, Latexlike, LatexlikeDriver,
///     MacroSpec,
/// };
///
/// let pair = |open: &str, close: &str| {
///     Arc::new(GroupRule { group_type: GroupType::Content, open: open.into(), close: close.into() })
/// };
/// let title = GroupArgumentParser::new(GroupType::Content).with_expression_fallback(false);
/// let title = ArgumentSpec::new(title, "title");
/// let options = KeyValsArgumentParser::any_of(
///     [pair("[", "]")],
///     KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")])),
/// )
/// .optional()
/// .with_standalone_arguments_form(standalone_arguments_form())
/// .with_key("title", Arc::new(title));
///
/// let mut package: Package<Latexlike> = Package::new("mydefs");
/// package.insert(
///     CallableType::Macro,
///     "plot",
///     Arc::new(MacroSpec::new(vec![Arc::new(ArgumentSpec::new(options, "options"))])),
/// );
/// let language: Language<Latexlike> = Language::new(
///     LatexlikeDriver::new(Recovery::Strict),
///     ParsingState::lang_initial_with_packages([package]).expect("seed state"),
/// );
///
/// let result = language.parse(r"\plot[title={A, B}, draft]").unwrap();
/// let plot = result.tree.root().child(0).unwrap();
/// let Some(KeyValsArgument::List(list)) = extract::keyvals_argument(plot, 0).unwrap() else {
///     panic!("this argument is a list")
/// };
/// assert_eq!(list.len(), 2);
/// let title = list.get("title").unwrap().value().unwrap();
/// assert_eq!(extract::content_as_chars(title.content().unwrap()).unwrap(), "A, B");
/// ```
///
/// # Separators
///
/// Entries are separated by one character, `,` by default, and a key and its value by
/// another, `=` by default ([`KeyValsSyntax`]). A separator counts only at the top level of
/// the list: inside a group, or inside an argument of a callable, the character is content.
///
/// The character must also be an ordinary character for the parsing state. Where the state
/// reads it as something else, for instance as the start of a comment or as a group
/// delimiter, there is no separator. If it begins specials, the parser records the warning
/// [`SeparatorReadAsSpecials`].
///
/// # Keys
///
/// A key is everything up to the next separator. It can hold any nodes, unless
/// [`with_keys_as_plain_characters`](KeyValsArgumentParser::with_keys_as_plain_characters)
/// is set. Whitespace and comments at its ends are left out of it
/// ([`KeyValsSyntax::trim_key_whitespace`]).
/// Between two entry separators, whitespace and comments alone are not an entry, so
/// `[a, , b,]` has two entries. Before a key-value separator they are an entry, whose key
/// is empty if the list trims keys.
///
/// The spec for a value is looked up by the text of the key: the characters of the key,
/// with comments and the delimiters of groups left out, so `{title}=x` has the key
/// `title`. A key that contains a callable has no text.
///
/// # Values
///
/// [`with_key`](KeyValsArgumentParser::with_key) sets the [`ArgumentSpec`] for the value of
/// a key, and
/// [`with_unknown_key_value`](KeyValsArgumentParser::with_unknown_key_value) the one for
/// every other key, which by default is the default value parser. A value is read under the
/// parsing state of the list's content with the spec's
/// [`parsing_state_delta`](ArgumentSpec::parsing_state_delta) applied. Any
/// [`ArgumentParser`] can read a value, another `KeyValsArgumentParser` included. To give
/// the default value parser a parsing state of its own, use
/// [`value_parser`](KeyValsArgumentParser::value_parser).
///
/// Two kinds of entry differ in the tree and for the reader:
///
/// - A bare key (`draft`) has no value.
/// - A key with a key-value separator has a value, even if nothing follows the separator:
///   the value of `draft=` is provided, and its content is empty.
///
/// A value is also provided, with empty content, if its own parser reports the argument as
/// absent, for instance the parser of an optional `[…]` that is not there. The key-value
/// separator is part of the argument, so an argument is there.
///
/// The parser of a value does not know the separators of the list. One that also accepts a
/// single expression, as [`GroupArgumentParser::new`](super::GroupArgumentParser::new) does
/// by default, reads the entry separator of `[title=, draft]` as the value of `title`. Turn
/// this fallback off for a value
/// ([`with_expression_fallback`](super::GroupArgumentParser::with_expression_fallback)), as
/// the example does.
///
/// Each key and each value begins under the parsing state of the list's content. A
/// definition made inside one entry has no effect on the following entries.
///
/// The parser does not report an unknown key, a repeated key or a key without a value.
///
/// # The parsing state of the content
///
/// Three state changes can apply to a list, each to a smaller part of the argument than the
/// one before:
///
/// - the [`parsing_state_delta`](ArgumentSpec::parsing_state_delta) of the argument's own
///   spec covers the whole argument, including the search for the opening delimiter and the
///   whitespace and comments before it;
/// - the *content state delta*
///   ([`with_content_state_delta`](KeyValsArgumentParser::with_content_state_delta)) covers
///   what stands between the delimiters of the list: keys, separators, values, and the
///   whitespace and comments around them;
/// - the `parsing_state_delta` of the spec of a value covers this value.
///
/// Each one is applied on top of the ones before it. A group nested in the list inherits the
/// state at its place, and so the content state delta, unless
/// [`without_content_state_delta_in_nested_groups`](KeyValsArgumentParser::without_content_state_delta_in_nested_groups)
/// is set. Without a content state delta, the content is read under the state of the
/// argument.
///
/// # Paragraph breaks
///
/// The parser reports nothing of its own for a paragraph break in the list. What the
/// language records for the break decides how it is read:
///
/// - Whitespace characters are whitespace, and are left out of keys and values as other
///   whitespace is. This is the default style of the latexlike preset.
/// - A node that is not characters is content like any other node. The preset's
///   [`ParagraphBreakStyle::Specials`](crate::latexlike::ParagraphBreakStyle::Specials)
///   records a callable. It is then part of the key, or of a value that the default value
///   parser reads without delimiters. After a value that is complete, such as
///   `{a}`, it is reported as [`UnexpectedContentAfterValue`], and in a key that must be
///   plain characters as [`KeyNotPlainCharacters`].
///
/// A language that does not allow paragraph breaks in a list reports them itself, when it
/// reads the entries.
///
/// To make blank lines plain whitespace in either style, turn the paragraph rules off with
/// [`ParagraphOverrides::disable`](crate::core::token::ParagraphOverrides::disable) in the
/// content state delta
/// ([`with_content_state_delta`](KeyValsArgumentParser::with_content_state_delta)). This
/// applies to everything in the list, so braces do not bring paragraph breaks back: a blank
/// line inside `title={…}` is plain whitespace, too, unless
/// [`without_content_state_delta_in_nested_groups`](KeyValsArgumentParser::without_content_state_delta_in_nested_groups)
/// is set. In the [`parsing_state_delta`](ArgumentSpec::parsing_state_delta) of the argument's
/// spec, the same setting also covers what stands before the list, whose opening delimiter
/// may then follow a blank line.
///
/// # Content
///
/// The argument's content is the children of its group: the entries of a list, or the nodes
/// of a plain value ([`with_plain_form`](KeyValsArgumentParser::with_plain_form)). The
/// delimiters are not part of it. A [`transform`](crate::transform) pass that replaces the
/// content of a list keeps them.
///
/// # The tree of a list
///
/// The list `[a = 1, b]` is recorded as follows (a delimiter pair stands after each group):
///
/// ```text
/// group "[" … "]"                 the list
/// ├─ group "" … ","               the entry `a = 1,`
/// │  ├─ group "" … ""             its key
/// │  │  └─ Chars "a"
/// │  └─ callable ""               its value, with the region:
/// │     ├─ Chars " "
/// │     ├─ Chars "="              the key-value separator
/// │     ├─ Chars " "
/// │     └─ Chars "1"              the content
/// └─ group "" … ""                the entry ` b`
///    ├─ Chars " "
///    └─ group "" … ""             its key
///       └─ Chars "b"
/// ```
///
/// - **The list** is a group with the delimiters of the argument and *without a class*
///   ([`GroupData::group_type`] is `None`). Only a plain value has a group with the class of
///   its delimiters. The children of the list are its entries and nothing else.
/// - **An entry** is a group without a class and with an empty opening delimiter. Its closing
///   delimiter is the entry separator, or empty if the end of the list ends the entry. An
///   entry holds all nodes of its part of the list, so the span of its node includes the
///   whitespace and comments around the key and the value, and the separator.
/// - **The key** is a group without a class and with empty delimiters over the nodes of the
///   key. Whitespace and comments that are not part of the key stand before it, and, for a
///   bare key, after it.
/// - **The value** follows the key immediately: a [`Callable`](NodeKind::Callable) node with
///   an empty name and a [`StandaloneArgumentsSpec`], whose one argument is the value. The
///   region of this argument begins right after the key. It holds the key-value separator as
///   a [`Chars`](NodeKind::Chars) node, with the whitespace and comments around it, and then
///   what the parser of the value returned. The separator is never part of the content. A bare
///   key has no value node.
/// - **After the value** stand the whitespace and comments before the entry separator that
///   the parser of the value did not read, and in a tolerant parse the content that is
///   reported as [`UnexpectedContentAfterValue`].
///
/// Where only whitespace and comments stand between two entry separators, or nothing at all,
/// there is a group like that of an entry, but without a key: the list `[a,,b]` has three
/// children and two entries. After the last separator, there is such a group only if
/// something stands there.
///
/// This parser reads the group of the list itself. A group parser that a driver supplies
/// ([`ParseDriver::make_group_parser`](crate::core::ParseDriver::make_group_parser)) is
/// used for the groups inside the list and not for this one.
///
/// # Configuration errors
///
/// The builder methods accept every value. When the parser runs, it reports an
/// implementation error, which stops a tolerant parse as well, if a key was given twice, if
/// the two separators are equal or one of them is whitespace, if a list of delimiter rules
/// is empty, or if there is a key-value separator and no
/// [`with_standalone_arguments_form`](KeyValsArgumentParser::with_standalone_arguments_form).
///
/// Requires a language with the groups feature ([`LangHasGroups`]).
pub struct KeyValsArgumentParser<L: Lang> {
    form: GroupArgumentForm<L>,
    syntax: KeyValsSyntax<L>,
    optional: bool,
    require_adjacent: bool,
    plain_form: Option<PlainForm<L>>,
    keys_as_plain_characters: bool,
    standalone_arguments_form: Option<StandaloneArgumentsForm<L>>,
    content_state_delta: Option<ParsingStateDelta<L>>,
    content_state_delta_in_nested_groups: bool,
    keys: BTreeMap<Box<str>, Arc<ArgumentSpec<L>>>,
    /// The first key given twice: a configuration error, reported where the parser runs.
    duplicate_key: Option<Box<str>>,
    // Created once, in the constructor: the records of a parsed tree name the spec that
    // read a value by `Arc` identity.
    unknown_key_value: Arc<ArgumentSpec<L>>,
    value_parser: Arc<KeyValsValueArgumentParser<L>>,
}

/// The settings of the plain form ([`KeyValsArgumentParser::with_plain_form`]).
struct PlainForm<L: Lang> {
    unwrap_lone_group: Option<L::GroupTypeId>,
}

impl<L: LangHasGroups> KeyValsArgumentParser<L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    /// A mandatory list delimited by any group of class `group_type` that the parsing state
    /// declares — `{…}` for the latexlike content class.
    pub fn new(
        group_type: L::GroupTypeId,
        syntax: KeyValsSyntax<L>,
    ) -> KeyValsArgumentParser<L> {
        KeyValsArgumentParser::with_form(GroupArgumentForm::Class(group_type), syntax)
    }

    /// A mandatory list delimited by any of the given rules: whichever pair opens at the
    /// position becomes the delimiters of the list.
    ///
    /// The rules are installed as temporary group rules for this argument, exactly as
    /// [`OptionalGroupArgumentParser`](super::OptionalGroupArgumentParser) does, so the
    /// language need not declare them. `rules` must not be empty. An empty rule set is
    /// reported as an implementation error when the parser runs.
    pub fn any_of(
        rules: impl IntoIterator<Item = Arc<GroupRule<L>>>,
        syntax: KeyValsSyntax<L>,
    ) -> KeyValsArgumentParser<L> {
        let rules: Vec<Arc<GroupRule<L>>> = rules.into_iter().collect();
        KeyValsArgumentParser::with_form(GroupArgumentForm::Rules(rules), syntax)
    }

    fn with_form(
        form: GroupArgumentForm<L>,
        syntax: KeyValsSyntax<L>,
    ) -> KeyValsArgumentParser<L> {
        let value_parser = Arc::new(KeyValsValueArgumentParser {
            entry_separator: syntax.entry_separator,
            trim_whitespace: syntax.trim_value_whitespace,
            value_group: syntax.value_group.clone(),
        });
        KeyValsArgumentParser {
            form,
            syntax,
            optional: false,
            require_adjacent: false,
            plain_form: None,
            keys_as_plain_characters: false,
            standalone_arguments_form: None,
            content_state_delta: None,
            content_state_delta_in_nested_groups: true,
            keys: BTreeMap::new(),
            duplicate_key: None,
            unknown_key_value: Arc::new(ArgumentSpec::new_unnamed(Arc::clone(&value_parser))),
            value_parser,
        }
    }
}

impl<L: LangHasGroups> KeyValsArgumentParser<L> {
    /// Makes the argument optional: where no opening delimiter follows, it is absent,
    /// silently, and nothing is consumed.
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// Requires the opening delimiter to come immediately: no whitespace and no comment
    /// between the preceding token and the opener.
    ///
    /// Off by default. An opener that follows whitespace or a comment then counts as the
    /// argument missing. See [`peek_adjacent_argument`] for exactly what counts as adjacent.
    pub fn require_adjacent(mut self) -> Self {
        self.require_adjacent = true;
        self
    }

    /// Also accepts a plain value in place of a list, as in `\item[My tag]`.
    ///
    /// The argument is a plain value if no separator stands at the top level. It is then
    /// read and recorded exactly as
    /// [`OptionalGroupArgumentParser`](super::OptionalGroupArgumentParser) reads and records
    /// an argument: nothing is trimmed, and the content is the children of the group. With
    /// `unwrap_lone_group`, the content is the children of a lone child group of that class
    /// instead
    /// ([`with_unwrap_lone_group`](super::OptionalGroupArgumentParser::with_unwrap_lone_group)),
    /// so `[{a, b}]` is the plain value `a, b`.
    ///
    /// One difference concerns a driver that supplies a group parser of its own
    /// ([`ParseDriver::make_group_parser`](crate::core::ParseDriver::make_group_parser)):
    /// `OptionalGroupArgumentParser` uses it for the group of the argument, and this parser
    /// does not.
    ///
    /// A content state delta
    /// ([`with_content_state_delta`](KeyValsArgumentParser::with_content_state_delta))
    /// applies to a plain value as to a list. `OptionalGroupArgumentParser` has no such
    /// setting, so under a content state delta the nodes can differ from those that it
    /// returns. Which nodes are the content is still decided in the same way.
    ///
    /// Without this setting, every argument is a list, and `[My tag]` is a list of one bare
    /// key.
    ///
    /// The group of the argument tells the two forms apart: it has no class for a list, and
    /// the class of its delimiters for a plain value.
    /// [`extract::keyvals_argument`](crate::extract::keyvals_argument) makes this distinction.
    pub fn with_plain_form(mut self, unwrap_lone_group: Option<L::GroupTypeId>) -> Self {
        self.plain_form = Some(PlainForm { unwrap_lone_group });
        self
    }

    /// Requires every key to consist of characters only. A key that contains a group, a
    /// callable or a comment is reported as [`KeyNotPlainCharacters`].
    ///
    /// Whitespace and comments that are trimmed off a key are not part of it.
    pub fn with_keys_as_plain_characters(mut self) -> Self {
        self.keys_as_plain_characters = true;
        self
    }

    /// Sets what the language records on the node of a value. Required unless the list has
    /// no key-value separator.
    pub fn with_standalone_arguments_form(mut self, form: StandaloneArgumentsForm<L>) -> Self {
        self.standalone_arguments_form = Some(form);
        self
    }

    /// Reads the content of the list under a parsing state of its own: the state of the
    /// argument with `delta` applied. A second call replaces the delta of the first.
    ///
    /// The delta applies to everything between the delimiters of the list: to keys and
    /// values, to the separators and the whitespace and comments around them, to what follows
    /// a value, and to a plain value
    /// ([`with_plain_form`](KeyValsArgumentParser::with_plain_form)). Groups nested in the
    /// list inherit it, unless
    /// [`without_content_state_delta_in_nested_groups`](KeyValsArgumentParser::without_content_state_delta_in_nested_groups)
    /// is set.
    ///
    /// The delta does not apply before the opening delimiter has been read. The whitespace and
    /// comments before it, the check of
    /// [`require_adjacent`](KeyValsArgumentParser::require_adjacent) and the opening delimiter
    /// itself are read under the state of the argument, so the delta never decides whether the
    /// argument is there. The [`parsing_state_delta`](ArgumentSpec::parsing_state_delta) of the
    /// argument's spec, in contrast, covers all of this and the content as well.
    ///
    /// The `parsing_state_delta` of the spec of a value is applied on top of `delta`. A value
    /// that needs a feature which `delta` turns off turns it on again there:
    /// `enabled: Some(true)` in the overrides of the feature restores it with its original
    /// rules.
    ///
    /// Group rules for the content belong in [`GroupOverrides::rules`], not in
    /// [`GroupOverrides::temporary`]: temporary rules end where a group is entered, and so at
    /// the opening delimiter of the list.
    ///
    /// # Example
    ///
    /// A list of targets, as in `\ref{a,b}`. In the content, commands and specials are off,
    /// so `\` and `~` are ordinary characters. Everything else is read as before: `$` still
    /// opens a math group, and `%` begins a comment. To turn these off as well, set
    /// [`GroupOverrides::rules`] and use
    /// [`CommentOverrides::disable`](crate::core::token::CommentOverrides::disable).
    ///
    /// ```
    /// use std::sync::Arc;
    /// use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
    /// use techy::core::specs::{ArgumentSpec, Package};
    /// use techy::core::token::{CommandOverrides, SpecialsOverrides, TokenRulesOverrides};
    /// use techy::core::{Language, ParsingState, ParsingStateDelta};
    /// use techy::error::Recovery;
    /// use techy::extract::{self, KeyValsArgument};
    /// use techy::latexlike::{CallableType, GroupType, Latexlike, LatexlikeDriver, MacroSpec};
    ///
    /// let targets = KeyValsArgumentParser::new(
    ///     GroupType::Content,
    ///     KeyValsSyntax {
    ///         key_value_separator: None,
    ///         ..KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content))
    ///     },
    /// )
    /// .with_content_state_delta(ParsingStateDelta::new().rules(TokenRulesOverrides {
    ///     commands: CommandOverrides::disable(),
    ///     specials: SpecialsOverrides::disable(),
    ///     ..TokenRulesOverrides::default()
    /// }));
    ///
    /// let mut package: Package<Latexlike> = Package::new("mydefs");
    /// package.insert(
    ///     CallableType::Macro,
    ///     "ref",
    ///     Arc::new(MacroSpec::new(vec![Arc::new(ArgumentSpec::new(targets, "targets"))])),
    /// );
    /// let language: Language<Latexlike> = Language::new(
    ///     LatexlikeDriver::new(Recovery::Strict),
    ///     ParsingState::lang_initial_with_packages([package]).expect("seed state"),
    /// );
    ///
    /// // `\x` is not defined, but in the list it is not a command.
    /// let result = language.parse(r"\ref{sec:a, eq:\x~1}").unwrap();
    /// let node = result.tree.root().child(0).unwrap();
    /// let Some(KeyValsArgument::List(list)) = extract::keyvals_argument(node, 0).unwrap() else {
    ///     panic!("this argument is a list")
    /// };
    /// let keys: Vec<_> = list.iter().map(|entry| entry.key().unwrap().into_owned()).collect();
    /// assert_eq!(keys, ["sec:a", r"eq:\x~1"]);
    /// ```
    pub fn with_content_state_delta(mut self, delta: ParsingStateDelta<L>) -> Self {
        self.content_state_delta = Some(delta);
        self
    }

    /// Reads the groups nested in the list without the content state delta
    /// ([`with_content_state_delta`](KeyValsArgumentParser::with_content_state_delta)).
    /// Without a content state delta, this setting has no effect.
    ///
    /// With commands off in the content, `[\x, k={\x}, l=a{\x}]` then has the characters
    /// `\x` as its first key, and an invocation of `\x` inside both pairs of braces.
    ///
    /// The setting is for the groups that the list opens itself:
    ///
    /// - A group in a key, in a plain value
    ///   ([`with_plain_form`](KeyValsArgumentParser::with_plain_form)) and in the content that
    ///   is reported as [`UnexpectedContentAfterValue`] is read under the state that the
    ///   content of the list has without the delta.
    /// - A group in a value that the default value parser reads
    ///   ([`value_parser`](KeyValsArgumentParser::value_parser)), and the group that protects
    ///   such a value, is read under the state that the value has without the delta. The
    ///   [`parsing_state_delta`](ArgumentSpec::parsing_state_delta) of the value's own spec
    ///   stays in force.
    ///
    /// Only the inside of a group is read without the delta. Whether a group opens at all is
    /// decided at its place, under the delta: if the delta turns the group rules off, `{` in a
    /// key is a character.
    ///
    /// These states are those at the beginning of the key or value: a definition made before
    /// the group in the same key or value is not in force inside the group. Groups further
    /// inside inherit the state of the group they stand in.
    ///
    /// The setting does not affect the arguments of a callable, which inherit the state at the
    /// place of the callable. Nor does it affect a value with a parser of another type, a
    /// nested `KeyValsArgumentParser` included: the value is read with the delta, and so are
    /// the groups in it.
    ///
    /// The setting is meant for a delta that restricts what is read, by its token rules. The
    /// content of the list still encloses its nested groups. A state event that is resolved
    /// against the enclosing states
    /// ([`ParseDriver::resolve_state_event`](crate::core::ParseDriver::resolve_state_event))
    /// therefore finds the content state among them, with the delta. In the LaTeX-like preset,
    /// this concerns a nested group that is in math mode where the content of the list is not,
    /// because the delta leaves math mode or because the `parsing_state_delta` of a value's
    /// spec enters it: an event in the group that leaves math mode
    /// ([`Event::ExitMathContext`](crate::latexlike::Event::ExitMathContext)) returns to the
    /// state of the content, with the delta. Where the delta leaves math mode, the same event
    /// in the `parsing_state_delta` of a value's spec has this effect on the groups in the
    /// value.
    pub fn without_content_state_delta_in_nested_groups(mut self) -> Self {
        self.content_state_delta_in_nested_groups = false;
        self
    }

    /// Reads the value of the key `key` with the argument spec `value`.
    ///
    /// `key` is compared with the text of a key as it is; whitespace is significant. Each
    /// key may be given once. A repeated key is reported as an implementation error when
    /// the parser runs.
    pub fn with_key(mut self, key: impl Into<Box<str>>, value: Arc<ArgumentSpec<L>>) -> Self {
        match self.keys.entry(key.into()) {
            Entry::Vacant(slot) => {
                slot.insert(value);
            }
            Entry::Occupied(slot) => {
                self.duplicate_key.get_or_insert_with(|| slot.key().clone());
            }
        }
        self
    }

    /// Reads the value of every key without a spec of its own with the argument spec
    /// `value`, in place of the default value parser.
    pub fn with_unknown_key_value(mut self, value: Arc<ArgumentSpec<L>>) -> Self {
        self.unknown_key_value = value;
        self
    }

    /// The default value parser of this list, to build the spec of a key whose value only
    /// needs a parsing state of its own.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use techy::core::constructs::{
    ///     KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup,
    /// };
    /// use techy::core::specs::ArgumentSpec;
    /// use techy::core::ParsingStateDelta;
    /// use techy::latexlike::{standalone_arguments_form, GroupType, Latexlike, Mode};
    ///
    /// let list: KeyValsArgumentParser<Latexlike> = KeyValsArgumentParser::new(
    ///     GroupType::Content,
    ///     KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content)),
    /// )
    /// .with_standalone_arguments_form(standalone_arguments_form());
    /// let formula = ArgumentSpec::new(list.value_parser(), "formula")
    ///     .with_state_delta(ParsingStateDelta::new().mode(Mode::Math));
    /// let list = list.with_key("formula", Arc::new(formula));
    /// # let _ = list;
    /// ```
    pub fn value_parser(&self) -> Arc<KeyValsValueArgumentParser<L>> {
        Arc::clone(&self.value_parser)
    }

    /// What is wrong with the configuration, if anything.
    fn configuration_error(&self) -> Option<String> {
        let problem = if matches!(&self.form, GroupArgumentForm::Rules(rules) if rules.is_empty())
        {
            String::from("‘KeyValsArgumentParser::any_of’ must be given at least one group rule")
        } else if let Some(key) = &self.duplicate_key {
            format!("the key ‘{key}’ is given twice")
        } else if self.syntax.key_value_separator == Some(self.syntax.entry_separator) {
            format!(
                "the entry separator and the key-value separator may not both be ‘{}’",
                self.syntax.entry_separator
            )
        } else if self.syntax.entry_separator.is_whitespace()
            || self.syntax.key_value_separator.is_some_and(char::is_whitespace)
        {
            String::from("a separator may not be a whitespace character")
        } else if self.syntax.key_value_separator.is_none() {
            return None; // the remaining settings matter only where values can occur
        } else if self.standalone_arguments_form.is_none() {
            String::from(
                "a list with a key-value separator needs \
                 ‘KeyValsArgumentParser::with_standalone_arguments_form’",
            )
        } else if self.syntax.value_group.is_empty() {
            String::from("‘KeyValsValueGroup::Rules’ must hold at least one group rule")
        } else {
            return None;
        };
        Some(format!("Misconfigured argument parser ‘KeyValsArgumentParser’: {problem}"))
    }

    /// The opening delimiter of the list, if one opens at the unconsumed token `next`:
    /// probed with the minted rules in force in the rule form, `next` itself in the class
    /// form.
    fn match_open<'s>(
        &self,
        cx: &mut ParseContext<'_, 's, L>,
        next: &Token<L>,
    ) -> ConstructParserResult<L, Option<MintedGroupMatch<L>>> {
        match &self.form {
            GroupArgumentForm::Rules(rules) => probe_minted_group(cx, rules),
            GroupArgumentForm::Class(group_type) => Ok(match cx.tokens.token_kind(next) {
                TokenKind::GroupOpen { rule, .. } if rule.group_type == *group_type => {
                    Some(MintedGroupMatch {
                        open: next.clone(),
                        rule: Arc::clone(rule),
                        contents_state: Arc::clone(&cx.state),
                    })
                }
                _ => None,
            }),
        }
    }
}

impl<L: LangHasGroups> ArgumentParser<L> for KeyValsArgumentParser<L>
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
        if let Some(problem) = self.configuration_error() {
            return Err(cx.implementation_error_with_kind(
                ImplementationErrorKind::MisconfiguredParser,
                problem,
                cx.here(),
            ));
        }
        let mut noise = if self.require_adjacent {
            peek_adjacent_argument(cx)?
        } else {
            scan_argument_noise(cx)?
        };
        let matched = match noise.next.clone() {
            Some(next) => self.match_open(cx, &next)?,
            None => None,
        };
        let Some(MintedGroupMatch { open, rule, contents_state }) = matched else {
            if self.optional {
                noise.rewind(cx);
                return Ok(None);
            }
            return missing_mandatory(cx, noise, spec);
        };

        stage_pre_space(cx, &mut noise.nodes, &open)?;
        cx.tokens.move_to(&open, TokenEdge::EndPastPostSpace);
        // From here on, the content state delta applies: the probe above was not under it.
        let (contents_state, nested_group_base) = match &self.content_state_delta {
            Some(delta) => {
                let state = cx.with_parsing_state(Arc::clone(&contents_state), |cx| {
                    cx.derive_state(delta)
                })?;
                let is_reverted = !self.content_state_delta_in_nested_groups;
                (state, is_reverted.then_some(contents_state))
            }
            None => (contents_state, None),
        };
        // The list runs as a construct of its own, as a group does (`parse_group`): the
        // values are parsed between two content runs, so the descent guard counts a chain
        // of nested lists only through this level.
        let mut list_parser = KeyValsListParser {
            list: self,
            open,
            rule,
            nested_group_base,
            standalone_specs: Vec::new(),
        };
        let (group, _delta) = cx.parse_construct(&mut list_parser, Some(contents_state), None)?;

        // The children of the group are the content in both forms. Only a plain value can have
        // a lone child of a class to look through: the children of a list have no class.
        let unwrap_lone_group =
            self.plain_form.as_ref().and_then(|plain_form| plain_form.unwrap_lone_group);
        let parent = content_parent(cx, group, unwrap_lone_group);
        let content = ContentNodes::InChildrenOf(parent, 0..staged_child_count(cx, parent));
        noise.nodes.push(group);
        Ok(Some(ParsedArgumentNodes::new(noise.nodes, content, Default::default())))
    }

    /// Whether the argument is optional
    /// ([`optional`](KeyValsArgumentParser::optional)): a mandatory list needs at least its
    /// delimiters.
    fn can_match_empty(&self) -> bool {
        self.optional
    }

    /// Identifies the argument spec of a value: by its key
    /// ([`with_key`](KeyValsArgumentParser::with_key)), or as the one for every other key
    /// ([`with_unknown_key_value`](KeyValsArgumentParser::with_unknown_key_value)). Failing
    /// that, asks the parsers of these argument specs, which finds the argument specs of a
    /// list that is itself a value.
    ///
    /// # Errors
    ///
    /// The errors of the parsers; and [`SerialValueError::NestingTooDeep`], as
    /// [`SerializeError::Value`], if the search comes to more lists inside one another than
    /// a serialized value can have levels ([`SerialValue::MAX_NESTING_DEPTH`]). The parsers
    /// are searched in the order of their keys, each to its end, and the first match counts.
    /// The error therefore also occurs for an argument spec in a list that is not nested so
    /// deeply, if a key before it leads to lists that are.
    fn serialize_nested_argument_spec(
        &self,
        argument_spec: &Arc<ArgumentSpec<L>>,
        cx: &mut SerializeContext<'_, L>,
    ) -> Result<Option<SerialValue>, SerializeError>
    where
        L: SerializableLang,
    {
        if let Some((slot, _)) = self.value_specs().find(|(_, spec)| Arc::ptr_eq(spec, argument_spec)) {
            return Ok(Some(WireKeyValsArgumentSpec::Slot(slot.to_wire()).to_serial_value()?));
        }
        if !NestedSpecSearch::with(cx, |search| search.enter(self, argument_spec))? {
            return Ok(None);
        }
        let found = self.search_value_parsers(argument_spec, cx);
        NestedSpecSearch::with(cx, NestedSpecSearch::leave);
        found
    }

    /// Returns the argument spec that this parser holds for the serialized key, or the one
    /// that the parser of this argument spec returns.
    ///
    /// # Errors
    ///
    /// [`DeserializeError::Value`] for a value of the wrong form;
    /// [`DeserializeError::UnresolvedArgumentSpec`] for a key that has no argument spec of
    /// its own in this parser; the errors of the parser of a value.
    fn deserialize_nested_argument_spec(
        &self,
        value: &SerialValue,
        cx: &mut DeserializeContext<'_, L>,
    ) -> Result<Arc<ArgumentSpec<L>>, DeserializeError>
    where
        L: SerializableLang,
    {
        match WireKeyValsArgumentSpec::from_serial_value(value)? {
            WireKeyValsArgumentSpec::Slot(slot) => self.value_spec_at(&slot).cloned(),
            // The recursion ends: `nested` is a proper part of `value`.
            WireKeyValsArgumentSpec::Nested(WireNestedInKeyVals { slot, nested }) => {
                self.value_spec_at(&slot)?.parser.deserialize_nested_argument_spec(&nested, cx)
            }
        }
    }
}

// --- the references to the value specs in serialized data ---------------------------------

// The serialized forms stand here, beside the parser that writes and reads them: for the
// serializer and for the owner, they are opaque values ([§dd-dr:standalone-arguments]).

/// The form in which a key-value list identifies an argument spec: the slot of a value
/// spec, or the slot with the value of the parser of that value spec.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WireKeyValsArgumentSpec {
    /// The value spec of this slot: the slot alone.
    Slot(WireKeyValsSlot),
    /// An argument spec of the parser of a value spec.
    Nested(WireNestedInKeyVals),
}

/// Which value spec of a key-value list.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
enum WireKeyValsSlot {
    /// The one of this key.
    #[serial(name = "key")]
    Key(String),
    /// The one of every key without a spec of its own.
    #[serial(name = "unknown")]
    Unknown,
}

/// An argument spec that the parser of the value spec at `slot` identifies.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
struct WireNestedInKeyVals {
    /// The slot of the value spec.
    #[serial(name = "slot")]
    slot: WireKeyValsSlot,
    /// The parser's own form. Not an `Option`: a parser may write a null.
    #[serial(name = "nested")]
    nested: SerialValue,
}

impl ToSerialValue for WireKeyValsArgumentSpec {
    fn to_serial_value(&self) -> Result<SerialValue, SerialValueError> {
        match self {
            WireKeyValsArgumentSpec::Slot(slot) => slot.to_serial_value(),
            WireKeyValsArgumentSpec::Nested(nested) => nested.to_serial_value(),
        }
    }
}

impl FromSerialValue for WireKeyValsArgumentSpec {
    fn from_serial_value(value: &SerialValue) -> Result<Self, SerialValueError> {
        match value {
            // The key names of the two forms are disjoint.
            SerialValue::Map(entries) if entries.iter().any(|(key, _)| key == "slot" || key == "nested") => {
                WireNestedInKeyVals::from_serial_value(value).map(WireKeyValsArgumentSpec::Nested)
            }
            _ => WireKeyValsSlot::from_serial_value(value).map(WireKeyValsArgumentSpec::Slot),
        }
    }
}

/// Which value spec of a list: the one of a key, or the one of the unknown keys.
#[derive(Clone, Copy)]
enum ValueSlot<'p> {
    Key(&'p str),
    Unknown,
}

impl ValueSlot<'_> {
    fn to_wire(self) -> WireKeyValsSlot {
        match self {
            ValueSlot::Key(key) => WireKeyValsSlot::Key(key.into()),
            ValueSlot::Unknown => WireKeyValsSlot::Unknown,
        }
    }
}

impl<L: Lang> KeyValsArgumentParser<L> {
    /// Every value spec with its slot: the keys in order, then the one of the unknown keys.
    fn value_specs(&self) -> impl Iterator<Item = (ValueSlot<'_>, &Arc<ArgumentSpec<L>>)> {
        self.keys
            .iter()
            .map(|(key, spec)| (ValueSlot::Key(key), spec))
            .chain([(ValueSlot::Unknown, &self.unknown_key_value)])
    }

    fn value_spec_at(&self, slot: &WireKeyValsSlot) -> Result<&Arc<ArgumentSpec<L>>, DeserializeError> {
        match slot {
            WireKeyValsSlot::Unknown => Ok(&self.unknown_key_value),
            WireKeyValsSlot::Key(key) => {
                self.keys.get(key.as_str()).ok_or_else(|| DeserializeError::UnresolvedArgumentSpec {
                    detail: format!("Missing argument spec for key ‘{key}’ of a key-value list"),
                })
            }
        }
    }

    /// Asks the parser of each value spec that the search has not asked before for
    /// `argument_spec`.
    fn search_value_parsers(
        &self,
        argument_spec: &Arc<ArgumentSpec<L>>,
        cx: &mut SerializeContext<'_, L>,
    ) -> Result<Option<SerialValue>, SerializeError>
    where
        L: SerializableLang,
    {
        for (slot, spec) in self.value_specs() {
            if !NestedSpecSearch::with(cx, |search| search.ask(spec, argument_spec)) {
                continue;
            }
            if let Some(nested) = spec.parser.serialize_nested_argument_spec(argument_spec, cx)? {
                let nested = WireNestedInKeyVals { slot: slot.to_wire(), nested };
                return Ok(Some(WireKeyValsArgumentSpec::Nested(nested).to_serial_value()?));
            }
        }
        Ok(None)
    }
}

/// The search for an argument spec through lists that are values of lists, while it runs.
///
/// A list can reach itself again through a custom parser that delegates to it. The search
/// therefore passes over a list that it is inside of, and asks the parser of each value spec
/// once. It also bounds the number of lists that it is inside of: every one is a level of the
/// serialized value, whose nesting is limited, and a custom parser could create a new list at
/// every level.
struct NestedSpecSearch<L: Lang> {
    /// The lists that the search is inside of, and the argument spec that each is searched
    /// for, by address. The callers borrow them, so no other object has these addresses. A
    /// list that the search has left is not recorded: it may be dropped (a custom parser can
    /// create one for a single call), and another list may then have its address.
    open: Vec<(usize, usize)>,
    /// The value specs whose parsers were asked, and the argument spec that each was asked
    /// for: by address, with the `Arc`s, so that the addresses stay theirs.
    asked: BTreeMap<(usize, usize), AskedSpec<L>>,
}

/// A value spec whose parser was asked, and the argument spec that it was asked for.
type AskedSpec<L> = (Arc<ArgumentSpec<L>>, Arc<ArgumentSpec<L>>);

/// The search as user data of a session.
// The parsers call one another through a public method, so the record travels with the
// session of `cx`, as user data of a type that no other code can name: the serializer itself
// knows nothing of this search ([§dd-dr:standalone-arguments]).
struct RunningSearch<L: Lang>(Arc<NestedSpecSearch<L>>);

impl<L: SerializableLang> NestedSpecSearch<L> {
    /// Calls `f` with the running search, or with a new one if none is running.
    fn with<R>(cx: &mut SerializeContext<'_, L>, f: impl FnOnce(&mut Self) -> R) -> R {
        let running = cx.user_data::<RunningSearch<L>>().map(|running| Arc::clone(&running.0));
        let mut search = running.unwrap_or_default();
        // The session lets go of the record first, so that `make_mut` has nothing to copy.
        cx.session_mut().set_user_data(RunningSearch::<L>(Arc::default()));
        let result = f(Arc::make_mut(&mut search));
        cx.session_mut().set_user_data(RunningSearch(search));
        result
    }

    /// Enters `list`, or returns `false` if the search is inside of it already.
    fn enter(
        &mut self,
        list: &KeyValsArgumentParser<L>,
        argument_spec: &Arc<ArgumentSpec<L>>,
    ) -> Result<bool, SerialValueError> {
        let visit = (core::ptr::from_ref(list).cast::<()>() as usize, spec_address(argument_spec));
        if self.open.contains(&visit) {
            return Ok(false);
        }
        if self.open.len() >= SerialValue::MAX_NESTING_DEPTH {
            return Err(SerialValueError::NestingTooDeep { limit: SerialValue::MAX_NESTING_DEPTH });
        }
        self.open.push(visit);
        Ok(true)
    }

    /// Leaves the innermost list. The search ends with the outermost one, and the next search
    /// begins with an empty record.
    fn leave(&mut self) {
        self.open.pop();
        if self.open.is_empty() {
            self.asked.clear();
        }
    }

    /// Records that the parser of `value_spec` is asked for `argument_spec`, or returns
    /// `false` if it was asked before.
    fn ask(&mut self, value_spec: &Arc<ArgumentSpec<L>>, argument_spec: &Arc<ArgumentSpec<L>>) -> bool {
        match self.asked.entry((spec_address(value_spec), spec_address(argument_spec))) {
            Entry::Occupied(_) => false,
            Entry::Vacant(entry) => {
                entry.insert((Arc::clone(value_spec), Arc::clone(argument_spec)));
                true
            }
        }
    }
}

fn spec_address<L: Lang>(spec: &Arc<ArgumentSpec<L>>) -> usize {
    Arc::as_ptr(spec).cast::<()>() as usize
}

// Manual impls: a derive would add bounds on `L`.

impl<L: Lang> Default for NestedSpecSearch<L> {
    fn default() -> Self {
        NestedSpecSearch { open: Vec::new(), asked: BTreeMap::new() }
    }
}

impl<L: Lang> Clone for NestedSpecSearch<L> {
    fn clone(&self) -> Self {
        NestedSpecSearch { open: self.open.clone(), asked: self.asked.clone() }
    }
}

// --- the list ---------------------------------------------------------------------------

/// Parses the interior of a key-value list whose opening delimiter is consumed, and stages
/// the list group: the counterpart of [`GroupParser`](super::GroupParser). `cx.state` is
/// the state the group is recorded under and the base of the interior state.
struct KeyValsListParser<'p, L: Lang> {
    list: &'p KeyValsArgumentParser<L>,
    open: Token<L>,
    rule: Arc<GroupRule<L>>,
    /// The state of the contents without the content state delta: the base state of the
    /// groups that the reading of the list itself opens. Set if nested groups do not inherit
    /// the state of the run they stand in
    /// ([`KeyValsArgumentParser::without_content_state_delta_in_nested_groups`]).
    nested_group_base: Option<Arc<ParsingState<L>>>,
    /// The spec of the value nodes, one per value spec used in this run. The key is
    /// compared by `Arc` identity.
    #[allow(clippy::type_complexity)]
    standalone_specs: Vec<(Arc<ArgumentSpec<L>>, Arc<dyn CallableSpec<L>>)>,
}

/// What stands inside the delimiters of a key-value argument.
struct ListContents<L: Lang> {
    /// The entry groups of a list, or the nodes of a plain value as read.
    nodes: Vec<BuildId>,
    is_plain: bool,
    end: ListEnd<L>,
}

/// How a list ends.
enum ListEnd<L: Lang> {
    /// The list's own closing delimiter, not consumed yet.
    Closed { span: SourceSpan<L::SourceOrigin>, after: StreamPosition<L> },
    /// A closing delimiter of another group. The list is unclosed.
    StrayClose { span: SourceSpan<L::SourceOrigin> },
    /// The end of the input. The list is unclosed.
    EndOfInput,
}

/// How a stretch ends: the part of a list between two entry separators, which becomes one
/// entry group. The token it ends at is not consumed.
enum StretchEnd<L: Lang> {
    EntrySeparator { span: SourceSpan<L::SourceOrigin>, after: StreamPosition<L> },
    List(ListEnd<L>),
}

/// What the content loop reads from the beginning of a stretch up to the next separator of
/// either kind.
struct KeyRun<L: Lang> {
    nodes: Vec<BuildId>,
    /// The specials that begin with a separator ([`SeparatorReadAsSpecials`]).
    hidden_separators: Vec<HiddenSeparator<L>>,
    end: KeyRunEnd<L>,
}

/// How a [`KeyRun`] ends. The token it ends at is not consumed.
enum KeyRunEnd<L: Lang> {
    KeyValueSeparator(KeyValueSeparator<L>),
    Stretch(StretchEnd<L>),
}

struct KeyValueSeparator<L: Lang> {
    separator: char,
    span: SourceSpan<L::SourceOrigin>,
    after: StreamPosition<L>,
}

impl<L: LangHasGroups> ConstructParser<L> for KeyValsListParser<'_, L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    type Output = BuildId;

    // The shell is `GroupParser::parse`'s, which see: the same interior state, frame and
    // unclosed-group recovery, so that a plain value is what an ordinary group is.
    fn parse(
        &mut self,
        cx: &mut ParseContext<'_, '_, L>,
    ) -> ConstructParserResult<L, (BuildId, Option<Box<ParsingStateDelta<L>>>)> {
        let interior_state = cx.group_interior_state(&self.rule)?;
        let open_span = cx.tokens.source_span_of(&self.open);
        let frame = Frame {
            title: FrameTitle::Quoted { label: "group", name: open_span.clone() },
            span: open_span.clone(),
        };
        let contents = cx.with_frame(frame, |cx| {
            cx.with_parsing_state(interior_state, |cx| self.parse_contents(cx))
        })?;

        let (close_span, end) = match contents.end {
            ListEnd::Closed { span, after } => {
                cx.tokens.move_to_position(&after);
                (Some(span), after)
            }
            ListEnd::StrayClose { span } => {
                cx.recover(
                    UnclosedGroup::new(&*self.rule.close, UnclosedGroupFound::StrayClose),
                    span,
                )?;
                (None, cx.tokens.position_here())
            }
            ListEnd::EndOfInput => {
                cx.recover(
                    UnclosedGroup::new(&*self.rule.close, UnclosedGroupFound::EndOfInput),
                    open_span.clone(),
                )?;
                (None, cx.tokens.position_here())
            }
        };

        let span = cx
            .source_span_within(&cx.tokens.position_at(&self.open, TokenEdge::Start), &end)?;
        let open = node_text_content(&open_span, &span);
        let close = match &close_span {
            Some(close_span) => node_text_content(close_span, &span),
            None => TextContent::empty(),
        };
        // The class tells the two forms apart: the group of a list has none.
        let group_type = contents.is_plain.then_some(self.rule.group_type);
        let data = GroupData { group_type, open, close };
        let group = cx
            .stage_node(
                NodeKind::group(data),
                span.clone(),
                Arc::clone(&cx.state),
                contents.nodes,
            )
            .map_err(|error| cx.staging_error(error, span))?;
        Ok((group, None))
    }
}

impl<L: LangHasGroups> KeyValsListParser<'_, L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    /// The interior loop, one stretch per turn. `cx.state` is the interior state, and every
    /// key and every value starts from it.
    fn parse_contents(
        &mut self,
        cx: &mut ParseContext<'_, '_, L>,
    ) -> ConstructParserResult<L, ListContents<L>> {
        let mut entries = Vec::new();
        let mut is_first = true;
        loop {
            let begin = cx.tokens.position_here();
            let run = self.read_key_run(cx)?;
            let run_end = match run.end {
                // No separator in the whole argument: a plain value, left as read.
                KeyRunEnd::Stretch(StretchEnd::List(end))
                    if is_first && self.list.plain_form.is_some() =>
                {
                    return Ok(ListContents { nodes: run.nodes, is_plain: true, end });
                }
                end => end,
            };
            is_first = false;
            let state = Arc::clone(&cx.state);
            warn_hidden_separators(cx, &state, run.hidden_separators);
            let (nodes, end) = match run_end {
                KeyRunEnd::KeyValueSeparator(separator) => {
                    self.parse_entry_with_value(cx, run.nodes, &begin, separator)?
                }
                KeyRunEnd::Stretch(end) => (self.stage_bare_key(cx, run.nodes, &begin)?, end),
            };
            match end {
                StretchEnd::EntrySeparator { span, after } => {
                    entries.push(self.stage_separated_entry(cx, nodes, &begin, &span, &after)?);
                    cx.tokens.move_to_position(&after);
                }
                StretchEnd::List(end) => {
                    if !nodes.is_empty() {
                        entries.push(stage_wrapper(cx, nodes, &begin, &cx.tokens.position_here())?);
                    }
                    return Ok(ListContents { nodes: entries, is_plain: false, end });
                }
            }
        }
    }

    /// The states of the constructs nested in a content run of the list itself. An invocation
    /// always inherits the state of the run.
    fn child_states<'c>(&self) -> ChildStateSpec<'c, L> {
        let group = match &self.nested_group_base {
            Some(base) => GroupChildState::Fixed(Arc::clone(base)),
            None => GroupChildState::Inherit,
        };
        ChildStateSpec { group, invocation: InvocationChildState::Inherit }
    }

    /// Runs the content loop up to the next separator at the top level or to the end of the
    /// list.
    fn read_key_run(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
    ) -> ConstructParserResult<L, KeyRun<L>> {
        let entry_separator = self.list.syntax.entry_separator;
        let key_value_separator = self.list.syntax.key_value_separator;
        // The separator that ended the run, and the position past it.
        let found = RefCell::new(None);
        let hidden_separators = RefCell::new(Vec::new());
        let stop = |token: &Token<L>, reader: &dyn TokenReader<'_, L>| {
            match reader.token_kind(token) {
                TokenKind::Char(c) if c == entry_separator || Some(c) == key_value_separator => {
                    let end = reader.position_at(token, TokenEdge::EndPastPostSpace);
                    found.replace(Some((c, end)));
                }
                _ => {
                    let separators = [Some(entry_separator), key_value_separator];
                    hidden_separators.borrow_mut().extend(
                        separators.into_iter().flatten().filter_map(|separator| {
                            HiddenSeparator::at(token, reader, separator)
                        }),
                    );
                }
            }
            Ok(found.borrow().is_some())
        };
        let state = Arc::clone(&cx.state);
        let stop = StopSpec::at_token(TokenStopKind::Predicate(&stop), false);
        let outcome = run_nodes(cx, state, stop, self.child_states())?;
        let end = match (outcome.stop, found.into_inner()) {
            (StopCause::TokenCondition { span, after }, Some((separator, end)))
                if Some(separator) == key_value_separator && after == end =>
            {
                KeyRunEnd::KeyValueSeparator(KeyValueSeparator { separator, span, after })
            }
            (stop, found) => {
                let separator_end = found.map(|(_, end)| end);
                let end = self.stretch_end(cx, stop, &outcome.state, separator_end)?;
                KeyRunEnd::Stretch(end)
            }
        };
        Ok(KeyRun {
            nodes: outcome.nodes,
            hidden_separators: hidden_separators.into_inner(),
            end,
        })
    }

    /// Where a content run at the top level of the list ended the stretch, from the outcome of
    /// [`run_nodes`]. `state` is the state the run ended under, and `separator_end` the
    /// position past the separator that the run's stop condition matched, if it matched one.
    ///
    /// A stop cause that names another position is refused. The list is read on from there: a
    /// position that is not past the separator would make the list parser read the same
    /// separator forever.
    fn stretch_end(
        &self,
        cx: &ParseContext<'_, '_, L>,
        stop: StopCause<L>,
        state: &ParsingState<L>,
        separator_end: Option<StreamPosition<L>>,
    ) -> ConstructParserResult<L, StretchEnd<L>> {
        Ok(match stop {
            StopCause::TokenCondition { span, after } if separator_end.as_ref() == Some(&after) => {
                StretchEnd::EntrySeparator { span, after }
            }
            StopCause::TokenCondition { .. } => {
                return Err(invalid_stop_cause(cx, "TokenCondition"));
            }
            StopCause::UnexpectedGroupClose { span, after } => {
                // The test of the group parser's stop condition: the delimiter and its
                // class, under the state that read it.
                let delimiter = span.content();
                let is_own = delimiter == self.rule.close
                    && group_close_type(state, delimiter) == Some(self.rule.group_type);
                StretchEnd::List(match is_own {
                    true => ListEnd::Closed { span, after },
                    false => ListEnd::StrayClose { span },
                })
            }
            StopCause::EndOfInput => StretchEnd::List(ListEnd::EndOfInput),
            StopCause::NodeCondition => unreachable!("`run_nodes` refuses a node condition"),
        })
    }

    /// Stages the group of a stretch that an entry separator ends, with the separator as its
    /// closing delimiter. `separator_span` and `after` are the span and the end of the
    /// separator, which is not consumed yet.
    fn stage_separated_entry(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        nodes: Vec<BuildId>,
        begin: &StreamPosition<L>,
        separator_span: &SourceSpan<L::SourceOrigin>,
        after: &StreamPosition<L>,
    ) -> ConstructParserResult<L, BuildId> {
        let span = cx.source_span_within(begin, after)?;
        let separator = self.list.syntax.entry_separator;
        let close = separator_content::<L>(separator, separator_span, &span);
        stage_classless_group(cx, close, span, nodes)
    }

    /// The nodes of a stretch without a key-value separator: the key as a group, with the
    /// noise around it. A stretch of noise alone has no key. The reader stands at the token
    /// that ended the stretch, and `begin` is where the stretch began.
    fn stage_bare_key(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        run: Vec<BuildId>,
        begin: &StreamPosition<L>,
    ) -> ConstructParserResult<L, Vec<BuildId>> {
        if run.iter().all(|id| is_noise(cx, *id)) {
            return Ok(run);
        }
        let run = self.split_key(cx, run)?;
        let end = cx.tokens.position_here();
        let key = self.stage_key(cx, run.core, begin, &end)?;
        let mut nodes = run.leading;
        nodes.push(key.group);
        nodes.extend(run.trailing);
        Ok(nodes)
    }

    /// The nodes of a stretch whose key, the nodes of `run`, ends at the key-value separator
    /// `separator`, which is not consumed yet; and how the stretch ends. Leaves the reader at
    /// the start of the token that ends it.
    ///
    /// Where the recovery after misplaced content finds the end, this answer stands, and the
    /// token is not read again: a state effect in the recovered content may have changed how
    /// it reads.
    fn parse_entry_with_value(
        &mut self,
        cx: &mut ParseContext<'_, '_, L>,
        run: Vec<BuildId>,
        begin: &StreamPosition<L>,
        separator: KeyValueSeparator<L>,
    ) -> ConstructParserResult<L, (Vec<BuildId>, StretchEnd<L>)> {
        let run = self.split_key(cx, run)?;
        let key_end = cx.tokens.position_here();
        // An empty key stands right before its separator, past the noise trimmed off it.
        let key_begin = if run.core.is_empty() { &key_end } else { begin };
        let key = self.stage_key(cx, run.core, key_begin, &key_end)?;
        let mut nodes = run.leading;
        nodes.push(key.group);
        nodes.push(self.parse_value(cx, &key, run.trailing, separator)?);

        if let Err(at) = self.scan_after_value(cx, &mut nodes)? {
            // The key's text where it has one: what a key without text holds is what was
            // written.
            let name = key.text.unwrap_or_else(|| String::from(key.span.content()));
            cx.recover(UnexpectedContentAfterValue::new(name), at)?;
        }
        // Without misplaced content, this run is empty and answers how the stretch ends.
        let (misplaced, end) = self.read_to_entry_separator(cx)?;
        nodes.extend(misplaced);
        Ok((nodes, end))
    }

    /// A key run as a key, with the noise at its ends split off if the list trims keys.
    fn split_key(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        run: Vec<BuildId>,
    ) -> ConstructParserResult<L, TrimmedRun> {
        if self.list.syntax.trim_key_whitespace {
            trim_run(cx, run)
        } else {
            Ok(TrimmedRun { leading: Vec::new(), core: run, trailing: Vec::new() })
        }
    }

    /// Stages the group of a key, and checks the key if the list restricts it to plain
    /// characters. `begin` and `end` delimit where it was read.
    fn stage_key(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        key_nodes: Vec<BuildId>,
        begin: &StreamPosition<L>,
        end: &StreamPosition<L>,
    ) -> ConstructParserResult<L, Key<L>> {
        if self.list.keys_as_plain_characters {
            let offending = key_nodes
                .iter()
                .filter_map(|id| cx.staged_nodes().get(*id))
                .find(|view| !matches!(view.kind(), NodeKind::Chars { .. }))
                .map(|view| view.span().clone());
            if let Some(span) = offending {
                cx.recover(KeyNotPlainCharacters::new(), span)?;
            }
        }
        let text = key_text(cx, &key_nodes);
        let span = wrapper_span(cx, &key_nodes, begin, end)?;
        let group = stage_wrapper(cx, key_nodes, begin, end)?;
        Ok(Key { group, span, text })
    }

    /// Runs the argument parser of the key's value right after the key-value separator, as
    /// [`parse_declared_arguments`](super::parse_declared_arguments) runs an argument
    /// parser, and stages the value node. `noise` stands between the key and `separator`,
    /// which is not consumed yet. Both belong to the region of the argument, before the nodes
    /// that the value parser returns.
    ///
    /// Where the language does not obey span tiling, the span of the node begins at the
    /// separator, because the position before `noise` is not known here.
    ///
    /// The arguments owner stays the callable whose argument the list is: the value specs
    /// belong to it ([§dd-dr:standalone-arguments]).
    fn parse_value(
        &mut self,
        cx: &mut ParseContext<'_, '_, L>,
        key: &Key<L>,
        noise: Vec<BuildId>,
        separator: KeyValueSeparator<L>,
    ) -> ConstructParserResult<L, BuildId> {
        let begin = cx.tokens.position_here();
        let mut children = noise;
        children.push(stage_separator(cx, separator.separator, separator.span)?);
        cx.tokens.move_to_position(&separator.after);

        let value_spec = key
            .text
            .as_deref()
            .and_then(|text| self.list.keys.get(text))
            .unwrap_or(&self.list.unknown_key_value);
        let value_spec = Arc::clone(value_spec);
        let value_state = argument_state(cx, &value_spec)?;
        // The default value parser needs more than its own state: that of the list, to tell
        // which specials hide a separator for the list and which for this value alone, and
        // the base of its nested groups.
        let parser: &dyn Any = &*value_spec.parser;
        let default_parser = parser.downcast_ref::<KeyValsValueArgumentParser<L>>();
        let nested_groups = self.nested_group_base.as_ref().map(|base| (base, &*value_spec));
        let list_state = Arc::clone(&cx.state);
        let frame = Frame {
            title: FrameTitle::Quoted { label: "value of key", name: key.span.clone() },
            span: cx.here(),
        };
        let parsed = cx.with_frame(frame, |cx| {
            cx.with_parsing_state(value_state, |cx| match default_parser {
                Some(parser) => {
                    parser.parse_value(cx, Some(&list_state), nested_groups).map(Some)
                }
                None => value_spec.parser.parse_argument(cx, &value_spec),
            })
        })?;

        let offset = children.len() as u32;
        let (content, ext) = match parsed {
            Some(region) => {
                children.extend(region.nodes);
                let content = match region.content {
                    // Saturated, a range beyond the region stays beyond it, and the tree
                    // builder reports it.
                    ContentNodes::InRegion(range) => ContentNodes::InRegion(
                        range.start.saturating_add(offset)..range.end.saturating_add(offset),
                    ),
                    content => content,
                };
                (content, region.ext)
            }
            // An absent argument has no region, and the separator must be in one: the
            // argument is recorded as provided, without content.
            None => (ContentNodes::InRegion(offset..offset), Default::default()),
        };
        let region = ChildRegion::new(0..children.len() as u32, content);
        let argument = ParsedArgument::provided(Arc::clone(&value_spec), region, ext);
        let Some(form) = &self.list.standalone_arguments_form else {
            unreachable!("a list with a key-value separator and no form does not run")
        };
        let kind = NodeKind::callable(CallableData {
            callable_type: form.callable_type,
            name: "".into(),
            spec: self.standalone_spec(cx, &value_spec),
            arguments: ParsedArguments::from(vec![argument]),
            slots: ParsedSlots::empty(),
            invocation_syntax: form.invocation_syntax.clone(),
        });
        let span = wrapper_span(cx, &children, &begin, &cx.tokens.position_here())?;
        cx.stage_node(kind, span.clone(), Arc::clone(&cx.state), children)
            .map_err(|error| cx.staging_error(error, span))
    }

    /// The spec of a value node, shared by the entries of this list that use the same value
    /// spec.
    fn standalone_spec(
        &mut self,
        cx: &ParseContext<'_, '_, L>,
        value_spec: &Arc<ArgumentSpec<L>>,
    ) -> Arc<dyn CallableSpec<L>> {
        let known = self.standalone_specs.iter().find(|(known, _)| Arc::ptr_eq(known, value_spec));
        if let Some((_, spec)) = known {
            return Arc::clone(spec);
        }
        let spec: Arc<dyn CallableSpec<L>> = Arc::new(StandaloneArgumentsSpec::new(
            cx.arguments_owner(),
            [Arc::clone(value_spec)],
        ));
        self.standalone_specs.push((Arc::clone(value_spec), Arc::clone(&spec)));
        spec
    }

    /// Checks that the entry ends after its value. The whitespace and comments read on the
    /// way are appended to `noise`.
    ///
    /// `Ok(Ok(()))` if a separator, the end of the list or the end of the input follows; the
    /// reader then stands at the start of that token. `Ok(Err(span))` if something else
    /// follows, at `span`; the reader then stands before it, its pre-space included. If this
    /// is a specials token that hides the entry separator, the warning about it is recorded
    /// here, before the caller reports the error.
    fn scan_after_value(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        noise: &mut Vec<BuildId>,
    ) -> ConstructParserResult<L, Result<(), SourceSpan<L::SourceOrigin>>> {
        let trim = self.list.syntax.trim_value_whitespace;
        let next = if trim {
            let scanned = scan_trimmed_noise(cx)?;
            noise.extend(scanned.nodes);
            scanned.next
        } else {
            let state = Arc::clone(&cx.state);
            cx.probe_token(&state)?
        };
        // A token that cannot be read is content; the content loop diagnoses it.
        let Some(next) = next else { return Ok(Err(cx.here())) };
        let ends_entry = match cx.tokens.token_kind(&next) {
            TokenKind::Char(c) => c == self.list.syntax.entry_separator,
            TokenKind::GroupClose { .. } | TokenKind::EndOfStream => true,
            _ => false,
        };
        if !ends_entry {
            // Only the entry separator is expected here.
            let hidden =
                HiddenSeparator::at(&next, &*cx.tokens, self.list.syntax.entry_separator);
            let state = Arc::clone(&cx.state);
            warn_hidden_separators(cx, &state, hidden);
            return Ok(Err(cx.tokens.source_span_of(&next)));
        }
        if !trim {
            let pre_space = cx.tokens.source_span_between(
                &next,
                TokenEdge::StartBeforePreSpace,
                TokenEdge::Start,
            );
            if !pre_space.is_empty() {
                return Ok(Err(pre_space));
            }
        }
        stage_pre_space(cx, noise, &next)?;
        cx.tokens.move_to(&next, TokenEdge::Start);
        Ok(Ok(()))
    }

    /// Reads the rest of a stretch after its value: the nodes up to the next entry separator
    /// or the end of the list, and which of the two it is. There are nodes only in the
    /// recovery after [`UnexpectedContentAfterValue`].
    ///
    /// A key-value separator is content here. Specials that hide a separator get no warning
    /// in this run: the content is already reported, and
    /// [`scan_after_value`](Self::scan_after_value) has looked at the first token.
    fn read_to_entry_separator(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
    ) -> ConstructParserResult<L, (Vec<BuildId>, StretchEnd<L>)> {
        let entry_separator = self.list.syntax.entry_separator;
        // The position past the separator that ended the run.
        let found = RefCell::new(None);
        let stop = |token: &Token<L>, reader: &dyn TokenReader<'_, L>| {
            let is_separator =
                matches!(reader.token_kind(token), TokenKind::Char(c) if c == entry_separator);
            if is_separator {
                found.replace(Some(reader.position_at(token, TokenEdge::EndPastPostSpace)));
            }
            Ok(is_separator)
        };
        let state = Arc::clone(&cx.state);
        let stop = StopSpec::at_token(TokenStopKind::Predicate(&stop), false);
        let outcome = run_nodes(cx, state, stop, self.child_states())?;
        let end = self.stretch_end(cx, outcome.stop, &outcome.state, found.into_inner())?;
        Ok((outcome.nodes, end))
    }
}

/// A staged key.
struct Key<L: Lang> {
    group: BuildId,
    span: SourceSpan<L::SourceOrigin>,
    /// `None` if the key contains a callable.
    text: Option<String>,
}

// --- the default value parser -------------------------------------------------------------

/// The default parser for a value of a key-value list.
///
/// A [`KeyValsArgumentParser`] creates this parser from its [`KeyValsSyntax`], and uses it
/// for every key without a spec of its own.
/// [`KeyValsArgumentParser::value_parser`] returns it, to build an [`ArgumentSpec`] with
/// another parsing state for the value of a key. There is no other way to create one.
///
/// # What a value is
///
/// - **A group**, if one of the delimiters in [`KeyValsSyntax::value_group`] opens at the
///   value: `title={a, b}`. The content of the value is the children of the group.
///   Whatever follows the closing delimiter is not part of the value.
/// - **Everything up to the next entry separator** or to the end of the list, otherwise:
///   `width=5cm`. The same delimiters protect a separator inside such a value, so
///   `label=a{b,c}d` is one value.
///
/// Whitespace and comments around the value are not part of its content if
/// [`KeyValsSyntax::trim_value_whitespace`] is set. They are nodes of the argument's region,
/// next to the content. If it is not set, they are content, and the opening delimiter of a
/// group must follow the key-value separator immediately.
///
/// Groups in the value, the one that protects it included, inherit the parsing state of the
/// value, unless the list reads its nested groups without its content state delta
/// ([`KeyValsArgumentParser::without_content_state_delta_in_nested_groups`]).
///
/// The value is never absent. A value with nothing in it (`title=`) is provided, with empty
/// content.
pub struct KeyValsValueArgumentParser<L: Lang> {
    entry_separator: char,
    trim_whitespace: bool,
    value_group: KeyValsValueGroup<L>,
}

impl<L: LangHasGroups> KeyValsValueArgumentParser<L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    /// Reads a value under `cx.state`. `list_state` is the interior state of the list that
    /// the value belongs to, which decides whether specials that hide a separator are worth
    /// a warning ([`SeparatorReadAsSpecials`]); `None` records no such warning.
    /// `nested_groups` is what the list reads its nested groups under, with the spec of the
    /// value ([`group_base`](Self::group_base)); `None` lets the groups in the value inherit
    /// the state of the value.
    fn parse_value(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        list_state: Option<&Arc<ParsingState<L>>>,
        nested_groups: Option<(&Arc<ParsingState<L>>, &ArgumentSpec<L>)>,
    ) -> ConstructParserResult<L, ParsedArgumentNodes<L>> {
        let state = self.value_state(cx)?;
        cx.with_parsing_state(state, |cx| {
            let mut noise = if self.trim_whitespace {
                scan_trimmed_noise(cx)?
            } else {
                peek_adjacent_argument(cx)?
            };
            let open = noise.next.as_ref().and_then(|next| match cx.tokens.token_kind(next) {
                TokenKind::GroupOpen { rule, .. }
                    if self.value_group.contains(rule, &cx.state) =>
                {
                    Some((next.clone(), Arc::clone(rule)))
                }
                _ => None,
            });
            match open {
                Some((open, rule)) => {
                    stage_pre_space(cx, &mut noise.nodes, &open)?;
                    self.parse_group_value(cx, noise.nodes, &open, rule, nested_groups)
                }
                None => self.parse_plain_value(cx, noise.nodes, list_state, nested_groups),
            }
        })
    }

    /// The state a value is read under: `cx.state`, with those of the parser's own rules
    /// added that it does not recognize.
    ///
    /// A pair that the state already reads is left alone rather than shadowed by a temporary
    /// rule: only a descent into a group of the state's *own* rules ends the scope of the
    /// temporary rules in force, and with it the closing delimiter of the list
    /// (`title=\textbf{a]b}`). An argument of a callable therefore protects that delimiter
    /// only where the state declares the pair: with a pair that is added here, the argument
    /// opens under all the temporary rules in force.
    fn value_state(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
    ) -> ConstructParserResult<L, Arc<ParsingState<L>>> {
        let KeyValsValueGroup::Rules(rules) = &self.value_group else {
            return Ok(Arc::clone(&cx.state));
        };
        let missing: Vec<Arc<GroupRule<L>>> = rules
            .iter()
            .filter(|rule| !reads_group_rule(&cx.state, rule))
            .map(Arc::clone)
            .collect();
        if missing.is_empty() {
            return Ok(Arc::clone(&cx.state));
        }
        // Setting the temporary rules replaces the list, so the ones in force are repeated.
        // Under a state that reads no delimiter at all, none is in force: groups are turned
        // on for the parser's own pairs alone.
        let delta = if cx.state.rules().groups_enabled() {
            let mut temporary = cx.state.rules().temporary_group_rules().to_vec();
            temporary.extend(missing);
            temporary_rules_delta(temporary)
        } else {
            ParsingStateDelta::new().rules(TokenRulesOverrides {
                groups: GroupOverrides {
                    enabled: Some(true),
                    rules: Some(Vec::new()),
                    temporary: Some(missing),
                    ..GroupOverrides::default()
                },
                ..TokenRulesOverrides::default()
            })
        };
        cx.derive_state(&delta)
    }

    /// The base state of the groups in the value of `spec` where they are read without the
    /// content state delta of the list: derived from `base` in the way the state of the
    /// value itself is derived from that of the content.
    ///
    /// Called only for a value with a group in it, because a derivation is observed by the
    /// driver and can fail.
    fn group_base(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        (base, spec): (&Arc<ParsingState<L>>, &ArgumentSpec<L>),
    ) -> ConstructParserResult<L, Arc<ParsingState<L>>> {
        cx.with_parsing_state(Arc::clone(base), |cx| {
            let state = argument_state(cx, spec)?;
            cx.with_parsing_state(state, |cx| self.value_state(cx))
        })
    }

    /// A value that is one group, opened by the unconsumed token `open`.
    fn parse_group_value(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        mut nodes: Vec<BuildId>,
        open: &Token<L>,
        rule: Arc<GroupRule<L>>,
        nested_groups: Option<(&Arc<ParsingState<L>>, &ArgumentSpec<L>)>,
    ) -> ConstructParserResult<L, ParsedArgumentNodes<L>> {
        cx.tokens.move_to(open, TokenEdge::EndPastPostSpace);
        let base = match nested_groups {
            Some(nested_groups) => self.group_base(cx, nested_groups)?,
            None => Arc::clone(&cx.state),
        };
        let base = match self.protected_contents_delta(&base, &rule) {
            Some(delta) => cx.with_parsing_state(base, |cx| cx.derive_state(&delta))?,
            None => base,
        };
        let (group, _delta) =
            cx.parse_group(base, open, rule, ChildStateSpec::inherit(), None)?;
        let child_count = staged_child_count(cx, group);
        nodes.push(group);
        Ok(ParsedArgumentNodes::new(
            nodes,
            ContentNodes::InChildrenOf(group, 0..child_count),
            Default::default(),
        ))
    }

    /// A value without delimiters, up to the next entry separator or the end of the list.
    fn parse_plain_value(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        mut nodes: Vec<BuildId>,
        list_state: Option<&Arc<ParsingState<L>>>,
        nested_groups: Option<(&Arc<ParsingState<L>>, &ArgumentSpec<L>)>,
    ) -> ConstructParserResult<L, ParsedArgumentNodes<L>> {
        let hidden_separators = RefCell::new(Vec::new());
        let stop = |token: &Token<L>, reader: &dyn TokenReader<'_, L>| {
            hidden_separators
                .borrow_mut()
                .extend(HiddenSeparator::at(token, reader, self.entry_separator));
            Ok(matches!(
                reader.token_kind(token),
                TokenKind::Char(c) if c == self.entry_separator
            ))
        };
        let mut state = Arc::clone(&cx.state);
        let mut group_base = None;
        if let Some(nested_groups) = nested_groups {
            // The base of the groups is derived where the first one opens. The callback below
            // cannot do it, so the run is interrupted there.
            let at_group = Cell::new(false);
            let stop = |token: &Token<L>, reader: &dyn TokenReader<'_, L>| {
                at_group.set(matches!(reader.token_kind(token), TokenKind::GroupOpen { .. }));
                Ok(at_group.get() || stop(token, reader)?)
            };
            let stop = StopSpec::at_token(TokenStopKind::Predicate(&stop), false);
            let outcome = run_nodes(cx, state, stop, ChildStateSpec::inherit())?;
            nodes.extend(outcome.nodes);
            state = outcome.state;
            if at_group.get() {
                group_base = Some(self.group_base(cx, nested_groups)?);
            }
        }
        // A group of the parser's own rules protects its contents from the list's
        // delimiters, as the group of a delimited value does.
        let group_state = |state: &Arc<ParsingState<L>>,
                           token: &Token<L>,
                           reader: &dyn TokenReader<'_, L>| {
            let state = group_base.as_ref().unwrap_or(state);
            let TokenKind::GroupOpen { rule, .. } = reader.token_kind(token) else {
                return Ok(Arc::clone(state));
            };
            match self.protected_contents_delta(state, rule) {
                Some(delta) => state.derived(&delta).map(Arc::new).map_err(|error| {
                    ParseError::new(
                        HookFailed::new(format!("{error}"), None).with_cause(error),
                        reader.source_span_of(token),
                    )
                }),
                None => Ok(Arc::clone(state)),
            }
        };
        let child_states = ChildStateSpec {
            group: GroupChildState::Compute(&group_state),
            invocation: InvocationChildState::Inherit,
        };
        // Without a group, the run above has read the whole value.
        if nested_groups.is_none() || group_base.is_some() {
            let stop = StopSpec::at_token(TokenStopKind::Predicate(&stop), false);
            nodes.extend(run_nodes(cx, state, stop, child_states)?.nodes);
        }
        if let Some(list_state) = list_state {
            warn_hidden_separators(cx, list_state, hidden_separators.into_inner());
        }

        let run = if self.trim_whitespace {
            trim_run(cx, nodes)?
        } else {
            TrimmedRun { leading: Vec::new(), core: nodes, trailing: Vec::new() }
        };
        let start = run.leading.len() as u32;
        let end = start + run.core.len() as u32;
        let mut nodes = run.leading;
        nodes.extend(run.core);
        nodes.extend(run.trailing);
        Ok(ParsedArgumentNodes::new(
            nodes,
            ContentNodes::InRegion(start..end),
            Default::default(),
        ))
    }

    /// The delta to apply to `state` before the descent into a group of `rule`, if this is
    /// a temporary rule of the parser's own: its contents keep this pair alone, as those of
    /// the rule-form argument parsers do (`probe_minted_group`). Entering a group of a
    /// temporary rule would otherwise keep all the temporary rules in force, the list's own
    /// delimiters among them, and `{a]b}` would not protect the `]`.
    ///
    /// The rule is compared by value: the state that read the group and `state` can hold two
    /// equal rules, one of the language and one of the parser's own. The descent goes by
    /// identity, so the delta installs `rule` itself.
    ///
    /// `None` for any other group, whose descent needs no help.
    fn protected_contents_delta(
        &self,
        state: &ParsingState<L>,
        rule: &Arc<GroupRule<L>>,
    ) -> Option<ParsingStateDelta<L>> {
        let is_own = matches!(
            &self.value_group,
            KeyValsValueGroup::Rules(rules) if rules.iter().any(|own| own == rule)
        );
        let temporaries = state.rules().temporary_group_rules();
        let is_temporary = temporaries.iter().any(|temporary| temporary == rule);
        let is_alone = matches!(temporaries, [only] if Arc::ptr_eq(only, rule));
        (is_own && is_temporary && !is_alone)
            .then(|| temporary_rules_delta(vec![Arc::clone(rule)]))
    }
}

impl<L: LangHasGroups> ArgumentParser<L> for KeyValsValueArgumentParser<L>
where
    ArgumentExt<L>: Default,
    L::InvocationSyntax: FromInvocation<L>,
{
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, L>,
        _spec: &ArgumentSpec<L>,
    ) -> ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
        self.parse_value(cx, None, None).map(Some)
    }

    /// An empty value is a value.
    fn can_match_empty(&self) -> bool {
        true
    }
}

/// The state that the argument of `spec` is read under: `cx.state` with the delta of the spec.
fn argument_state<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    spec: &ArgumentSpec<L>,
) -> ConstructParserResult<L, Arc<ParsingState<L>>> {
    match &spec.parsing_state_delta {
        Some(delta) => cx.derive_state(delta),
        None => Ok(Arc::clone(&cx.state)),
    }
}

/// Whether `state` reads the delimiters of `rule` as this very pair.
fn reads_group_rule<L: Lang>(state: &ParsingState<L>, rule: &GroupRule<L>) -> bool {
    state
        .prefix_table()
        .and_then(|table| table.match_at(&rule.open))
        .and_then(|entry| entry.open())
        .is_some_and(|open| **open == *rule)
}

/// The delta that replaces the temporary group rules in force with `rules`.
fn temporary_rules_delta<L: LangHasGroups>(rules: Vec<Arc<GroupRule<L>>>) -> ParsingStateDelta<L> {
    ParsingStateDelta::new().rules(TokenRulesOverrides {
        groups: GroupOverrides { temporary: Some(rules), ..GroupOverrides::default() },
        ..TokenRulesOverrides::default()
    })
}

/// The group whose children are the content of the argument that is the staged `group`: its
/// lone child group of class `unwrap_lone_group`, or `group` itself. This is the rule of
/// `OptionalGroupArgumentParser`. Answers `group` for an unknown id, as
/// [`staged_child_count`] answers zero.
fn content_parent<L: Lang>(
    cx: &ParseContext<'_, '_, L>,
    group: BuildId,
    unwrap_lone_group: Option<L::GroupTypeId>,
) -> BuildId {
    let staged = cx.staged_nodes();
    let children = staged.get(group).map(|view| view.children()).unwrap_or(&[]);
    let (Some(protective), [only]) = (unwrap_lone_group, children) else { return group };
    match staged.get(*only).map(|inner| inner.kind()) {
        Some(NodeKind::Group(data)) if data.group_type == Some(protective) => *only,
        _ => group,
    }
}

// --- specials that hide a separator ---------------------------------------------------------

/// A specials token that begins with a separator of the list ([`SeparatorReadAsSpecials`]).
struct HiddenSeparator<L: Lang> {
    separator: char,
    specials: String,
    span: SourceSpan<L::SourceOrigin>,
}

impl<L: Lang> HiddenSeparator<L> {
    fn at(
        token: &Token<L>,
        reader: &dyn TokenReader<'_, L>,
        separator: char,
    ) -> Option<HiddenSeparator<L>> {
        match reader.token_kind(token) {
            TokenKind::Specials { name, .. } if name.starts_with(separator) => {
                Some(HiddenSeparator {
                    separator,
                    specials: name.into(),
                    span: reader.source_span_of(token),
                })
            }
            _ => None,
        }
    }
}

/// Records the [`SeparatorReadAsSpecials`] warnings of one content run, or of the token
/// after a value. `list_state` is the interior state of the list: a separator that only
/// another state reads as specials is the decision of whoever set up that state.
// Pushed rather than reported through `recover`: a warning never aborts a parse (the
// `DescentLimitApproaching` path of `parse_construct`).
fn warn_hidden_separators<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    list_state: &ParsingState<L>,
    hidden_separators: impl IntoIterator<Item = HiddenSeparator<L>>,
) {
    for HiddenSeparator { separator, specials, span } in hidden_separators {
        if !list_state.trigger_chars().is_some_and(|chars| chars.may_start(separator)) {
            continue;
        }
        let frames = cx.session.snapshot_frames();
        cx.session.diagnostics.push(Diagnostic::from_parts(
            Severity::Warning,
            Box::new(SeparatorReadAsSpecials::new(separator, specials)),
            span,
            frames,
        ));
    }
}

// --- helpers over runs of nodes ---------------------------------------------------------------

/// Runs the content loop, and checks what the driver's nodes parser returns besides the
/// outcome, as `GroupParser` does ([§dd-dr:panic-policy]).
fn run_nodes<'a, 'p, L: Lang>(
    cx: &mut ParseContext<'a, '_, L>,
    state: Arc<ParsingState<L>>,
    stop: StopSpec<'p, L>,
    child_states: ChildStateSpec<'p, L>,
) -> ConstructParserResult<L, NodesOutcome<L>>
where
    'a: 'p,
    L::InvocationSyntax: FromInvocation<L>,
{
    let (outcome, delta) = cx.parse_nodes(state, stop, child_states)?;
    if delta.is_some() {
        return Err(cx.implementation_error_with_kind(
            ImplementationErrorKind::UnexpectedStateDelta,
            "Invalid state delta returned by the nodes parser from \
             ‘ParseDriver::make_nodes_parser’: a nodes parser must return no \
             state delta",
            cx.here(),
        ));
    }
    if matches!(outcome.stop, StopCause::NodeCondition) {
        return Err(invalid_stop_cause(cx, "NodeCondition"));
    }
    Ok(outcome)
}

fn invalid_stop_cause<L: Lang>(
    cx: &ParseContext<'_, '_, L>,
    cause: &str,
) -> ParseError<L::SourceOrigin> {
    cx.implementation_error_with_kind(
        ImplementationErrorKind::InvalidStopCause,
        format!(
            "Invalid stop cause ‘{cause}’ returned by the nodes parser from \
             ‘ParseDriver::make_nodes_parser’: a nodes parser may stop at a condition only \
             if its stop specification sets one that matches, and must then return the \
             position past the matched token"
        ),
        cx.here(),
    )
}

/// [`scan_argument_noise`], extended to whitespace that `cx.state` reads as characters:
/// trimming is about [`char::is_whitespace`], not about the whitespace rules in force (a
/// raw-text state has none). A paragraph break is noise where the driver records it as
/// whitespace characters, as it is for [`is_noise`]; where the driver makes a callable of
/// it, the scan stops there.
fn scan_trimmed_noise<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
) -> ConstructParserResult<L, ArgumentNoise<L>> {
    let mut noise = scan_argument_noise(cx)?;
    let state = Arc::clone(&cx.state);
    loop {
        let begin = cx.tokens.position_here();
        let mut text = Some(String::new());
        while let Some(next) = noise.next.take() {
            match cx.tokens.token_kind(&next) {
                TokenKind::Char(c) if c.is_whitespace() => {
                    push_token_text(&mut text, cx, &next, c.encode_utf8(&mut [0; 4]));
                    cx.tokens.move_to(&next, TokenEdge::EndPastPostSpace);
                    noise.next = cx.probe_token(&state)?;
                }
                _ => {
                    noise.next = Some(next);
                    break;
                }
            }
        }
        let text = text.unwrap_or_default();
        if !text.is_empty() {
            let span = cx.source_span_within(&begin, &cx.tokens.position_here())?;
            let content = match L::OBEYS_SPAN_TILING {
                true => TextContent::Spanned(span.span()),
                false => TextContent::Owned(text.into()),
            };
            noise.nodes.push(stage(cx, NodeKind::chars(content), span)?);
        } else {
            let Some(next) = noise.next.clone() else { return Ok(noise) };
            if !matches!(cx.tokens.token_kind(&next), TokenKind::ParagraphBreak) {
                return Ok(noise);
            }
            // The node that the content loop would stage (`NodesParser`).
            let span = cx.tokens.source_span_of(&next);
            let kind = cx.driver.make_paragraph_break_node(&cx.state, &span);
            if !is_noise_kind(&kind, &span) {
                return Ok(noise);
            }
            stage_pre_space(cx, &mut noise.nodes, &next)?;
            noise.nodes.push(stage(cx, kind, span)?);
            cx.tokens.move_to(&next, TokenEdge::EndPastPostSpace);
        }
        let more = scan_argument_noise(cx)?;
        noise.nodes.extend(more.nodes);
        noise.next = more.next;
    }
}

/// A run of sibling nodes with the whitespace and comments at its ends split off.
struct TrimmedRun {
    leading: Vec<BuildId>,
    core: Vec<BuildId>,
    trailing: Vec<BuildId>,
}

/// Splits the noise off both ends of a run: the noise nodes there, and the whitespace at
/// the edges of the characters nodes that remain outermost. A run of noise alone is all
/// `leading`.
fn trim_run<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    mut nodes: Vec<BuildId>,
) -> ConstructParserResult<L, TrimmedRun> {
    let start = nodes.iter().position(|id| !is_noise(cx, *id)).unwrap_or(nodes.len());
    let mut core = nodes.split_off(start);
    let mut leading = nodes;
    let end = core.iter().rposition(|id| !is_noise(cx, *id)).map_or(0, |last| last + 1);
    let mut trailing = core.split_off(end);

    if let Some(first) = core.first_mut() {
        let leading_whitespace = |text: &str| text.len() - text.trim_start().len();
        if let Some((space, rest)) = cut_chars(cx, *first, leading_whitespace)? {
            leading.push(space);
            *first = rest;
        }
    }
    if let Some(last) = core.last_mut() {
        if let Some((rest, space)) = cut_chars(cx, *last, |text| text.trim_end().len())? {
            *last = rest;
            trailing.insert(0, space);
        }
    }
    Ok(TrimmedRun { leading, core, trailing })
}

/// Whether a staged node is trimmable: a comment, or characters that are all whitespace.
fn is_noise<L: Lang>(cx: &ParseContext<'_, '_, L>, id: BuildId) -> bool {
    cx.staged_nodes().get(id).is_some_and(|view| is_noise_kind(view.kind(), view.span()))
}

/// The rule of [`is_noise`], for a kind that may not be staged yet. A driver hook can answer
/// a span that does not fit the source. Such characters count as noise, so that the caller
/// stages them and the tree builder reports the span ([§dd-dr:panic-policy]).
fn is_noise_kind<L: Lang>(kind: &NodeKind<L>, span: &SourceSpan<L::SourceOrigin>) -> bool {
    let is_whitespace = |text: &str| text.chars().all(char::is_whitespace);
    match kind {
        NodeKind::Comment { .. } => true,
        NodeKind::Chars { content: TextContent::Spanned(content) } => {
            content.get(span.source().content()).is_none_or(is_whitespace)
        }
        NodeKind::Chars { content: TextContent::Owned(text) } => is_whitespace(text),
        _ => false,
    }
}

/// Cuts a staged characters node in two at the byte offset that `offset` answers for its
/// text, and stages the two pieces under the state the node was read under. The node itself
/// is never claimed, and the tree builder drops it.
///
/// `None` if the node does not hold characters, if one of the pieces would be empty, or if
/// the node cannot be cut.
///
/// A piece of span-backed content gets its exact span. A piece of owned content gets the
/// whole span of the node, since owned text has no byte mapping into the source (the rule
/// of `extract` for its pieces). Two siblings with one span would break the law of a
/// language that obeys span tiling, so owned content is not cut there: it is text that a
/// construct parser generated, and it stays whole.
fn cut_chars<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    id: BuildId,
    offset: impl Fn(&str) -> usize,
) -> ConstructParserResult<L, Option<(BuildId, BuildId)>> {
    let staged = cx.staged_nodes();
    let Some(view) = staged.get(id) else { return Ok(None) };
    let NodeKind::Chars { content } = view.kind() else { return Ok(None) };
    let node_span = view.span();
    let text = content.resolve(node_span.source());
    let at = offset(text);
    let Some((before, after)) = text.split_at_checked(at) else { return Ok(None) };
    if before.is_empty() || after.is_empty() {
        return Ok(None);
    }
    let pieces = match content {
        TextContent::Spanned(span) => {
            let piece = |start: usize, end: usize| {
                let span = SourceSpan::new(node_span.source(), start..end);
                (TextContent::Spanned(span.span()), span)
            };
            let cut = span.start() + at;
            [piece(span.start(), cut), piece(cut, span.end())]
        }
        TextContent::Owned(_) if L::OBEYS_SPAN_TILING => return Ok(None),
        TextContent::Owned(_) => {
            [before, after].map(|text| (TextContent::Owned(text.into()), node_span.clone()))
        }
    };
    let state = Arc::clone(view.parsing_state());
    let [before, after] = pieces.map(|(content, span)| {
        cx.stage_node(NodeKind::chars(content), span.clone(), Arc::clone(&state), Vec::new())
            .map_err(|error| cx.staging_error(error, span))
    });
    Ok(Some((before?, after?)))
}

/// The text of a key: its nodes flattened as
/// [`content_as_chars`](crate::extract::content_as_chars) flattens them. `None` if the key
/// contains a callable, which has no text.
fn key_text<L: Lang>(cx: &ParseContext<'_, '_, L>, nodes: &[BuildId]) -> Option<String> {
    fn push<L: Lang>(
        cx: &ParseContext<'_, '_, L>,
        view: StagedNodeView<'_, L>,
        text: &mut String,
    ) -> Option<()> {
        match view.kind() {
            NodeKind::Chars { content } => {
                text.push_str(content.resolve(view.span().source()));
                Some(())
            }
            NodeKind::Comment { .. } => Some(()),
            NodeKind::Group(_) | NodeKind::List => push_all(cx, view.children(), text),
            NodeKind::Callable(_) => None,
        }
    }
    fn push_all<L: Lang>(
        cx: &ParseContext<'_, '_, L>,
        nodes: &[BuildId],
        text: &mut String,
    ) -> Option<()> {
        nodes
            .iter()
            .filter_map(|id| cx.staged_nodes().get(*id))
            .try_for_each(|view| push(cx, view, text))
    }
    let mut text = String::new();
    push_all(cx, nodes, &mut text)?;
    Some(text)
}

/// Stages the characters node of the separator token at `span`.
fn stage_separator<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    separator: char,
    span: SourceSpan<L::SourceOrigin>,
) -> ConstructParserResult<L, BuildId> {
    stage(cx, NodeKind::chars(separator_content::<L>(separator, &span, &span)), span)
}

/// The text of the separator token at `span`, as data of a node that spans `node_span`.
fn separator_content<L: Lang>(
    separator: char,
    span: &SourceSpan<L::SourceOrigin>,
    node_span: &SourceSpan<L::SourceOrigin>,
) -> TextContent {
    // Only span tiling makes a token's span spell its character; see `push_token_text`.
    match L::OBEYS_SPAN_TILING {
        true => node_text_content(span, node_span),
        false => TextContent::Owned(String::from(separator).into()),
    }
}

/// Stages a key, or an entry that no separator ends: a group without a class and with empty
/// delimiters over `children`. `begin` and `end` delimit where the children were read
/// ([`wrapper_span`]).
fn stage_wrapper<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    children: Vec<BuildId>,
    begin: &StreamPosition<L>,
    end: &StreamPosition<L>,
) -> ConstructParserResult<L, BuildId> {
    let span = wrapper_span(cx, &children, begin, end)?;
    stage_classless_group(cx, TextContent::empty(), span, children)
}

/// Stages a group without a class and with an empty opening delimiter.
fn stage_classless_group<L: Lang>(
    cx: &mut ParseContext<'_, '_, L>,
    close: TextContent,
    span: SourceSpan<L::SourceOrigin>,
    children: Vec<BuildId>,
) -> ConstructParserResult<L, BuildId> {
    let data = GroupData::untyped(TextContent::empty(), close);
    cx.stage_node(NodeKind::group(data), span.clone(), Arc::clone(&cx.state), children)
        .map_err(|error| cx.staging_error(error, span))
}

/// The span of a node without delimiters over `children`, which were read between `begin`
/// and `end`.
///
/// Where the language obeys span tiling, it is the stretch from the first child to the
/// last: noise trimmed off the children lies between the two positions but not in the node.
/// Otherwise the spans of the children have no known relation, and the span is what the
/// reader describes for the two positions. Children that do not lie in order in one source
/// take the same way; the tree builder reports them.
fn wrapper_span<L: Lang>(
    cx: &ParseContext<'_, '_, L>,
    children: &[BuildId],
    begin: &StreamPosition<L>,
    end: &StreamPosition<L>,
) -> ConstructParserResult<L, SourceSpan<L::SourceOrigin>> {
    if L::OBEYS_SPAN_TILING {
        let staged = cx.staged_nodes();
        let first = children.first().and_then(|id| staged.get(*id)).map(|view| view.span());
        let last = children.last().and_then(|id| staged.get(*id)).map(|view| view.span());
        if let (Some(first), Some(last)) = (first, last) {
            if first.same_source(last) && first.start() <= last.end() {
                return Ok(SourceSpan::new(first.source(), first.start()..last.end()));
            }
        }
    }
    cx.source_span_within(begin, end)
}

// --- trait impls of the configuration types -------------------------------------------------

// Manual impls: derives would demand `L:` bounds although only associated types (already
// bounded in `Lang`) and `Arc`s are stored.

impl<L: Lang> KeyValsValueGroup<L> {
    /// Whether a group opened by `rule` under `state` delimits a value. An equal rule of the
    /// state itself counts as one of the parser's own
    /// ([`KeyValsValueArgumentParser::value_state`]). In the class form, only the state's own
    /// rules count: the delimiters that the list minted are temporary rules, and they may
    /// have the same class.
    fn contains(&self, rule: &GroupRule<L>, state: &ParsingState<L>) -> bool {
        match self {
            KeyValsValueGroup::Class(group_type) => {
                rule.group_type == *group_type
                    && state.rules().group_rules().iter().any(|declared| **declared == *rule)
            }
            KeyValsValueGroup::Rules(rules) => rules.iter().any(|own| **own == *rule),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, KeyValsValueGroup::Rules(rules) if rules.is_empty())
    }
}

impl<L: Lang> Clone for KeyValsValueGroup<L> {
    fn clone(&self) -> Self {
        match self {
            KeyValsValueGroup::Class(group_type) => KeyValsValueGroup::Class(*group_type),
            KeyValsValueGroup::Rules(rules) => KeyValsValueGroup::Rules(rules.clone()),
        }
    }
}

impl<L: Lang> fmt::Debug for KeyValsValueGroup<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyValsValueGroup::Class(group_type) => {
                f.debug_tuple("Class").field(group_type).finish()
            }
            KeyValsValueGroup::Rules(rules) => f.debug_tuple("Rules").field(rules).finish(),
        }
    }
}

impl<L: Lang> Clone for KeyValsSyntax<L> {
    fn clone(&self) -> Self {
        KeyValsSyntax {
            entry_separator: self.entry_separator,
            key_value_separator: self.key_value_separator,
            trim_key_whitespace: self.trim_key_whitespace,
            trim_value_whitespace: self.trim_value_whitespace,
            value_group: self.value_group.clone(),
        }
    }
}

impl<L: Lang> fmt::Debug for KeyValsSyntax<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyValsSyntax")
            .field("entry_separator", &self.entry_separator)
            .field("key_value_separator", &self.key_value_separator)
            .field("trim_key_whitespace", &self.trim_key_whitespace)
            .field("trim_value_whitespace", &self.trim_value_whitespace)
            .field("value_group", &self.value_group)
            .finish()
    }
}

impl<L: Lang> Clone for StandaloneArgumentsForm<L> {
    fn clone(&self) -> Self {
        StandaloneArgumentsForm {
            callable_type: self.callable_type,
            invocation_syntax: self.invocation_syntax.clone(),
        }
    }
}

impl<L: Lang> fmt::Debug for StandaloneArgumentsForm<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StandaloneArgumentsForm")
            .field("callable_type", &self.callable_type)
            .field("invocation_syntax", &self.invocation_syntax)
            .finish()
    }
}

impl<L: Lang> fmt::Debug for PlainForm<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlainForm")
            .field("unwrap_lone_group", &self.unwrap_lone_group)
            .finish()
    }
}

impl<L: Lang> fmt::Debug for KeyValsArgumentParser<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("KeyValsArgumentParser");
        match &self.form {
            GroupArgumentForm::Class(group_type) => s.field("group_type", group_type),
            GroupArgumentForm::Rules(rules) => s.field("rules", rules),
        };
        s.field("syntax", &self.syntax)
            .field("optional", &self.optional)
            .field("require_adjacent", &self.require_adjacent)
            .field("plain_form", &self.plain_form)
            .field("keys_as_plain_characters", &self.keys_as_plain_characters)
            .field("standalone_arguments_form", &self.standalone_arguments_form)
            .field("content_state_delta", &self.content_state_delta)
            .field(
                "content_state_delta_in_nested_groups",
                &self.content_state_delta_in_nested_groups,
            )
            .field("keys", &self.keys)
            .field("unknown_key_value", &self.unknown_key_value)
            .finish_non_exhaustive()
    }
}

impl<L: Lang> fmt::Debug for KeyValsValueArgumentParser<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyValsValueArgumentParser")
            .field("entry_separator", &self.entry_separator)
            .field("trim_whitespace", &self.trim_whitespace)
            .field("value_group", &self.value_group)
            .finish()
    }
}
