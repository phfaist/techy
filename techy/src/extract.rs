//! Helpers that read content out of a parsed node list.
//!
//! These answer the everyday questions about a tree the parser already
//! produced: give me the text of this argument, split this list at commas, read
//! these `key=value` pairs. They are free functions over the node read API
//! rather than methods, which leaves [`core::node`](crate::core::node) a plain
//! storage-and-access layer that helpers can be added around.
//!
//! - [`content_as_chars`] — flattens a node sequence to a plain string.
//! - [`split_at_chars`] — splits a run of sibling nodes at a separator string,
//!   with grouped content protected; returns a [`SplitAtChars`].
//! - [`parse_keyval`] — reads `key1=value1,key2=value2,…` content; returns a
//!   [`KeyVals`].
//! - [`split_embellishments`] and [`split_tack_on_fields`] — read the two
//!   argument-content runs that the matching standard argument parsers produce,
//!   also as a [`KeyVals`].
//! - [`keyvals_argument`] and [`parsed_keyvals`] — read a key-value list that the
//!   parser already recorded as one; they return a view, [`ParsedKeyVals`].
//!
//! The guide puts these next to the other tree consumers, in [Extracting
//! content](crate::guide::node_trees#extracting-content-techyextract), and
//! works through them in [Learn techy by
//! example](crate::guide::learn_by_example#extracting-content).
//!
//! ```
//! use techy::core::{Language, ParsingState};
//! use techy::error::Recovery;
//! use techy::extract;
//! use techy::latexlike::{Latexlike, LatexlikeDriver};
//!
//! let language: Language<Latexlike> = Language::new(
//!     LatexlikeDriver::new(Recovery::Strict),
//!     ParsingState::lang_initial().expect("seed state"),
//! );
//! let result = language.parse("alpha,beta{x,y},gamma").unwrap();
//!
//! let split =
//!     extract::split_at_chars_drop_annotations(result.tree.root().children(), ",").unwrap();
//! assert_eq!(split.len(), 3);
//! // `source_text()` answers the segment's recorded coordinates — its content here,
//! // because this parse is span-tiled; `content_as_chars` reads the content itself
//! // and is the reader to use when a segment may be cut from owned content.
//! assert_eq!(split.segment(0).unwrap().source_text(), Some("alpha"));
//! // Grouped content protects its interior — and segments are ordinary node lists,
//! // so every helper composes:
//! assert_eq!(split.segment(1).unwrap().source_text(), Some("beta{x,y}"));
//! assert_eq!(extract::content_as_chars(split.segment(1).unwrap()).unwrap(), "betax,y");
//! ```
//!
//! # The two ways to read keys and values
//!
//! `key=value` content is read in one of two ways. Which one applies depends on the
//! parser of the argument:
//!
//! - **The parser records the list.** An argument declared with
//!   [`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser) is read as
//!   a list during the parse. Every key can have a value parser and a parsing state of its
//!   own, and the entries, keys and values are nodes of the document's tree.
//!   [`keyvals_argument`] finds them there. It builds no tree and copies no node: the
//!   nodes it returns are the document's own, with their ids, their annotations and the
//!   argument record of each value. Use this pair for an argument that you declare
//!   yourself.
//! - **The list is split afterwards.** [`parse_keyval`] cuts content that was parsed as
//!   ordinary nodes, for instance a `{…}` argument, at every top-level `,` and each pair
//!   at its first top-level `=`, and returns copies in a tree of its own. Use it for
//!   content whose parser you do not choose, or if the text of the keys and copies of the
//!   values are all you need.
//!
//! The two do not mix. [`parse_keyval`] does not read a recorded list, and
//! [`keyvals_argument`] does not split anything. They also treat whitespace differently:
//! [`parse_keyval`] trims every key, whereas for a recorded list the parser has decided
//! which whitespace belongs to a key, and the reader does not trim.
//!
//! # What the helpers take
//!
//! [`content_as_chars`] reads any node sequence
//! (`impl IntoIterator<Item = NodeRef>`): a [`NodeSlice`], an iterator, or a
//! node's children all work.
//!
//! The helpers that build a tree take a [`NodeSlice`], because they need the
//! slice's own tree — its parsing state and its source — even when the slice is
//! empty, which a bare iterator cannot supply.
//!
//! [`keyvals_argument`] takes a callable node and the index of an argument, and
//! [`parsed_keyvals`] the group node of a list.
//!
//! # What the helpers return
//!
//! [`content_as_chars`] returns text, and [`keyvals_argument`] and
//! [`parsed_keyvals`] return views of the tree they are given. The rest of this
//! section is about the helpers that build a tree.
//!
//! Splitting can cut *through* a chars node (`\cite{key1,my{x,y}z}`), and a
//! parsed tree is frozen, so the splitting helpers assemble a new [`NodeTree`]
//! and return it inside a [`SplitAtChars`] or a [`KeyVals`]. Nodes the split
//! did not touch are copied whole — spans, parsing states, and specs shared
//! through `Arc`, with fresh node ids — and a node a separator cut through
//! becomes a new `Chars` node holding the piece of that node's own content.
//!
//! A copied node keeps the language extension data it already had; the newly
//! created nodes — the cut pieces, the `List` wrappers, the root — get theirs from
//! [`Lang::make_node_ext`], as during a parse.
//!
//! Segments and values are then ordinary [`NodeSlice`] views into that result,
//! which is what makes the helpers compose with each other and with the rest of
//! the crate: a segment can be split again, flattened with
//! [`content_as_chars`], traversed with [`visit`](crate::visit), or rewritten
//! with [`transform`](crate::transform).
//!
//! Two things are worth knowing before reading spans off a result:
//!
//! - A piece cut out of a chars node whose content is **span-backed** records
//!   the exact sub-span of the original source. A piece cut out of a chars node
//!   whose content is **owned** — a materialized tree, the output of a
//!   transform pass, or a parse of a language with
//!   [`OBEYS_SPAN_TILING`](crate::core::Lang::OBEYS_SPAN_TILING) `= false` —
//!   keeps the whole original node's span instead, because owned text has no
//!   byte mapping into the source that could be subdivided.
//! - A result tree is a derived view: its sibling spans do not tile their
//!   parent's interior, since the separators are left out. It satisfies the law
//!   that every tree must satisfy
//!   ([`validate_tree`](crate::core::node::validate_tree)), but not the byte
//!   accounting of span tiling.
//!
//! Every helper reads a node's recorded **data** — chars content resolved
//! against the node's own source, group delimiters, callable names, argument
//! regions — and never the text a node's span points at. The answers below
//! therefore hold however a node stores its content, and the spans recorded on
//! a result are provenance coordinates and nothing more. Resolving span-backed
//! content is also the one way these helpers can panic: reading a tree that was
//! built by hand and records ranges that do not fit its source panics in
//! [`TextContent::resolve`](crate::source::TextContent::resolve). No parsed
//! input can produce such a tree.
//!
//! # Choosing the annotations of the result
//!
//! Every node of a tree holds a consumer-chosen annotation (the `A` of
//! `NodeTree<L, A>`). The four tree-building helpers accept input with any
//! annotation type and let the caller decide the output's, through a callback
//! invoked once for each node placed into the result. Each of the four
//! therefore comes in three spellings, the bare name being the general one:
//!
//! - [`split_at_chars(nodes, sep, f)`](split_at_chars) — `f` returns the
//!   annotation for one output node, given a part context
//!   ([`SplitAtCharsPart`] here, [`KeyValsPart`] for the other three helpers).
//!   The context answers what the callback cannot work out for itself: which
//!   input node this output node came from
//!   ([`original()`](SplitAtCharsPart::original) — `None` exactly for the
//!   synthesized `List` wrappers and the root), whether the output node is a
//!   piece cut out of that input node and what text was cut
//!   ([`is_partial()`](SplitAtCharsPart::is_partial),
//!   [`partial_text()`](SplitAtCharsPart::partial_text)), and which segment or
//!   entry the output node belongs to;
//! - [`split_at_chars_drop_annotations(nodes, sep)`](split_at_chars_drop_annotations)
//!   — every output node gets `()`;
//! - [`split_at_chars_keep_annotations(nodes, sep)`](split_at_chars_keep_annotations)
//!   — every output node keeps the annotation of the input node it came from
//!   (`A: Clone + Default`; the synthesized nodes get `A::default()`).
//!
//! [`parse_keyval`], [`split_embellishments`], and [`split_tack_on_fields`]
//! come in the same three spellings. The two suffixed forms are the general
//! form with a fixed callback, and they exist so that the `A: Clone + Default`
//! requirement falls on `_keep_annotations` alone, leaving the general form
//! free of any bound on the annotation type.
//!
//! The callback supplies annotations and nothing else. Dropping, replacing, or
//! rewriting nodes is what the restaging pass of
//! [`transform`](crate::transform) is for.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::fmt;
use core::ops::Range;

use crate::source::{Source, SourceSpan, Span, TextContent};
use crate::spec::{ArgumentSpec, StandaloneArgumentsSpec};
use crate::state::{Lang, ParsingState};

use crate::node::{
    copy_subtree_into, ArgumentExt, BuildId, NodeBuildError, NodeId, NodeKind, NodeRef,
    NodeSlice, NodeTree, NodeTreeBuilder, ParsedArgument,
};

// --- errors -----------------------------------------------------------------------------

/// The error that an extraction helper of this module returns.
///
/// The helpers read a tree that is already parsed, outside of any parse. Therefore
/// they have no tolerant mode and report no diagnostics: a helper returns an error for
/// every input that it cannot handle.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExtractError {
    /// The content contains a node that cannot be read as characters. A helper reads
    /// `Chars` nodes, skips comments, and reads the children of groups and lists; any
    /// other node, in practice a callable, is reported. [`content_as_chars`] reports
    /// this error, and so do [`parse_keyval`] and [`ParsedKeyValEntry::key`] for a key.
    NonCharsContent {
        /// The node, in the tree of the input nodes.
        node: NodeId,
    },
    /// The separator passed to [`split_at_chars`] is the empty string.
    EmptySeparator,
    /// [`split_embellishments`] or [`split_tack_on_fields`] found a node that is
    /// neither whitespace, nor a comment, nor an entry of the form that the helper
    /// reads. The input is then not the content of an argument of the kind that the
    /// helper is meant for.
    ///
    /// [`keyvals_argument`] and [`parsed_keyvals`] report this error for a node that does
    /// not have the structure of a recorded key-value list.
    UnexpectedContent {
        /// The node, in the tree of the input nodes.
        node: NodeId,
    },
    /// [`keyvals_argument`] was called on a node that is not a `Callable` node.
    NotACallable {
        /// The node.
        node: NodeId,
    },
    /// [`keyvals_argument`] was called with an index that is not less than the number of
    /// arguments of the callable.
    ArgumentIndexOutOfRange {
        /// The callable.
        node: NodeId,
        /// The requested index.
        index: usize,
        /// The number of arguments of the callable.
        count: usize,
    },
    /// Building the result tree failed. If the variant of [`NodeBuildError`] is
    /// [`ExtMintFailed`](NodeBuildError::ExtMintFailed), [`Lang::make_node_ext`]
    /// failed for a node of the result tree. If it is
    /// [`TooManyNodes`](NodeBuildError::TooManyNodes), the result tree would contain
    /// more nodes, or a node more children, than a `u32` can count. Any other variant
    /// is caused by a fault in the helper, and not by the input.
    Build(NodeBuildError),
}

impl From<NodeBuildError> for ExtractError {
    fn from(error: NodeBuildError) -> ExtractError {
        ExtractError::Build(error)
    }
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractError::NonCharsContent { node } => write!(
                f,
                "Invalid node {} in text content: the content may consist only of \
                 characters, comments, groups and lists",
                node.index()
            ),
            ExtractError::EmptySeparator => write!(f, "Split separator may not be empty"),
            ExtractError::UnexpectedContent { node } => write!(
                f,
                "Unexpected node {}: the content may consist only of whitespace, comments \
                 and entries of the expected form",
                node.index()
            ),
            ExtractError::NotACallable { node } => {
                write!(f, "Invalid node {}: the node is not a callable", node.index())
            }
            ExtractError::ArgumentIndexOutOfRange { node, index, count } => write!(
                f,
                "Invalid argument index {} for callable node {} (the callable has {} \
                 arguments)",
                index,
                node.index(),
                count
            ),
            ExtractError::Build(error) => {
                write!(f, "Failed to build the result tree: {}", error)
            }
        }
    }
}

impl core::error::Error for ExtractError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            ExtractError::Build(error) => Some(error),
            _ => None,
        }
    }
}

// --- pieces (internal currency between splitting and tree building) ---------------------

/// One piece of a split segment: a whole node, or — when a separator cut through a
/// chars node — a byte sub-range of a chars node's logical content. Internal; the
/// public types are trees and [`NodeSlice`]s.
struct Piece<'t, L: Lang, A> {
    node: NodeRef<'t, L, A>,
    /// `Some(sub)` = the sub-range `sub` of the node's chars content; `None` = whole
    /// node. Only ever `Some` for `Chars` nodes.
    part: Option<Range<usize>>,
}

impl<L: Lang, A> Clone for Piece<'_, L, A> {
    fn clone(&self) -> Self {
        Piece { node: self.node, part: self.part.clone() }
    }
}

fn whole<L: Lang, A>(node: NodeRef<'_, L, A>) -> Piece<'_, L, A> {
    Piece { node, part: None }
}

/// The piece's chars text, if it is a chars piece (whole chars node or partial).
fn piece_text<'t, L: Lang, A>(piece: &Piece<'t, L, A>) -> Option<&'t str> {
    let text = piece.node.chars()?;
    Some(match &piece.part {
        None => text,
        Some(sub) => text
            .get(sub.clone())
            .expect("piece sub-ranges lie on char boundaries of their node's content by construction"),
    })
}

/// The piece's provenance span: the node's span, narrowed to the sub-range for a
/// partial of span-backed content (exact); the whole node's span, unnarrowed, for a
/// partial of owned content — owned text has no byte mapping into the source to
/// subdivide (module docs).
fn piece_span<L: Lang, A>(piece: &Piece<'_, L, A>) -> SourceSpan<L::SourceOrigin> {
    if let Some(sub) = &piece.part {
        if let NodeKind::Chars { content: TextContent::Spanned(span), .. } = piece.node.kind() {
            return SourceSpan::new(
                piece.node.span().source(),
                span.start() + sub.start..span.start() + sub.end,
            );
        }
    }
    piece.node.span().clone()
}

// --- content_as_chars -------------------------------------------------------------------

/// Flattens a node sequence to its character content.
///
/// Chars nodes contribute their text, comments are skipped, and groups and lists
/// contribute their children recursively with the group delimiters left out.
/// Anything else — a callable — is an error.
///
/// This is how a string argument is read out of a call such as `\label{my-label}`
/// or `\href{https://…}{…}`, nested-group spellings like `\item[{*}]` included.
/// The input is any sequence of sibling nodes: an argument's content nodes
/// ([`NodeRef::argument_content_nodes`]), a [`NodeSlice`], a segment of a
/// [`SplitAtChars`], or a plain iterator.
///
/// An empty sequence gives `""`. Whitespace is returned as it stands — nothing is
/// trimmed. The result borrows its input when the flattened text is one contiguous
/// piece, which is the usual single-chars-node argument, and allocates only when
/// several pieces have to be joined.
///
/// To cut a run into parts before flattening it, see [`split_at_chars`]; for
/// `key=value` content, [`parse_keyval`].
///
/// This is pylatexenc's `get_content_as_chars()`.
///
/// # Errors
///
/// [`ExtractError::NonCharsContent`] if a callable node appears in the sequence, at
/// any depth: there is no text it could contribute.
///
/// # Panics
///
/// Panics on a broken tree invariant, as
/// [`NodeRef::chars`](crate::core::node::NodeRef::chars) does: a chars node's
/// span-backed content must be a valid `char`-boundary range of that node's own
/// source (module documentation).
pub fn content_as_chars<'t, L: Lang, A: 't>(
    nodes: impl IntoIterator<Item = NodeRef<'t, L, A>>,
) -> Result<Cow<'t, str>, ExtractError> {
    let mut acc = Acc::Empty;
    for node in nodes {
        collect_chars(node, None, &mut acc)?;
    }
    Ok(acc.finish())
}

/// `content_as_chars` over pieces (keyval keys).
fn pieces_as_chars<'t, L: Lang, A>(
    pieces: &[Piece<'t, L, A>],
) -> Result<Cow<'t, str>, ExtractError> {
    let mut acc = Acc::Empty;
    for piece in pieces {
        collect_chars(piece.node, piece.part.clone(), &mut acc)?;
    }
    Ok(acc.finish())
}

fn collect_chars<'t, L: Lang, A>(
    node: NodeRef<'t, L, A>,
    part: Option<Range<usize>>,
    acc: &mut Acc<'t>,
) -> Result<(), ExtractError> {
    match node.kind() {
        NodeKind::Chars { .. } => {
            let piece = Piece { node, part };
            acc.push(piece_text(&piece).expect("chars kind resolves text"));
            Ok(())
        }
        NodeKind::Comment { .. } => Ok(()),
        NodeKind::Group(_) | NodeKind::List => {
            for child in node.children() {
                collect_chars(child, None, acc)?;
            }
            Ok(())
        }
        NodeKind::Callable(_) => Err(ExtractError::NonCharsContent { node: node.id() }),
    }
}

/// Accumulator keeping the single-piece fast path allocation-free.
enum Acc<'t> {
    Empty,
    One(&'t str),
    Many(String),
}

impl<'t> Acc<'t> {
    fn push(&mut self, text: &'t str) {
        if text.is_empty() {
            return;
        }
        match self {
            Acc::Empty => *self = Acc::One(text),
            Acc::One(first) => {
                let mut owned = String::with_capacity(first.len() + text.len());
                owned.push_str(first);
                owned.push_str(text);
                *self = Acc::Many(owned);
            }
            Acc::Many(owned) => owned.push_str(text),
        }
    }

    fn finish(self) -> Cow<'t, str> {
        match self {
            Acc::Empty => Cow::Borrowed(""),
            Acc::One(text) => Cow::Borrowed(text),
            Acc::Many(owned) => Cow::Owned(owned),
        }
    }
}

// --- splitting --------------------------------------------------------------------------

/// Split pieces at occurrences of `sep` inside top-level chars pieces. Non-chars nodes
/// (groups, callables, comments) are never split and protect their interior —
/// pylatexenc's `split_at_chars` semantics. `max_split` caps the number of cuts;
/// `keep_empty` keeps empty segments (needed to tell `x=` from `x` in keyval).
fn split_pieces<'t, L: Lang, A>(
    input: impl IntoIterator<Item = Piece<'t, L, A>>,
    sep: &str,
    max_split: Option<usize>,
    keep_empty: bool,
) -> Vec<Vec<Piece<'t, L, A>>> {
    let mut segments: Vec<Vec<Piece<'t, L, A>>> = Vec::new();
    let mut current: Vec<Piece<'t, L, A>> = Vec::new();
    let mut splits = 0usize;

    fn flush<'t, L: Lang, A>(
        current: &mut Vec<Piece<'t, L, A>>,
        segments: &mut Vec<Vec<Piece<'t, L, A>>>,
        keep_empty: bool,
    ) {
        if keep_empty || !current.is_empty() {
            segments.push(core::mem::take(current));
        }
    }

    for piece in input {
        let splittable = max_split.is_none_or(|max| splits < max);
        let Some(text) = splittable.then(|| piece_text(&piece)).flatten() else {
            current.push(piece);
            continue;
        };
        let base = piece.part.as_ref().map_or(0, |sub| sub.start);
        let mut pos = 0;
        while max_split.is_none_or(|max| splits < max) {
            let Some(found) = text[pos..].find(sep) else { break };
            let at = pos + found;
            if at > pos {
                current.push(Piece { node: piece.node, part: Some(base + pos..base + at) });
            }
            flush(&mut current, &mut segments, keep_empty);
            splits += 1;
            pos = at + sep.len();
        }
        if pos == 0 {
            current.push(piece); // no cut in this piece — keep it untouched
        } else if pos < text.len() {
            current.push(Piece { node: piece.node, part: Some(base + pos..base + text.len()) });
        }
    }
    flush(&mut current, &mut segments, keep_empty);
    segments
}

// --- building result trees --------------------------------------------------------------

/// The anchor a builder helper synthesizes structure from: the input slice's covering
/// span and its first node's state — or, for an empty slice, an empty span at the
/// slice's tree root and the root's state.
fn anchor<L: Lang, A>(
    slice: &NodeSlice<'_, L, A>,
) -> (SourceSpan<L::SourceOrigin>, Arc<ParsingState<L>>) {
    match slice.first() {
        Some(first) => (
            slice.span().unwrap_or_else(|| first.span().clone()),
            first.parsing_state().clone(),
        ),
        None => {
            let root = slice.tree().root();
            let start = root.span().start();
            (
                SourceSpan::new(root.span().source(), start..start),
                root.parsing_state().clone(),
            )
        }
    }
}

/// The covering span of `first..last`, falling back to `first` alone across sources
/// (synthesized/mixed-origin trees).
fn covering<O: crate::source::SourceOrigin>(
    first: &SourceSpan<O>,
    last: &SourceSpan<O>,
) -> SourceSpan<O> {
    if first.same_source(last) && first.start() <= last.end() {
        SourceSpan::new(first.source(), first.start()..last.end())
    } else {
        first.clone()
    }
}

// --- part contexts (the annotation-mint callback's facts) -------------------------------

/// The facts shared by the per-helper part contexts; the public wrappers around it
/// stay separate opaque types, one per helper.
struct PartFacts<'t, L: Lang, A> {
    /// The input node this output node derives from; `None` for synthesized
    /// nodes (segment/value `List` wrappers and the root).
    original: Option<NodeRef<'t, L, A>>,
    /// The cut piece's text, when the output node is a boundary partial of a
    /// chars node.
    partial: Option<&'t str>,
    /// The segment (`split_at_chars`) or entry (keyval-shaped producers) the
    /// output node belongs to; `None` for the root.
    index: Option<usize>,
}

/// What [`split_at_chars`]'s annotation callback is told about one output node.
///
/// The callback is given one of these for every node placed into the result: each
/// copied node, each piece cut at a separator, each synthesized segment `List`, and
/// the root `List`. It reports only what the callback could not work out for itself
/// — see [`original`](Self::original), [`is_partial`](Self::is_partial),
/// [`partial_text`](Self::partial_text) and
/// [`segment_index`](Self::segment_index).
pub struct SplitAtCharsPart<'t, L: Lang, A = ()> {
    facts: PartFacts<'t, L, A>,
}

impl<'t, L: Lang, A> SplitAtCharsPart<'t, L, A> {
    /// The input node this output node came from — the node that was copied, or
    /// the chars node a piece was cut out of.
    ///
    /// `None` exactly for the nodes [`split_at_chars`] synthesizes: the one `List`
    /// per segment, and the root `List`.
    pub fn original(&self) -> Option<NodeRef<'t, L, A>> {
        self.facts.original
    }

    /// Whether the output node is a piece cut out of
    /// [`original`](Self::original) at a separator occurrence, rather than a copy
    /// of it.
    pub fn is_partial(&self) -> bool {
        self.facts.partial.is_some()
    }

    /// The text of the cut piece, or `None` when the output node is not one
    /// ([`is_partial`](Self::is_partial) answers the same question as a `bool`).
    pub fn partial_text(&self) -> Option<&'t str> {
        self.facts.partial
    }

    /// Which segment the output node belongs to, counting from `0` in source
    /// order; `None` exactly for the root `List`.
    pub fn segment_index(&self) -> Option<usize> {
        self.facts.index
    }
}

impl<L: Lang, A> fmt::Debug for SplitAtCharsPart<'_, L, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SplitAtCharsPart")
            .field("original", &self.facts.original.map(|node| node.id()))
            .field("partial", &self.facts.partial)
            .field("segment_index", &self.facts.index)
            .finish()
    }
}

/// What the annotation callback of a [`KeyVals`]-producing helper
/// ([`parse_keyval`], [`split_embellishments`], [`split_tack_on_fields`]) is told
/// about one output node.
///
/// The same facts as [`SplitAtCharsPart`], except that the index counts entries
/// rather than segments. Keys are plain strings rather than nodes, so no output
/// node ever comes from the key side of an entry.
pub struct KeyValsPart<'t, L: Lang, A = ()> {
    facts: PartFacts<'t, L, A>,
}

impl<'t, L: Lang, A> KeyValsPart<'t, L, A> {
    /// The input node this output node came from.
    ///
    /// `None` exactly for the synthesized nodes: the one `List` per entry value,
    /// and the root `List`.
    pub fn original(&self) -> Option<NodeRef<'t, L, A>> {
        self.facts.original
    }

    /// Whether the output node is a piece cut out of [`original`](Self::original)
    /// rather than a copy of it. Only [`parse_keyval`] cuts, at a `,` or the first
    /// `=`; [`split_embellishments`] and [`split_tack_on_fields`] always copy.
    pub fn is_partial(&self) -> bool {
        self.facts.partial.is_some()
    }

    /// The text of the cut piece, or `None` when the output node is not one.
    pub fn partial_text(&self) -> Option<&'t str> {
        self.facts.partial
    }

    /// Which entry the output node belongs to, counting from `0` in source order
    /// with duplicate keys counted separately; `None` exactly for the root
    /// `List`.
    pub fn entry_index(&self) -> Option<usize> {
        self.facts.index
    }
}

impl<L: Lang, A> fmt::Debug for KeyValsPart<'_, L, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyValsPart")
            .field("original", &self.facts.original.map(|node| node.id()))
            .field("partial", &self.facts.partial)
            .field("entry_index", &self.facts.index)
            .finish()
    }
}

/// The shape the helpers call internally: facts in, annotation out. The public
/// callbacks are adapted onto it through the per-helper wrapper types.
type Mint<'m, 't, L, A, B> = &'m mut dyn FnMut(PartFacts<'t, L, A>) -> B;

fn stage_piece<'t, L: Lang, A, B>(
    builder: &mut NodeTreeBuilder<L, B>,
    piece: &Piece<'t, L, A>,
    index: Option<usize>,
    mint: Mint<'_, 't, L, A, B>,
) -> Result<BuildId, NodeBuildError> {
    let Some(sub) = &piece.part else {
        return copy_subtree_into(builder, piece.node, &mut |original| {
            mint(PartFacts { original: Some(original), partial: None, index })
        });
    };
    let NodeKind::Chars { content, .. } = piece.node.kind() else {
        unreachable!("parts are only minted for Chars nodes (split_pieces)")
    };
    let (content, span) = match content {
        TextContent::Spanned(span) => (
            TextContent::Spanned(Span::new(span.start() + sub.start, span.start() + sub.end)),
            SourceSpan::new(
                piece.node.span().source(),
                span.start() + sub.start..span.start() + sub.end,
            ),
        ),
        // Owned content has no byte mapping into the source: owned sub-text, whole
        // original span as provenance (module docs).
        TextContent::Owned(text) => (
            TextContent::Owned(Box::from(
                text.get(sub.clone())
                    .expect("piece sub-ranges lie on char boundaries by construction"),
            )),
            piece.node.span().clone(),
        ),
    };
    // Boundary partials are fresh nodes: their ext is minted properly via
    // `make_node_ext` (the explicit transform-side recipe; copies keep their exts).
    let partial = piece_text(piece).expect("chars kind resolves text");
    let annotation =
        mint(PartFacts { original: Some(piece.node), partial: Some(partial), index });
    let kind = NodeKind::chars(content);
    let state = piece.node.parsing_state().clone();
    let ext = L::make_node_ext(&kind, &span, &state, builder.staged_children(&[]))?;
    builder.add(kind, span, state, Vec::new(), ext, annotation)
}

/// Stage one segment as a `List` node over its pieces. Empty segments (keyval's
/// explicitly-empty values) anchor at the fallback span/state.
fn stage_segment_list<'t, L: Lang, A, B>(
    builder: &mut NodeTreeBuilder<L, B>,
    pieces: &[Piece<'t, L, A>],
    fallback_span: &SourceSpan<L::SourceOrigin>,
    fallback_state: &Arc<ParsingState<L>>,
    index: usize,
    mint: Mint<'_, 't, L, A, B>,
) -> Result<BuildId, NodeBuildError> {
    let mut children = Vec::with_capacity(pieces.len());
    for piece in pieces {
        children.push(stage_piece(builder, piece, Some(index), mint)?);
    }
    let (span, state) = match (pieces.first(), pieces.last()) {
        (Some(first), Some(last)) => (
            covering(&piece_span(first), &piece_span(last)),
            first.node.parsing_state().clone(),
        ),
        _ => (fallback_span.clone(), fallback_state.clone()),
    };
    // Synthesized `List` wrappers are fresh nodes too: mint via `make_node_ext`;
    // their annotation comes from the callback with no original node.
    let annotation = mint(PartFacts { original: None, partial: None, index: Some(index) });
    let kind = NodeKind::list();
    let ext = L::make_node_ext(&kind, &span, &state, builder.staged_children(&children))?;
    builder.add(kind, span, state, children, ext, annotation)
}

// --- split_at_chars ---------------------------------------------------------------------

/// Splits a run of sibling nodes into segments at occurrences of `sep`.
///
/// Only the text of **top-level chars nodes** is searched for `sep`. Every other
/// node — a group, a callable, a comment — is kept whole and protects its interior:
/// splitting the argument of `\cite{key1,key2,my{special,key},keyN}` at `","` gives
/// four segments, the third being the chars piece `my` followed by the whole
/// `{special,key}` group.
///
/// Nothing is trimmed, so a separator surrounded by spaces leaves those spaces in
/// the neighboring segments. A run with no occurrence of `sep` at all gives one
/// segment holding the whole run, and an empty run gives no segments. Empty segments
/// are dropped, as pylatexenc does by default: `a,,b` gives two segments, `,a,` one,
/// and `,,` none.
///
/// The segments are stored in one new tree owned by the returned [`SplitAtChars`],
/// and read back as [`NodeSlice`]s through [`segment`](SplitAtChars::segment) and
/// [`segments`](SplitAtChars::segments). Being ordinary node lists, they feed every
/// other helper: [`content_as_chars`] flattens a segment, and `split_at_chars`
/// splits one again at a second separator.
///
/// `annotate` supplies the annotation of each output node from its
/// [`SplitAtCharsPart`] (module docs); it supplies annotations only, since changing
/// nodes is what [`transform`](crate::transform) is for. The input's own annotation
/// type is unconstrained. Two fixed choices ship as separate functions:
/// [`split_at_chars_drop_annotations`] (every output node gets `()`) and
/// [`split_at_chars_keep_annotations`] (each keeps its original node's annotation).
///
/// This is pylatexenc's `LatexNodeList.split_at_chars`.
///
/// # Examples
///
/// ```
/// use techy::core::{Language, ParsingState};
/// use techy::core::node::NodeId;
/// use techy::error::Recovery;
/// use techy::extract;
/// use techy::latexlike::{Latexlike, LatexlikeDriver};
///
/// let language: Language<Latexlike> = Language::new(
///     LatexlikeDriver::new(Recovery::Strict),
///     ParsingState::lang_initial().expect("seed state"),
/// );
/// let tree = language.parse("ab,c").unwrap().tree;
///
/// // Mint each output node's annotation: the original node's id, if any.
/// let split = extract::split_at_chars(tree.root().children(), ",", |part| {
///     part.original().map(|node| node.id())
/// })
/// .unwrap();
/// let ab = split.segment(0).unwrap().first().unwrap();
/// // The partial "ab" was cut out of the input's one chars node:
/// assert_eq!(*ab.annotation(), Some(tree.root().child(0).unwrap().id()));
/// // Synthesized wrappers derive from no input node:
/// assert_eq!(*split.tree().root().annotation(), None::<NodeId>);
/// ```
///
/// # Errors
///
/// [`ExtractError::EmptySeparator`] if `sep` is empty: the empty string has no
/// occurrences to split at.
///
/// [`ExtractError::Build`] if building the result tree fails.
///
/// # Panics
///
/// Panics on a broken tree invariant, as
/// [`NodeRef::chars`](crate::core::node::NodeRef::chars) does: a node's span-backed
/// content must be a valid `char`-boundary range of that node's own source (module
/// documentation).
pub fn split_at_chars<'t, L: Lang, A, B>(
    nodes: NodeSlice<'t, L, A>,
    sep: &str,
    mut annotate: impl FnMut(&SplitAtCharsPart<'t, L, A>) -> B,
) -> Result<SplitAtChars<L, B>, ExtractError> {
    let mut mint = |facts: PartFacts<'t, L, A>| annotate(&SplitAtCharsPart { facts });
    if sep.is_empty() {
        return Err(ExtractError::EmptySeparator);
    }
    let segments = split_pieces(nodes.iter().map(whole), sep, None, false);
    let (anchor_span, anchor_state) = anchor(&nodes);

    let mut builder = NodeTreeBuilder::new();
    let mut lists = Vec::with_capacity(segments.len());
    for (i, segment) in segments.iter().enumerate() {
        lists.push(stage_segment_list(
            &mut builder,
            segment,
            &anchor_span,
            &anchor_state,
            i,
            &mut mint,
        )?);
    }
    let span = match (segments.first().and_then(|s| s.first()), segments.last().and_then(|s| s.last()))
    {
        (Some(first), Some(last)) => covering(&piece_span(first), &piece_span(last)),
        _ => anchor_span,
    };
    let annotation = mint(PartFacts { original: None, partial: None, index: None });
    let kind = NodeKind::list();
    let ext = L::make_node_ext(&kind, &span, &anchor_state, builder.staged_children(&lists))?;
    let root = builder.add(kind, span, anchor_state, lists, ext, annotation)?;
    Ok(SplitAtChars { tree: builder.finish(root)? })
}

/// [`split_at_chars`] with `()` as every output node's annotation.
///
/// The form to reach for when the result's annotations are of no interest — which
/// is most of the time.
pub fn split_at_chars_drop_annotations<L: Lang, A>(
    nodes: NodeSlice<'_, L, A>,
    sep: &str,
) -> Result<SplitAtChars<L>, ExtractError> {
    split_at_chars(nodes, sep, |_| ())
}

/// [`split_at_chars`] keeping the input's annotations.
///
/// Each output node takes the annotation of the input node it came from; the
/// segment `List`s and the root, which come from no input node, get
/// `A::default()`. This is the only form of the three that requires anything of the
/// annotation type.
pub fn split_at_chars_keep_annotations<L: Lang, A: Clone + Default>(
    nodes: NodeSlice<'_, L, A>,
    sep: &str,
) -> Result<SplitAtChars<L, A>, ExtractError> {
    split_at_chars(nodes, sep, keep_annotation)
}

/// The callback `_keep_annotations` supplies: clone the original node's annotation,
/// or use the default for a synthesized node.
fn keep_annotation<'t, L: Lang, A: Clone + Default>(part: &SplitAtCharsPart<'t, L, A>) -> A {
    part.original().map(|node| node.annotation().clone()).unwrap_or_default()
}

/// The segments produced by [`split_at_chars`].
///
/// The segments are stored in one owned [`NodeTree`] — a root `List` with one `List`
/// child per segment — whose annotation type `B` is whatever the `annotate` callback
/// returned. Read the segments with [`segment`](Self::segment) and
/// [`segments`](Self::segments); they are ordinary [`NodeSlice`]s and can be fed
/// back to any helper of this module.
pub struct SplitAtChars<L: Lang, B = ()> {
    tree: NodeTree<L, B>,
}

impl<L: Lang, B> SplitAtChars<L, B> {
    /// Returns the number of segments.
    pub fn len(&self) -> usize {
        self.tree.root().child_count()
    }

    /// Returns whether there are no segments, which happens when the input run was
    /// empty or consisted only of separators.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the nodes of segment `i`, counting from `0` in source order, or
    /// `None` if there is no such segment.
    pub fn segment(&self, i: usize) -> Option<NodeSlice<'_, L, B>> {
        Some(self.tree.root().child(i)?.children())
    }

    /// Returns the segments in source order.
    pub fn segments(&self) -> impl Iterator<Item = NodeSlice<'_, L, B>> {
        self.tree.root().children().iter().map(|list| list.children())
    }

    /// Returns the tree the segments are stored in: a root `List` with one `List`
    /// child per segment.
    ///
    /// It is a derived tree, so its sibling spans do not tile their parent's
    /// interior — the separators are left out of it (module docs).
    pub fn tree(&self) -> &NodeTree<L, B> {
        &self.tree
    }

    /// Consumes this value and returns the tree the segments are stored in (see
    /// [`tree`](Self::tree)).
    pub fn into_tree(self) -> NodeTree<L, B> {
        self.tree
    }
}

impl<L: Lang, B> fmt::Debug for SplitAtChars<L, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SplitAtChars").field("segments", &self.len()).finish()
    }
}

// --- parse_keyval -----------------------------------------------------------------------

/// Reads a run of sibling nodes as `key1=value1,key2=value2,…` content.
///
/// Pairs are separated by top-level `,`, and within a pair the first top-level `=`
/// separates the key from the value; a later `=` stays in the value. Grouped content
/// protects both, so `legend={a,b}` is one pair whose value is the group.
///
/// Keys are flattened with [`content_as_chars`] and whitespace-trimmed. Values are
/// recorded raw — not trimmed, in source order, duplicate keys preserved.
///
/// The two ways a key can come without a value stay distinct, where pylatexenc
/// conflates them: `key=` records an empty value (an empty [`NodeSlice`]), and a
/// bare `key` with no `=` records no value at all ([`KeyValEntry::value`] is
/// `None`).
///
/// Empty pairs are dropped, so `a,,b` reads as two entries and a trailing comma adds
/// none; an empty run reads as no entries. A pair holding only whitespace is still an
/// entry, with the empty string as its key.
///
/// Duplicate keys are kept on purpose, and there are no aggregation settings:
/// [`get`](KeyVals::get) answers the everyday "which value is in effect" question
/// with the last occurrence, matching LaTeX's override behavior;
/// [`get_combined_with`](KeyVals::get_combined_with) joins them all; and
/// [`iter`](KeyVals::iter) gives them in source order, which is all pylatexenc's
/// `repeated_key_aggregate_action` policies need to be written as one-liners.
///
/// Trimming keys is a deliberate difference from pylatexenc, which keeps `" a "` as
/// written: LaTeX's keyval packages trim, and untrimmed keys are a recurring source
/// of mistakes.
///
/// `annotate` supplies the annotation of each output node from its [`KeyValsPart`]
/// (module docs); the fixed forms are [`parse_keyval_drop_annotations`] and
/// [`parse_keyval_keep_annotations`].
///
/// This is pylatexenc's `parse_keyval_content`.
///
/// # Errors
///
/// [`ExtractError::NonCharsContent`] if a key does not flatten to characters — a
/// callable standing in the key position, say.
///
/// [`ExtractError::Build`] if building the result tree fails.
///
/// # Panics
///
/// Panics on a broken tree invariant, as
/// [`NodeRef::chars`](crate::core::node::NodeRef::chars) does: a node's span-backed
/// content must be a valid `char`-boundary range of that node's own source (module
/// documentation).
pub fn parse_keyval<'t, L: Lang, A, B>(
    nodes: NodeSlice<'t, L, A>,
    mut annotate: impl FnMut(&KeyValsPart<'t, L, A>) -> B,
) -> Result<KeyVals<L, B>, ExtractError> {
    let mut mint = |facts: PartFacts<'t, L, A>| annotate(&KeyValsPart { facts });
    let (anchor_span, anchor_state) = anchor(&nodes);
    let comma_parts = split_pieces(nodes.iter().map(whole), ",", None, false);

    let mut builder = NodeTreeBuilder::new();
    let mut value_lists: Vec<BuildId> = Vec::new();
    let mut entries: Vec<(Box<str>, Option<usize>)> = Vec::new();
    for part in &comma_parts {
        let mut eq_parts = split_pieces(part.iter().cloned(), "=", Some(1), true);
        debug_assert!((1..=2).contains(&eq_parts.len()), "max_split=1 on nonempty input");
        let value_pieces = if eq_parts.len() == 2 { eq_parts.pop() } else { None };
        let key = pieces_as_chars(&eq_parts[0])?;
        let value = match value_pieces {
            Some(pieces) => {
                value_lists.push(stage_segment_list(
                    &mut builder,
                    &pieces,
                    &anchor_span,
                    &anchor_state,
                    entries.len(),
                    &mut mint,
                )?);
                Some(value_lists.len() - 1)
            }
            None => None,
        };
        entries.push((key.trim().into(), value));
    }

    finish_keyvals(builder, value_lists, entries, anchor_span, anchor_state, &mut mint)
}

/// [`parse_keyval`] with `()` as every output node's annotation.
pub fn parse_keyval_drop_annotations<L: Lang, A>(
    nodes: NodeSlice<'_, L, A>,
) -> Result<KeyVals<L>, ExtractError> {
    parse_keyval(nodes, |_| ())
}

/// [`parse_keyval`] keeping the input's annotations: each output node takes the
/// annotation of the input node it came from, and the synthesized nodes get
/// `A::default()`.
pub fn parse_keyval_keep_annotations<L: Lang, A: Clone + Default>(
    nodes: NodeSlice<'_, L, A>,
) -> Result<KeyVals<L, A>, ExtractError> {
    parse_keyval(nodes, keep_keyval_annotation)
}

/// The callback the keyval-family `_keep_annotations` forms supply.
fn keep_keyval_annotation<'t, L: Lang, A: Clone + Default>(part: &KeyValsPart<'t, L, A>) -> A {
    part.original().map(|node| node.annotation().clone()).unwrap_or_default()
}

/// Assembles a [`KeyVals`] from the staged value lists and a `(key, value-list index)`
/// table — the shared tail of [`parse_keyval`], [`split_embellishments`], and
/// [`split_tack_on_fields`].
fn finish_keyvals<'t, L: Lang, A, B>(
    mut builder: NodeTreeBuilder<L, B>,
    value_lists: Vec<BuildId>,
    entries: Vec<(Box<str>, Option<usize>)>,
    anchor_span: SourceSpan<L::SourceOrigin>,
    anchor_state: Arc<ParsingState<L>>,
    mint: Mint<'_, 't, L, A, B>,
) -> Result<KeyVals<L, B>, ExtractError> {
    let annotation = mint(PartFacts { original: None, partial: None, index: None });
    let kind = NodeKind::list();
    let ext =
        L::make_node_ext(&kind, &anchor_span, &anchor_state, builder.staged_children(&value_lists))?;
    let root = builder.add(kind, anchor_span, anchor_state, value_lists, ext, annotation)?;
    let tree = builder.finish(root)?;
    // The root's children are the staged value lists, in staging order.
    let value_ids: Vec<NodeId> = tree.root().children().iter().map(|list| list.id()).collect();
    let entries = entries
        .into_iter()
        .map(|(key, value)| KeyValEntryData { key, value: value.map(|i| value_ids[i]) })
        .collect();
    Ok(KeyVals { tree, entries })
}

// --- split_embellishments / split_tack_on_fields ----------------------------------------

/// Whether `node` is ignorable filler in a run — a comment, or a whitespace-only
/// chars node, which is how whitespace before an entry is stored in an argument
/// region.
fn is_run_noise<L: Lang, A>(node: &NodeRef<'_, L, A>) -> bool {
    match node.kind() {
        NodeKind::Comment { .. } => true,
        NodeKind::Chars { .. } => node
            .chars()
            .is_some_and(|text| text.chars().all(char::is_whitespace)),
        _ => false,
    }
}

/// Reads the content run of an embellishments argument as [`KeyVals`].
///
/// Give it the *content* nodes of an argument parsed by
/// [`EmbellishmentsArgumentParser`](crate::core::constructs::EmbellishmentsArgumentParser)
/// — [`NodeRef::argument_content_nodes`] returns them. Each embellishment becomes
/// one entry, in source order: the key is the marker that introduced it, which is
/// the opening delimiter of its wrapper group (`"^"`, `"_"`, …), and the value is
/// the embellishment's own nodes with filler removed, so the whitespace node that a
/// `^ {a}`-style pair stores inside its wrapper does not appear.
///
/// Whitespace and comments between embellishments are skipped. An empty run, or one
/// holding nothing but those, reads as no entries. Every entry has a value, possibly
/// an empty one — unlike [`split_tack_on_fields`], this helper never records an
/// entry without a value.
///
/// [`KeyVals`] fits embellishments closely: duplicate markers stay in source order,
/// [`get`](KeyVals::get) answers with the last occurrence, and
/// [`value_content`](KeyValEntry::value_content) unwraps the usual lone `{…}` value
/// group, turning `^{ab}` into the `ab` content.
///
/// `annotate` supplies the annotation of each output node from its [`KeyValsPart`]
/// (module docs); the fixed forms are [`split_embellishments_drop_annotations`] and
/// [`split_embellishments_keep_annotations`].
///
/// # Errors
///
/// [`ExtractError::UnexpectedContent`] if the run holds a node that is neither
/// whitespace, a comment, nor a group — the sign that the input was not an
/// embellishments argument's content run.
///
/// [`ExtractError::Build`] if building the result tree fails.
///
/// # Panics
///
/// Panics on a broken tree invariant, as
/// [`NodeRef::chars`](crate::core::node::NodeRef::chars) does: a node's span-backed
/// content must be a valid `char`-boundary range of that node's own source (module
/// documentation).
pub fn split_embellishments<'t, L: Lang, A, B>(
    nodes: NodeSlice<'t, L, A>,
    mut annotate: impl FnMut(&KeyValsPart<'t, L, A>) -> B,
) -> Result<KeyVals<L, B>, ExtractError> {
    let mut mint = |facts: PartFacts<'t, L, A>| annotate(&KeyValsPart { facts });
    let (anchor_span, anchor_state) = anchor(&nodes);
    let mut builder = NodeTreeBuilder::new();
    let mut value_lists: Vec<BuildId> = Vec::new();
    let mut entries: Vec<(Box<str>, Option<usize>)> = Vec::new();
    for node in nodes.iter() {
        if is_run_noise(&node) {
            continue;
        }
        let Some((marker, _close)) = node.group_delimiters() else {
            return Err(ExtractError::UnexpectedContent { node: node.id() });
        };
        let pieces: Vec<Piece<'_, L, A>> = node
            .children()
            .iter()
            .filter(|child| !is_run_noise(child))
            .map(whole)
            .collect();
        value_lists.push(stage_segment_list(
            &mut builder,
            &pieces,
            &anchor_span,
            &anchor_state,
            entries.len(),
            &mut mint,
        )?);
        entries.push((Box::from(marker), Some(value_lists.len() - 1)));
    }
    finish_keyvals(builder, value_lists, entries, anchor_span, anchor_state, &mut mint)
}

/// [`split_embellishments`] with `()` as every output node's annotation.
pub fn split_embellishments_drop_annotations<L: Lang, A>(
    nodes: NodeSlice<'_, L, A>,
) -> Result<KeyVals<L>, ExtractError> {
    split_embellishments(nodes, |_| ())
}

/// [`split_embellishments`] keeping the input's annotations: each output node takes
/// the annotation of the input node it came from, and the synthesized nodes get
/// `A::default()`.
pub fn split_embellishments_keep_annotations<L: Lang, A: Clone + Default>(
    nodes: NodeSlice<'_, L, A>,
) -> Result<KeyVals<L, A>, ExtractError> {
    split_embellishments(nodes, keep_keyval_annotation)
}

/// Reads the content run of a tack-on fields argument as [`KeyVals`].
///
/// Give it the *content* nodes of an argument parsed by
/// [`TackOnFieldsArgumentParser`](crate::core::constructs::TackOnFieldsArgumentParser)
/// — [`NodeRef::argument_content_nodes`] returns them. Each absorbed field invocation
/// becomes one entry, in source order: the key is the field's command name
/// (`"label"`), and the value is the content nodes of every argument the invocation
/// actually supplied, concatenated in argument order. For the common one-argument
/// field that is exactly that argument's content.
///
/// An invocation that supplied no argument at all — a flag field taking none, or one
/// whose arguments were all absent — records no value ([`KeyValEntry::value`] is
/// `None`), which keeps it distinct from an explicitly empty `\label{}`, whose value
/// is an empty slice. It is the same distinction [`parse_keyval`] draws between
/// `draft` and `label=`.
///
/// Whitespace and comments between fields are skipped. An empty run, or one holding
/// nothing but those, reads as no entries. Repeated fields — several `\label`s, say —
/// stay in source order: [`get`](KeyVals::get) answers with the last, and
/// [`get_combined_with`](KeyVals::get_combined_with) joins them all.
///
/// `annotate` supplies the annotation of each output node from its [`KeyValsPart`]
/// (module docs); the fixed forms are [`split_tack_on_fields_drop_annotations`] and
/// [`split_tack_on_fields_keep_annotations`].
///
/// # Errors
///
/// [`ExtractError::UnexpectedContent`] if the run holds a node that is neither
/// whitespace, a comment, nor a callable invocation with arguments — the sign that
/// the input was not a tack-on fields argument's content run.
///
/// [`ExtractError::Build`] if building the result tree fails.
///
/// # Panics
///
/// Panics on a broken tree invariant, as
/// [`NodeRef::chars`](crate::core::node::NodeRef::chars) does: a node's span-backed
/// content must be a valid `char`-boundary range of that node's own source (module
/// documentation).
pub fn split_tack_on_fields<'t, L: Lang, A, B>(
    nodes: NodeSlice<'t, L, A>,
    mut annotate: impl FnMut(&KeyValsPart<'t, L, A>) -> B,
) -> Result<KeyVals<L, B>, ExtractError> {
    let mut mint = |facts: PartFacts<'t, L, A>| annotate(&KeyValsPart { facts });
    let (anchor_span, anchor_state) = anchor(&nodes);
    let mut builder = NodeTreeBuilder::new();
    let mut value_lists: Vec<BuildId> = Vec::new();
    let mut entries: Vec<(Box<str>, Option<usize>)> = Vec::new();
    for node in nodes.iter() {
        if is_run_noise(&node) {
            continue;
        }
        let (Some(name), Some(arguments)) = (node.name(), node.arguments()) else {
            return Err(ExtractError::UnexpectedContent { node: node.id() });
        };
        let mut pieces: Option<Vec<Piece<'_, L, A>>> = None;
        for i in 0..arguments.len() {
            if let Some(content) = node.argument_content_nodes(i) {
                pieces.get_or_insert_with(Vec::new).extend(content.iter().map(whole));
            }
        }
        let value = match pieces {
            Some(pieces) => {
                value_lists.push(stage_segment_list(
                    &mut builder,
                    &pieces,
                    &anchor_span,
                    &anchor_state,
                    entries.len(),
                    &mut mint,
                )?);
                Some(value_lists.len() - 1)
            }
            None => None,
        };
        entries.push((Box::from(name), value));
    }
    finish_keyvals(builder, value_lists, entries, anchor_span, anchor_state, &mut mint)
}

/// [`split_tack_on_fields`] with `()` as every output node's annotation.
pub fn split_tack_on_fields_drop_annotations<L: Lang, A>(
    nodes: NodeSlice<'_, L, A>,
) -> Result<KeyVals<L>, ExtractError> {
    split_tack_on_fields(nodes, |_| ())
}

/// [`split_tack_on_fields`] keeping the input's annotations: each output node takes
/// the annotation of the input node it came from, and the synthesized nodes get
/// `A::default()`.
pub fn split_tack_on_fields_keep_annotations<L: Lang, A: Clone + Default>(
    nodes: NodeSlice<'_, L, A>,
) -> Result<KeyVals<L, A>, ExtractError> {
    split_tack_on_fields(nodes, keep_keyval_annotation)
}

struct KeyValEntryData {
    key: Box<str>,
    /// The value `List` node in the backing tree; `None` when the entry has no
    /// value.
    value: Option<NodeId>,
}

/// A list of key/value entries, as produced by [`parse_keyval`],
/// [`split_embellishments`], or [`split_tack_on_fields`].
///
/// The entries are in source order with duplicate keys preserved, reachable by
/// position with [`keyval`](Self::keyval), in order with [`iter`](Self::iter), and by
/// name with [`get`](Self::get), which answers with the last entry of that name.
///
/// The values are [`NodeSlice`]s into one owned [`NodeTree`] held here, whose
/// annotation type `B` is whatever the `annotate` callback returned. A lookup by name
/// scans the entries, which are few in the lists these helpers read.
pub struct KeyVals<L: Lang, B = ()> {
    tree: NodeTree<L, B>,
    entries: Vec<KeyValEntryData>,
}

impl<L: Lang, B> KeyVals<L, B> {
    /// Returns the number of entries, counting duplicate keys separately.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether there are no entries at all.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns entry `i`, counting from `0` in source order, or `None` if there is
    /// no such entry.
    pub fn keyval(&self, i: usize) -> Option<KeyValEntry<'_, L, B>> {
        self.entries.get(i).map(|entry| self.view(entry))
    }

    /// Returns the **last** entry named `key`, or `None` if there is none.
    ///
    /// The last one is the value in effect under LaTeX's keyval override behavior.
    /// Earlier occurrences of the same key are still reachable through
    /// [`iter`](Self::iter), and [`get_combined_with`](Self::get_combined_with) joins
    /// them all into one node run.
    pub fn get(&self, key: &str) -> Option<KeyValEntry<'_, L, B>> {
        self.entries.iter().rev().find(|entry| &*entry.key == key).map(|entry| self.view(entry))
    }

    /// Returns the entries in source order, duplicate keys included.
    pub fn iter(&self) -> impl Iterator<Item = KeyValEntry<'_, L, B>> {
        self.entries.iter().map(|entry| self.view(entry))
    }

    /// Joins every value recorded under `key` into one new tree.
    ///
    /// The values are copied in source order, with a synthesized chars node holding
    /// `sep` between consecutive ones — the answer for a key meant to accumulate
    /// rather than to override, which is what [`get`](Self::get) assumes. Read the
    /// combined run from the returned tree with `tree.root().children()`.
    ///
    /// Occurrences of `key` that have no value contribute nothing, and an empty `sep`
    /// leaves the separator nodes out. `Ok(None)` means no entry is named `key` at
    /// all; a key whose every occurrence lacks a value gives an empty run rather than
    /// `None`.
    ///
    /// The combined tree's nodes have no annotations (`B` becomes `()`): this is a
    /// reading convenience rather than one of the annotation-supplying helpers.
    ///
    /// # Errors
    ///
    /// [`ExtractError::Build`] if building the combined tree fails.
    pub fn get_combined_with(
        &self,
        key: &str,
        sep: &str,
    ) -> Result<Option<NodeTree<L>>, ExtractError> {
        let values: Vec<NodeSlice<'_, L, B>> = self
            .entries
            .iter()
            .filter(|entry| &*entry.key == key)
            .filter_map(|entry| entry.value)
            .map(|id| self.tree.node(id).children())
            .collect();
        if !self.entries.iter().any(|entry| &*entry.key == key) {
            return Ok(None);
        }

        let root_span = self.tree.root().span().clone();
        let state = self.tree.root().parsing_state().clone();
        let sep_source: Option<Arc<Source<L::SourceOrigin>>> = (!sep.is_empty()).then(|| {
            Arc::new(Source::synthesized(sep, "keyval combined-value separator", root_span.clone()))
        });

        let mut builder = NodeTreeBuilder::new();
        let mut children = Vec::new();
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                if let Some(sep_source) = &sep_source {
                    let kind = NodeKind::chars(TextContent::Owned(Box::from(sep)));
                    let span = SourceSpan::entire(sep_source);
                    let ext =
                        L::make_node_ext(&kind, &span, &state, builder.staged_children(&[]))?;
                    children.push(builder.add(kind, span, state.clone(), Vec::new(), ext, ())?);
                }
            }
            for node in value.iter() {
                children.push(copy_subtree_into(&mut builder, node, &mut |_| ())?);
            }
        }
        let kind = NodeKind::list();
        let ext =
            L::make_node_ext(&kind, &root_span, &state, builder.staged_children(&children))?;
        let root = builder.add(kind, root_span, state, children, ext, ())?;
        Ok(Some(builder.finish(root)?))
    }

    /// Returns the tree the values are stored in: a root `List` with one `List` child
    /// per entry that has a value.
    ///
    /// It is a derived tree, so its sibling spans do not tile their parent's interior
    /// (module docs).
    pub fn tree(&self) -> &NodeTree<L, B> {
        &self.tree
    }

    /// Consumes this value and returns the tree the values are stored in (see
    /// [`tree`](Self::tree)).
    ///
    /// The keys are dropped along with the entry table, so read whichever ones are
    /// needed first.
    pub fn into_tree(self) -> NodeTree<L, B> {
        self.tree
    }

    fn view<'k>(&'k self, entry: &'k KeyValEntryData) -> KeyValEntry<'k, L, B> {
        KeyValEntry {
            key: &entry.key,
            value: entry.value.map(|id| self.tree.node(id).children()),
        }
    }
}

impl<L: Lang, B> fmt::Debug for KeyVals<L, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for entry in &self.entries {
            map.entry(&&*entry.key, &entry.value);
        }
        map.finish()
    }
}

/// One entry of a [`KeyVals`]: its key and, when it has one, its value nodes.
///
/// Obtained from [`KeyVals::get`], [`KeyVals::keyval`], or [`KeyVals::iter`].
pub struct KeyValEntry<'k, L: Lang, B = ()> {
    key: &'k str,
    value: Option<NodeSlice<'k, L, B>>,
}

impl<'k, L: Lang, B> KeyValEntry<'k, L, B> {
    /// Returns the key.
    ///
    /// [`parse_keyval`] trims whitespace off it; for the run readers it is the
    /// embellishment marker or the field's command name.
    pub fn key(&self) -> &'k str {
        self.key
    }

    /// Returns the value nodes exactly as recorded, or `None` when the entry has no
    /// value at all.
    ///
    /// The two are different: for [`parse_keyval`], `None` is a bare `key` written
    /// without `=`, while an empty slice is `key=` with an explicitly empty value.
    /// [`value_content`](Self::value_content) applies the usual convention of
    /// unwrapping a lone group.
    pub fn value(&self) -> Option<NodeSlice<'k, L, B>> {
        self.value
    }

    /// Returns the value with LaTeX's usual keyval convention applied: when the value
    /// is exactly one group node, as in `legend={a,b}`, its contents; otherwise the
    /// value unchanged.
    ///
    /// This is pylatexenc's `extract_value_group_contents=True`, offered as an
    /// accessor rather than as a setting fixed when the content was read;
    /// [`value`](Self::value) always reports the shape as recorded.
    pub fn value_content(&self) -> Option<NodeSlice<'k, L, B>> {
        let value = self.value?;
        if value.len() == 1 {
            let node = value.first().expect("len 1");
            if node.is_group() {
                return Some(node.children());
            }
        }
        Some(value)
    }
}

impl<L: Lang, B> Clone for KeyValEntry<'_, L, B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: Lang, B> Copy for KeyValEntry<'_, L, B> {}

impl<L: Lang, B> fmt::Debug for KeyValEntry<'_, L, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyValEntry")
            .field("key", &self.key)
            .field("value", &self.value)
            .finish()
    }
}

// --- keyvals_argument / parsed_keyvals --------------------------------------------------
//
// The readers of the tree that `KeyValsArgumentParser` records
// ([§dd-dr:keyvals-tree-shape]). `parsed_keyvals` checks the structure once. `ParsedKeyVals`
// keeps only the list node and finds its entries again on every call, so that it can be
// `Copy`.

/// What a key-value argument holds: a list of entries, or a plain value.
///
/// Returned by [`keyvals_argument`]. Only an argument whose parser accepts the plain form
/// ([`with_plain_form`](crate::core::constructs::KeyValsArgumentParser::with_plain_form))
/// can be a plain value.
pub enum KeyValsArgument<'t, L: Lang, A = ()> {
    /// The argument is a plain value, as in `\item[My tag]`: its content nodes, as
    /// [`NodeRef::argument_content_nodes`] returns them.
    Plain(NodeSlice<'t, L, A>),
    /// The argument is a list, as in `\item[tag=x, draft]`.
    List(ParsedKeyVals<'t, L, A>),
}

impl<L: Lang, A> Clone for KeyValsArgument<'_, L, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: Lang, A> Copy for KeyValsArgument<'_, L, A> {}

impl<L: Lang, A> fmt::Debug for KeyValsArgument<'_, L, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyValsArgument::Plain(content) => f.debug_tuple("Plain").field(content).finish(),
            KeyValsArgument::List(list) => f.debug_tuple("List").field(list).finish(),
        }
    }
}

/// Reads argument `index` of the callable `node`, an argument parsed by
/// [`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser).
///
/// The result is a view: it holds the nodes of the tree of `node`, and nothing is copied. It
/// is `None` if no key-value argument was written, which is the case
///
/// - if the argument is absent, or
/// - if the argument is provided, but its content is empty and not inside a group. A
///   `KeyValsArgumentParser` always requires delimiters, so there is no list and no plain
///   value here.
///
/// The value of an entry is an argument, too. If its parser is a `KeyValsArgumentParser`,
/// this function reads it in the same way, from the node of the value; see
/// [`ParsedKeyValValue`]. The second case above is that of a value whose parser found
/// nothing. If the value of `style` is an optional list, then `[style=]` has a provided value
/// with empty content, and the result for this value is `None`. For `[style={}]`, it is a list
/// without entries.
///
/// ```
/// use std::sync::Arc;
/// use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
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
/// let options = KeyValsArgumentParser::any_of(
///     [pair("[", "]")],
///     KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")])),
/// )
/// .optional()
/// .with_plain_form(None)
/// .with_standalone_arguments_form(standalone_arguments_form());
///
/// let mut package: Package<Latexlike> = Package::new("mydefs");
/// package.insert(
///     CallableType::Macro,
///     "item",
///     Arc::new(MacroSpec::new(vec![Arc::new(ArgumentSpec::new(options, "options"))])),
/// );
/// let language: Language<Latexlike> = Language::new(
///     LatexlikeDriver::new(Recovery::Strict),
///     ParsingState::lang_initial_with_packages([package]).expect("seed state"),
/// );
///
/// let result = language.parse(r"\item[tag = {A, B}, draft]").unwrap();
/// let item = result.tree.root().child(0).unwrap();
/// let Some(KeyValsArgument::List(list)) = extract::keyvals_argument(item, 0).unwrap() else {
///     panic!("this argument is a list")
/// };
/// assert_eq!(list.len(), 2);
/// let tag = list.get("tag").unwrap().value().unwrap();
/// assert_eq!(extract::content_as_chars(tag.content().unwrap()).unwrap(), "A, B");
/// // A bare key is an entry without a value.
/// assert!(list.get("draft").unwrap().value().is_none());
///
/// let result = language.parse(r"\item[My tag]").unwrap();
/// let item = result.tree.root().child(0).unwrap();
/// let Some(KeyValsArgument::Plain(content)) = extract::keyvals_argument(item, 0).unwrap() else {
///     panic!("this argument is a plain value")
/// };
/// assert_eq!(extract::content_as_chars(content).unwrap(), "My tag");
/// ```
///
/// # How the two forms are told apart
///
/// The content of both is the children of a group
/// ([`ChildRegion::content_parent`](crate::core::node::ChildRegion::content_parent)), and the
/// class of this group ([`NodeRef::group_type`]) decides:
///
/// - The group of a **list** has no class. The list is then read by [`parsed_keyvals`].
/// - The group of a **plain value** has a class.
///
/// The group of a list is always read as a whole: if the content of the argument is only a
/// part of its children, as another argument parser or a [`transform`](crate::transform) pass
/// can record it, the result still has all entries of the group.
///
/// # Arguments of other parsers
///
/// Use this function only for an argument that a `KeyValsArgumentParser` read. The tree does
/// not record which parser read an argument, and the group of a plain value is an ordinary
/// group. An argument of another parser is therefore returned as a plain value if its content
/// is the children of a group with a class. The `{…}` argument of a
/// [`GroupArgumentParser`](crate::core::constructs::GroupArgumentParser) is an example. It is
/// a plain value even if it contains separators: this function does not split content. See
/// [`parse_keyval`] for that.
///
/// An argument with content that is not inside a group is an error: a single token, as in
/// `\frac 1 2`, or a group that is itself the content, as
/// [`ExpressionParser`](crate::core::constructs::ExpressionParser) records it. A value of a
/// key-value list that the default value parser reads without delimiters, as in `[key=x]`, is
/// an example, too. If that value is empty, as in `[key=]`, the result is `None`.
///
/// # Errors
///
/// [`ExtractError::NotACallable`] and [`ExtractError::ArgumentIndexOutOfRange`] if there
/// is no such argument.
///
/// [`ExtractError::UnexpectedContent`] if there is content and it is not inside a group. The
/// error names the first content node. If the content is a list, also every error of
/// [`parsed_keyvals`].
pub fn keyvals_argument<'t, L: Lang, A>(
    node: NodeRef<'t, L, A>,
    index: usize,
) -> Result<Option<KeyValsArgument<'t, L, A>>, ExtractError> {
    let arguments = node.arguments().ok_or(ExtractError::NotACallable { node: node.id() })?;
    let argument = arguments.get(index).ok_or(ExtractError::ArgumentIndexOutOfRange {
        node: node.id(),
        index,
        count: arguments.len(),
    })?;
    let (Some(region), Some(content)) = (&argument.region, node.argument_content_nodes(index))
    else {
        return Ok(None);
    };
    match node.tree().get(region.content_parent()).filter(|parent| parent.is_group()) {
        Some(parent) if parent.group_type().is_some() => {
            Ok(Some(KeyValsArgument::Plain(content)))
        }
        Some(list) => Ok(Some(KeyValsArgument::List(parsed_keyvals(list)?))),
        None => match content.first() {
            Some(first) => Err(ExtractError::UnexpectedContent { node: first.id() }),
            None => Ok(None),
        },
    }
}

/// Reads the group node of a key-value list that
/// [`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser) recorded.
///
/// This is the function for a program that already holds a node and knows that it is a list.
/// To read an argument of a callable, or the value of an entry, use [`keyvals_argument`]
/// instead: it finds this node, and it also handles an absent argument and a plain value.
///
/// ```
/// # use std::sync::Arc;
/// # use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
/// # use techy::core::specs::{ArgumentSpec, Package};
/// # use techy::core::{Language, ParsingState};
/// # use techy::error::Recovery;
/// # use techy::extract;
/// # use techy::latexlike::{
/// #     standalone_arguments_form, CallableType, GroupType, Latexlike, LatexlikeDriver,
/// #     MacroSpec,
/// # };
/// # let options = KeyValsArgumentParser::new(
/// #     GroupType::Content,
/// #     KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content)),
/// # )
/// # .with_standalone_arguments_form(standalone_arguments_form());
/// # let mut package: Package<Latexlike> = Package::new("mydefs");
/// # package.insert(
/// #     CallableType::Macro,
/// #     "plot",
/// #     Arc::new(MacroSpec::new(vec![Arc::new(ArgumentSpec::new(options, "options"))])),
/// # );
/// # let language: Language<Latexlike> = Language::new(
/// #     LatexlikeDriver::new(Recovery::Strict),
/// #     ParsingState::lang_initial_with_packages([package]).expect("seed state"),
/// # );
/// // The argument of `\plot` is a list without the plain form.
/// let result = language.parse(r"\plot{color=red, draft}").unwrap();
/// let plot = result.tree.root().child(0).unwrap();
/// let group = plot.child(0).unwrap();
/// assert!(group.group_type().is_none());
/// let list = extract::parsed_keyvals(group).unwrap();
/// assert_eq!(list.len(), 2);
/// assert_eq!(list.entry(1).unwrap().key().unwrap(), "draft");
/// ```
///
/// # What is a list
///
/// The function checks the nodes of the list and of its entries, and nothing below them.
/// It reads what the nodes record and never where they stand in the source, so it also
/// accepts a list that a [`transform`](crate::transform) pass has changed. *Noise* below is a
/// comment or characters that are all whitespace.
///
/// - **The list** is a group without a class ([`NodeRef::group_type`]). Its delimiters are not
///   checked. Every child must be an entry group.
/// - **An entry group** is a group without a class and with an empty opening delimiter. Its
///   closing delimiter, the separator, can be anything. Apart from noise, its first node must
///   be the key. An entry group that holds nothing but noise is accepted and is not an entry:
///   there is one between the commas of `[a,,b]`.
/// - **The key** is a group without a class and with empty delimiters.
/// - **The value** is the next node after the key, apart from noise: a callable node whose
///   spec is a [`StandaloneArgumentsSpec`] and which records one argument. Without such a
///   node, the entry is a bare key. Whatever follows the value is not checked: in a tolerant
///   parse, it is the content that was reported as
///   [`UnexpectedContentAfterValue`](crate::core::constructs::UnexpectedContentAfterValue).
///
/// The nodes of a key or a value can be of any kind and number.
///
/// An ordinary group, such as `{a}` or the group of a plain value, has a class and is refused,
/// whatever it contains. An entry, a key or a value of a list is no list by these rules, nor
/// is a group that
/// [`EmbellishmentsArgumentParser`](crate::core::constructs::EmbellishmentsArgumentParser)
/// records without a class. There is one exception: a group without a class is accepted, as a
/// list without entries, if it has no children, or if all its children are entry groups
/// without a key. The node of an empty key is an example, and so is an entry whose key has
/// lost its nodes in a `transform` pass.
///
/// # Errors
///
/// [`ExtractError::UnexpectedContent`] for the first node that breaks these rules, in the
/// order of the source: `list` itself, a child of the list, or a child of an entry group. A
/// key without text is not an error here; [`ParsedKeyValEntry::key`] reports it.
pub fn parsed_keyvals<'t, L: Lang, A>(
    list: NodeRef<'t, L, A>,
) -> Result<ParsedKeyVals<'t, L, A>, ExtractError> {
    if !is_classless_group(&list) {
        return Err(ExtractError::UnexpectedContent { node: list.id() });
    }
    for child in list.children() {
        read_entry(child)?;
    }
    Ok(ParsedKeyVals { list })
}

/// Whether `node` is a group without a class.
fn is_classless_group<L: Lang, A>(node: &NodeRef<'_, L, A>) -> bool {
    node.is_group() && node.group_type().is_none()
}

/// Reads one entry group of a list, and checks it (the rules of [`parsed_keyvals`]). `None`
/// for an entry group that holds nothing but noise.
fn read_entry<L: Lang, A>(
    node: NodeRef<'_, L, A>,
) -> Result<Option<ParsedKeyValEntry<'_, L, A>>, ExtractError> {
    let unexpected = |node: NodeRef<'_, L, A>| ExtractError::UnexpectedContent { node: node.id() };
    let opens_empty = node.group_delimiters().is_some_and(|(open, _)| open.is_empty());
    if !is_classless_group(&node) || !opens_empty {
        return Err(unexpected(node));
    }
    let mut nodes = node.children().iter().filter(|child| !is_run_noise(child));
    let Some(key) = nodes.next() else { return Ok(None) };
    if !is_classless_group(&key) || key.group_delimiters() != Some(("", "")) {
        return Err(unexpected(key));
    }
    let value = match nodes.next() {
        Some(node) => {
            let argument = standalone_argument(&node).ok_or_else(|| unexpected(node))?;
            Some(ParsedKeyValValue { node, argument })
        }
        None => None,
    };
    Ok(Some(ParsedKeyValEntry { node, key, value }))
}

/// The argument of a node that records one argument on its own; `None` for any other node.
fn standalone_argument<'t, L: Lang, A>(
    node: &NodeRef<'t, L, A>,
) -> Option<&'t ParsedArgument<L>> {
    let spec: &dyn Any = &**node.spec()?;
    if !spec.is::<StandaloneArgumentsSpec<L>>() {
        return None;
    }
    match node.arguments()?.arguments.as_slice() {
        [argument] => Some(argument),
        _ => None,
    }
}

/// A key-value list in a parsed tree: a view of its entries, returned by
/// [`parsed_keyvals`] and [`keyvals_argument`].
///
/// The entries are in source order with duplicate keys preserved, reachable by position
/// with [`entry`](Self::entry), in order with [`iter`](Self::iter), and by name with
/// [`get`](Self::get), which answers with the last entry of that name.
///
/// The view is `Copy` and borrows the tree. Unlike a [`KeyVals`], it holds no nodes of its
/// own: every node reached through it is a node of the tree that was read. Each call goes
/// through the children of the list, so use `iter` rather than `entry` in a loop.
pub struct ParsedKeyVals<'t, L: Lang, A = ()> {
    /// Checked by [`parsed_keyvals`]: every child is an entry group.
    list: NodeRef<'t, L, A>,
}

impl<'t, L: Lang, A> ParsedKeyVals<'t, L, A> {
    /// Returns the group node of the list, with the delimiters of the argument. The group has
    /// no class. Its children are the nodes of the entries, and a group without a key for every
    /// part of the list that holds nothing but whitespace and comments, or nothing at all, as
    /// in `[a, ,b]` and `[,a]`. After the last separator, there is such a group only if
    /// something stands there.
    pub fn list(&self) -> NodeRef<'t, L, A> {
        self.list
    }

    /// Returns the number of entries, counting duplicate keys separately.
    pub fn len(&self) -> usize {
        self.entries().count()
    }

    /// Returns whether there are no entries at all.
    pub fn is_empty(&self) -> bool {
        self.entries().next().is_none()
    }

    /// Returns entry `i`, counting from `0` in source order, or `None` if there is no such
    /// entry.
    pub fn entry(&self, i: usize) -> Option<ParsedKeyValEntry<'t, L, A>> {
        self.entries().nth(i)
    }

    /// Returns the entries in source order, duplicate keys included.
    pub fn iter(&self) -> impl Iterator<Item = ParsedKeyValEntry<'t, L, A>> {
        self.entries()
    }

    /// Returns the **last** entry whose key text is `key`, or `None` if there is none.
    ///
    /// The last one is the value in effect under LaTeX's keyval override behavior. Earlier
    /// occurrences of the same key are still reachable through [`iter`](Self::iter).
    ///
    /// `key` is compared with [`ParsedKeyValEntry::key`] as it is, without trimming either.
    /// An entry whose key has no text is skipped.
    pub fn get(&self, key: &str) -> Option<ParsedKeyValEntry<'t, L, A>> {
        self.entries().rev().find(|entry| entry.key().is_ok_and(|text| text == key))
    }

    fn entries(&self) -> impl DoubleEndedIterator<Item = ParsedKeyValEntry<'t, L, A>> {
        // `parsed_keyvals` has read every child without an error.
        self.list.children().iter().filter_map(|child| read_entry(child).ok().flatten())
    }
}

impl<L: Lang, A> Clone for ParsedKeyVals<'_, L, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: Lang, A> Copy for ParsedKeyVals<'_, L, A> {}

impl<L: Lang, A> fmt::Debug for ParsedKeyVals<'_, L, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.entries()).finish()
    }
}

/// One entry of a [`ParsedKeyVals`]: its key and, when it has one, its value.
///
/// Obtained from [`ParsedKeyVals::get`], [`ParsedKeyVals::entry`], or
/// [`ParsedKeyVals::iter`].
pub struct ParsedKeyValEntry<'t, L: Lang, A = ()> {
    node: NodeRef<'t, L, A>,
    key: NodeRef<'t, L, A>,
    value: Option<ParsedKeyValValue<'t, L, A>>,
}

impl<'t, L: Lang, A> ParsedKeyValEntry<'t, L, A> {
    /// Returns the group node of the entry. Its children are the key and the value, with the
    /// whitespace and comments around them.
    ///
    /// The span of the node is everything between two entry separators and the second
    /// separator, which is the closing delimiter of the group: for the first entry of
    /// `[a=1 , b]`, it is `a=1 ,`. For the text without the separator, take the spans of the
    /// key and the value.
    pub fn node(&self) -> NodeRef<'t, L, A> {
        self.node
    }

    /// Returns the group node of the key. Every entry has one, with no children if the key
    /// is empty.
    pub fn key_node(&self) -> NodeRef<'t, L, A> {
        self.key
    }

    /// Returns the nodes of the key: the children of [`key_node`](Self::key_node).
    pub fn key_nodes(&self) -> NodeSlice<'t, L, A> {
        self.key.children()
    }

    /// Returns the text of the key, by the rule of [`content_as_chars`]: comments and the
    /// delimiters of groups are left out, so the key text of `{title}=x` is `title`.
    ///
    /// The text is not trimmed. By default the parser leaves the whitespace around a key
    /// out of the key
    /// ([`trim_key_whitespace`](crate::core::constructs::KeyValsSyntax::trim_key_whitespace)).
    /// The text is allocated only if the key consists of several pieces.
    ///
    /// # Errors
    ///
    /// [`ExtractError::NonCharsContent`] if the key contains a callable, and so has no
    /// text. The other entries of the list, and the value of this one, can be read all the
    /// same.
    pub fn key(&self) -> Result<Cow<'t, str>, ExtractError> {
        content_as_chars(self.key_nodes())
    }

    /// Returns the value, or `None` for a bare key.
    ///
    /// `draft` is a bare key. `draft=` has a value with empty content.
    pub fn value(&self) -> Option<ParsedKeyValValue<'t, L, A>> {
        self.value
    }
}

impl<L: Lang, A> Clone for ParsedKeyValEntry<'_, L, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: Lang, A> Copy for ParsedKeyValEntry<'_, L, A> {}

impl<L: Lang, A> fmt::Debug for ParsedKeyValEntry<'_, L, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedKeyValEntry")
            .field("key", &self.key())
            .field("value", &self.value)
            .finish()
    }
}

/// The value of a [`ParsedKeyValEntry`]: an argument that the value parser of the key
/// read, with everything that a parsed argument records.
///
/// An entry has a value exactly if a key-value separator follows its key
/// ([`ParsedKeyValEntry::value`]). In a parsed tree, the node of a value always records its
/// argument as provided: if the parser of the value found nothing, the content is empty.
/// Only a tree that was built or changed afterwards can record the argument as absent, and
/// [`nodes`](Self::nodes), [`content`](Self::content) and [`ext`](Self::ext) return `None`
/// then.
///
/// If the parser of the value is itself a
/// [`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser), pass
/// [`node`](Self::node) to [`keyvals_argument`], with the index `0`. The result is a list, or a
/// plain value if that parser accepts the plain form. If that parser found no argument, for
/// instance after `style=` with nothing behind it, the content of the value is empty, and
/// `keyvals_argument` returns `None`.
///
/// ```
/// # use std::sync::Arc;
/// # use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
/// # use techy::core::specs::{ArgumentSpec, Package};
/// # use techy::core::{Language, ParsingState};
/// # use techy::error::Recovery;
/// # use techy::extract::{self, KeyValsArgument};
/// # use techy::latexlike::{
/// #     standalone_arguments_form, CallableType, GroupType, Latexlike, LatexlikeDriver,
/// #     MacroSpec,
/// # };
/// # let list = || {
/// #     KeyValsArgumentParser::new(
/// #         GroupType::Content,
/// #         KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content)),
/// #     )
/// #     .with_standalone_arguments_form(standalone_arguments_form())
/// # };
/// # let options = list().with_key("style", Arc::new(ArgumentSpec::new(list(), "style")));
/// # let mut package: Package<Latexlike> = Package::new("mydefs");
/// # package.insert(
/// #     CallableType::Macro,
/// #     "plot",
/// #     Arc::new(MacroSpec::new(vec![Arc::new(ArgumentSpec::new(options, "options"))])),
/// # );
/// # let language: Language<Latexlike> = Language::new(
/// #     LatexlikeDriver::new(Recovery::Strict),
/// #     ParsingState::lang_initial_with_packages([package]).expect("seed state"),
/// # );
/// // The parser of the key `style` is a `KeyValsArgumentParser`, too.
/// let result = language.parse(r"\plot{style={color=red, width=2}, draft}").unwrap();
/// let plot = result.tree.root().child(0).unwrap();
/// let Some(KeyValsArgument::List(options)) = extract::keyvals_argument(plot, 0).unwrap() else {
///     panic!("this argument is a list")
/// };
/// let style = options.get("style").unwrap().value().unwrap();
/// let Some(KeyValsArgument::List(style)) = extract::keyvals_argument(style.node(), 0).unwrap()
/// else {
///     panic!("this value is a list")
/// };
/// let color = style.get("color").unwrap().value().unwrap();
/// assert_eq!(extract::content_as_chars(color.content().unwrap()).unwrap(), "red");
/// ```
pub struct ParsedKeyValValue<'t, L: Lang, A = ()> {
    node: NodeRef<'t, L, A>,
    argument: &'t ParsedArgument<L>,
}

impl<'t, L: Lang, A> ParsedKeyValValue<'t, L, A> {
    /// Returns the node of the value: a callable node with an empty name and a
    /// [`StandaloneArgumentsSpec`], whose argument `0` is the value.
    ///
    /// The span of the node begins right after the key and includes the key-value separator:
    /// for `[a = 1]`, it is ` = 1`. The span of the [`content`](Self::content) does not. In a
    /// language without span tiling ([`Lang::OBEYS_SPAN_TILING`]), it begins at the separator.
    pub fn node(&self) -> NodeRef<'t, L, A> {
        self.node
    }

    /// Returns the argument spec that the value was parsed against.
    pub fn spec(&self) -> &'t Arc<ArgumentSpec<L>> {
        &self.argument.spec
    }

    /// Returns all nodes of the value: the key-value separator, delimiters, and the
    /// whitespace and comments around them, included. `None` only if the node records its
    /// argument as absent (see the type documentation).
    pub fn nodes(&self) -> Option<NodeSlice<'t, L, A>> {
        self.node.argument_nodes(0)
    }

    /// Returns the content nodes that the value parser designated, for instance the
    /// children of the group for `key={a, b}`. `None` only if the node records its argument
    /// as absent (see the type documentation).
    pub fn content(&self) -> Option<NodeSlice<'t, L, A>> {
        self.node.argument_content_nodes(0)
    }

    /// Returns the extension data of the argument ([`ParsedArgument::ext`]). `None` only if
    /// the node records its argument as absent (see the type documentation).
    pub fn ext(&self) -> Option<&'t ArgumentExt<L>> {
        self.argument.ext.as_ref()
    }
}

impl<L: Lang, A> Clone for ParsedKeyValValue<'_, L, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: Lang, A> Copy for ParsedKeyValValue<'_, L, A> {}

impl<L: Lang, A> fmt::Debug for ParsedKeyValValue<'_, L, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedKeyValValue")
            .field("node", &self.node)
            .field("content", &self.content())
            .finish()
    }
}

#[cfg(test)]
// The owned-content fixture mints node extensions through `Lang::make_node_ext` and
// hands the result to `NodeTreeBuilder::add`, the way the parser does. `Latexlike`'s
// extension type happens to be `()` today, which makes that binding unit-valued;
// keeping it spelled out is what keeps the fixture honest if the type changes.
#[allow(clippy::let_unit_value)]
mod tests {
    use super::*;
    use crate::constructs::{
        EmbellishmentsArgumentParser, ExpressionParser, GroupArgumentParser,
        KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup, MarkerArgumentParser,
        OptionalGroupArgumentParser, TerminatedArgumentParser,
    };
    use crate::engine::Language;
    use crate::error::Recovery;
    use crate::latexlike::{
        standalone_arguments_form, CallableType, GroupType, Latexlike, MacroSpec,
    };
    use crate::node::{validate_tree, ContentNodes, GroupData, NodeTree};
    use crate::spec::ArgumentParser;
    use crate::token::GroupRule;
    use crate::transform::{Restage, RestageContext, RestagedArgument, TreeRestager};

    /// Parse `input` with the latexlike preset plus the minilatex package (strict;
    /// minilatex supplies the typography specials these tests lean on — the seed
    /// itself defines only `\begin`/`\end`).
    fn parse(input: &str) -> NodeTree<Latexlike> {
        use crate::latexlike::minidefs::minilatex_package;
        use crate::latexlike::LatexlikeDriver;
        use crate::state::ParsingState;
        let language: Language<Latexlike> = Language::new(
            LatexlikeDriver::new(Recovery::Strict),
            ParsingState::lang_initial_with_packages([minilatex_package()]).expect("seed state"),
        );
        let result = language.parse(input).expect("test inputs parse cleanly");
        assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
        result.tree
    }

    fn texts(slice: NodeSlice<'_, Latexlike>) -> Vec<String> {
        slice.iter().map(|node| node.span_content().into()).collect()
    }

    // --- owned-content input (the transform-created / non-tiled-parse shape) ----------
    //
    // Every helper must answer as documented when chars content is **owned** rather
    // than span-backed: that is what a transform pass stages, and what a parse of a
    // language with `Lang::OBEYS_SPAN_TILING = false` records for multi-token content.

    /// One child of the [`owned_tree`] fixture.
    enum Part<'t> {
        /// A chars node carrying owned text — its span points at the fixture's stub
        /// source, which spells something else.
        Owned(&'t str),
        /// A parsed subtree, copied in with its own spans and payloads.
        Copied(NodeRef<'t, Latexlike>),
    }

    /// A hand-built tree in the shape a transform pass — or a parse of a language
    /// with `Lang::OBEYS_SPAN_TILING = false` — produces: the chars nodes hold owned
    /// text, and their spans are provenance coordinates that do **not** spell that
    /// text out (the stub source reads `<generated>`), so a helper that reads content
    /// through a span cannot pass here by accident.
    fn owned_tree(parts: &[Part<'_>]) -> NodeTree<Latexlike> {
        use crate::state::ParsingState;
        let source: Arc<Source> = Arc::new(Source::new("<generated>"));
        let span = SourceSpan::new(&source, 0..source.content().len());
        let state = Arc::new(ParsingState::<Latexlike>::lang_initial().expect("seed state"));

        let mut builder: NodeTreeBuilder<Latexlike> = NodeTreeBuilder::new();
        let mut children = Vec::new();
        for part in parts {
            children.push(match part {
                Part::Owned(text) => {
                    let kind = NodeKind::chars(TextContent::Owned((*text).into()));
                    let ext = <Latexlike as Lang>::make_node_ext(
                        &kind,
                        &span,
                        &state,
                        builder.staged_children(&[]),
                    )
                    .expect("mint node ext");
                    builder
                        .add(kind, span.clone(), state.clone(), Vec::new(), ext, ())
                        .expect("stage an owned chars node")
                }
                Part::Copied(node) => copy_subtree_into(&mut builder, *node, &mut |_| ())
                    .expect("copy a parsed subtree"),
            });
        }
        let kind = NodeKind::list();
        let ext =
            <Latexlike as Lang>::make_node_ext(&kind, &span, &state, builder.staged_children(&children))
                .expect("mint node ext");
        let root = builder.add(kind, span, state, children, ext, ()).expect("stage the root");
        builder.finish(root).expect("the fixture satisfies the all-trees law")
    }

    // --- content_as_chars -------------------------------------------------------------

    #[test]
    fn content_as_chars_single_chars_node_is_borrowed() {
        let tree = parse("my-label");
        let content = content_as_chars(tree.root().children()).unwrap();
        assert_eq!(content, "my-label");
        assert!(matches!(content, Cow::Borrowed(_)));
    }

    #[test]
    fn content_as_chars_recurses_groups_and_skips_comments() {
        // Group delimiters dropped, nested groups flattened (`\item[{*}]`-style
        // shapes), comments skipped (with their post-space indentation).
        let tree = parse("ab{cd{e}}f");
        assert_eq!(content_as_chars(tree.root().children()).unwrap(), "abcdef");

        let tree = parse("ab%c\ncd");
        let content = content_as_chars(tree.root().children()).unwrap();
        assert_eq!(content, "abcd");
        assert!(matches!(content, Cow::Owned(_)));

        let tree = parse("");
        assert_eq!(content_as_chars(tree.root().children()).unwrap(), "");
    }

    #[test]
    fn content_as_chars_reads_owned_chars_content() {
        // Content comes from the node's data; the span spells something else entirely.
        let tree = owned_tree(&[Part::Owned("my-label")]);
        let content = content_as_chars(tree.root().children()).unwrap();
        assert_eq!(content, "my-label");
        // Owned content is borrowed from the tree just like span-backed content: the
        // documented zero-copy answer for a single contiguous piece holds.
        assert!(matches!(content, Cow::Borrowed(_)));
        assert_eq!(tree.root().child(0).unwrap().span_content(), "<generated>");

        // Mixed input: owned chars around a copied group, whose interior flattens.
        let parsed = parse("{x,y}");
        let tree = owned_tree(&[
            Part::Owned("a"),
            Part::Copied(parsed.root().child(0).unwrap()),
            Part::Owned("b"),
        ]);
        assert_eq!(content_as_chars(tree.root().children()).unwrap(), "ax,yb");
    }

    #[test]
    fn content_as_chars_rejects_callables() {
        // `--` is a base-package typography specials — a Callable node.
        let tree = parse("a--b");
        let error = content_as_chars(tree.root().children()).unwrap_err();
        let ExtractError::NonCharsContent { node } = error else {
            panic!("expected NonCharsContent, got {error:?}");
        };
        assert!(tree.node(node).is_callable());
    }

    // --- split_at_chars ---------------------------------------------------------------

    #[test]
    fn split_at_chars_groups_protect_their_interior() {
        // pylatexenc's own docstring example (`\cite`-style argument content).
        let tree = parse("key1,key2,my{special,key},keyN");
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        assert_eq!(split.len(), 4);
        assert_eq!(texts(split.segment(0).unwrap()), ["key1"]);
        assert_eq!(texts(split.segment(1).unwrap()), ["key2"]);
        assert_eq!(texts(split.segment(2).unwrap()), ["my", "{special,key}"]);
        assert_eq!(texts(split.segment(3).unwrap()), ["keyN"]);
        // The protected group's interior is intact — one chars child, comma included.
        let group = split.segment(2).unwrap().get(1).unwrap();
        assert!(group.is_group());
        assert_eq!(content_as_chars(group.children()).unwrap(), "special,key");
        // segments() iterates the same views.
        assert_eq!(split.segments().count(), 4);
    }

    #[test]
    fn split_segments_carry_exact_spans() {
        let tree = parse("key1,my{a,b}tail");
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        assert_eq!(split.len(), 2);
        // Boundary partials are span-backed sub-spans into the *same* source.
        let seg0 = split.segment(0).unwrap();
        assert_eq!(seg0.span().unwrap().range(), 0..4);
        assert_eq!(seg0.source_text(), Some("key1"));
        let seg1 = split.segment(1).unwrap();
        assert_eq!(seg1.span().unwrap().range(), 5..16);
        assert_eq!(seg1.source_text(), Some("my{a,b}tail"));
        assert!(Arc::ptr_eq(
            seg1.span().unwrap().source(),
            tree.root().span().source()
        ));
    }

    #[test]
    fn split_at_chars_drops_empty_segments() {
        let tree = parse("a,,b");
        assert_eq!(split_at_chars_drop_annotations(tree.root().children(), ",").unwrap().len(), 2);
        let tree = parse(",a,");
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        assert_eq!(split.len(), 1);
        assert_eq!(texts(split.segment(0).unwrap()), ["a"]);
        let tree = parse(",,");
        assert!(split_at_chars_drop_annotations(tree.root().children(), ",").unwrap().is_empty());
    }

    #[test]
    fn split_at_chars_multi_char_separator_and_errors() {
        let tree = parse("a::b::c");
        let split = split_at_chars_drop_annotations(tree.root().children(), "::").unwrap();
        assert_eq!(split.len(), 3);
        assert_eq!(
            split.segments().map(|s| s.source_text().unwrap().to_string()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );

        assert_eq!(
            split_at_chars_drop_annotations(tree.root().children(), "").unwrap_err(),
            ExtractError::EmptySeparator
        );
    }

    #[test]
    fn split_of_empty_or_separator_free_input() {
        let tree = parse("");
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        assert!(split.is_empty());
        assert!(split.segment(0).is_none());

        // No separator at all: one segment, the whole run.
        let tree = parse("a{b}c");
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        assert_eq!(split.len(), 1);
        assert_eq!(split.segment(0).unwrap().source_text(), Some("a{b}c"));
    }

    #[test]
    fn split_segments_are_ordinary_node_lists() {
        // The 7.8 uniformity goal: a segment feeds every other helper.
        let tree = parse("a=1,b={x,y}");
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        let resplit = split_at_chars_drop_annotations(split.segment(0).unwrap(), "=").unwrap();
        assert_eq!(resplit.len(), 2);
        assert_eq!(content_as_chars(resplit.segment(1).unwrap()).unwrap(), "1");
        // Document-order traversal works on the derived tree too.
        assert!(split.tree().descendants().count() >= 4);
        // Copied nodes keep original spans; the derived tree is self-contained.
        let owned: NodeTree<Latexlike> = split.into_tree();
        assert_eq!(owned.root().child(1).unwrap().children().source_text(), Some("b={x,y}"));
    }

    #[test]
    fn split_partials_of_owned_content_keep_whole_node_provenance() {
        // Materialized trees have owned chars content: no byte mapping to subdivide, so
        // a boundary partial keeps the whole original node's span (documented).
        let tree = parse("ab,cd").materialize();
        let split = split_at_chars_drop_annotations(tree.root().children(), ",").unwrap();
        assert_eq!(split.len(), 2);
        let seg0 = split.segment(0).unwrap();
        assert_eq!(seg0.first().unwrap().chars(), Some("ab"));
        assert_eq!(seg0.span().unwrap().range(), 0..5); // whole "ab,cd" chars node span
    }

    #[test]
    fn split_at_chars_cuts_owned_content_and_keeps_node_provenance() {
        // "k1,my" + {x,y} + "tail,k3", with the chars content owned.
        let parsed = parse("{x,y}").materialize();
        let group = parsed.root().child(0).unwrap();
        let tree =
            owned_tree(&[Part::Owned("k1,my"), Part::Copied(group), Part::Owned("tail,k3")]);
        let split = split_at_chars(tree.root().children(), ",", |part| {
            part.partial_text().map(String::from)
        })
        .unwrap();
        assert_eq!(split.len(), 3);

        // The cut text comes from the owned content, and reaches the callback.
        assert_eq!(content_as_chars(split.segment(0).unwrap()).unwrap(), "k1");
        assert_eq!(content_as_chars(split.segment(1).unwrap()).unwrap(), "myx,ytail");
        assert_eq!(content_as_chars(split.segment(2).unwrap()).unwrap(), "k3");
        assert_eq!(
            *split.segment(0).unwrap().first().unwrap().annotation(),
            Some("k1".to_string())
        );

        // Provenance of a partial of owned content: the whole original node's span,
        // as documented — so the segment's coordinates cover the original node, and
        // its `source_text` is what those coordinates spell, not the segment's text.
        let seg0 = split.segment(0).unwrap();
        assert_eq!(seg0.first().unwrap().chars(), Some("k1"));
        assert_eq!(seg0.span().unwrap().range(), 0..11);
        assert_eq!(seg0.source_text(), Some("<generated>"));

        // A run mixing the stub source with the copied group's source has no
        // single-source covering span — the documented `None`.
        assert_eq!(split.segment(1).unwrap().span(), None);
        assert_eq!(split.segment(1).unwrap().source_text(), None);
    }

    // --- parse_keyval -----------------------------------------------------------------

    #[test]
    fn parse_keyval_entries_in_source_order() {
        let tree = parse("width=2cm,legend={a,b},draft,label=");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        assert_eq!(keyvals.len(), 4);

        let width = keyvals.keyval(0).unwrap();
        assert_eq!(width.key(), "width");
        assert_eq!(content_as_chars(width.value().unwrap()).unwrap(), "2cm");

        // Grouped values protect their commas; value() is raw, value_content() unwraps
        // the lone group (the documented keyval convention as an accessor, not a knob).
        let legend = keyvals.get("legend").unwrap();
        assert_eq!(texts(legend.value().unwrap()), ["{a,b}"]);
        assert_eq!(content_as_chars(legend.value_content().unwrap()).unwrap(), "a,b");
        assert_eq!(legend.value_content().unwrap().len(), 1); // the "a,b" chars node

        // `draft` (no `=`): no value. `label=` (explicit empty): empty value.
        assert!(keyvals.get("draft").unwrap().value().is_none());
        let label = keyvals.get("label").unwrap();
        assert!(label.value().unwrap().is_empty());
        assert!(keyvals.get("nonsense").is_none());
        assert_eq!(keyvals.keyval(4).map(|_| ()), None);
    }

    #[test]
    fn parse_keyval_trims_keys_and_flattens_grouped_keys() {
        let tree = parse(" spaced key = v ,{grouped}=w");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        assert_eq!(keyvals.keyval(0).unwrap().key(), "spaced key");
        // Values stay raw — leading whitespace node included.
        assert_eq!(content_as_chars(keyvals.keyval(0).unwrap().value().unwrap()).unwrap(), " v ");
        assert_eq!(keyvals.keyval(1).unwrap().key(), "grouped");
        // Only the *first* top-level `=` splits: later ones stay in the value.
        let tree = parse("a=b=c");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        assert_eq!(content_as_chars(keyvals.get("a").unwrap().value().unwrap()).unwrap(), "b=c");
    }

    #[test]
    fn parse_keyval_duplicates_last_wins_via_get() {
        let tree = parse("a=1,b=9,a=2");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        assert_eq!(keyvals.len(), 3); // duplicates preserved
        assert_eq!(content_as_chars(keyvals.get("a").unwrap().value().unwrap()).unwrap(), "2");
        assert_eq!(content_as_chars(keyvals.keyval(0).unwrap().value().unwrap()).unwrap(), "1");
        let keys: Vec<_> = keyvals.iter().map(|entry| entry.key().to_string()).collect();
        assert_eq!(keys, ["a", "b", "a"]);
    }

    #[test]
    fn parse_keyval_rejects_non_chars_keys() {
        let tree = parse("a--b=1");
        assert!(matches!(
            parse_keyval_drop_annotations(tree.root().children()),
            Err(ExtractError::NonCharsContent { .. })
        ));
    }

    #[test]
    fn get_combined_with_joins_all_occurrences() {
        let tree = parse("a=1,b=x,a={2,3}");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        let combined = keyvals.get_combined_with("a", ";").unwrap().unwrap();
        let run = combined.root().children();
        assert_eq!(run.len(), 3);
        assert_eq!(run.get(0).unwrap().chars(), Some("1"));
        assert_eq!(run.get(1).unwrap().chars(), Some(";")); // synthesized separator
        assert!(run.get(2).unwrap().is_group());
        assert_eq!(content_as_chars(run.get(2).unwrap().children()).unwrap(), "2,3");
        // The separator node's provenance is a synthesized source carrying `sep`.
        assert_eq!(run.get(1).unwrap().span_content(), ";");

        // Absent key: None. Valueless occurrences contribute nothing. Empty sep: no
        // separator nodes.
        assert!(keyvals.get_combined_with("zzz", ";").unwrap().is_none());
        let tree = parse("a,a=1");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        let combined = keyvals.get_combined_with("a", ";").unwrap().unwrap();
        assert_eq!(combined.root().children().len(), 1);
        let tree = parse("a=1,a=2");
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        let combined = keyvals.get_combined_with("a", "").unwrap().unwrap();
        assert_eq!(texts(combined.root().children()), ["1", "2"]);
    }

    #[test]
    fn keyval_reads_owned_content() {
        // "width=2cm,legend=" + {a,b} + ",draft", all chars content owned.
        let parsed = parse("{a,b}").materialize();
        let group = parsed.root().child(0).unwrap();
        let tree = owned_tree(&[
            Part::Owned("width=2cm, legend ="),
            Part::Copied(group),
            Part::Owned(",draft"),
        ]);
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        let keys: Vec<_> = keyvals.iter().map(|entry| entry.key().to_string()).collect();
        assert_eq!(keys, ["width", "legend", "draft"]);
        // Keys flatten and trim out of owned text; values keep their raw shape.
        assert_eq!(
            content_as_chars(keyvals.get("width").unwrap().value().unwrap()).unwrap(),
            "2cm"
        );
        // The lone-group value unwraps, and its (owned) interior flattens.
        assert_eq!(
            content_as_chars(keyvals.get("legend").unwrap().value_content().unwrap()).unwrap(),
            "a,b"
        );
        assert!(keyvals.get("draft").unwrap().value().is_none());

        // Combining occurrences copies owned values through unchanged.
        let tree = owned_tree(&[Part::Owned("a=1,a=2")]);
        let keyvals = parse_keyval_drop_annotations(tree.root().children()).unwrap();
        let combined = keyvals.get_combined_with("a", ";").unwrap().unwrap();
        assert_eq!(content_as_chars(combined.root().children()).unwrap(), "1;2");
    }

    // --- split_embellishments / split_tack_on_fields ------------------------------------
    // (The positive paths run end-to-end in the parser test modules,
    // `constructs::embellishments_parser` / `constructs::tack_on_parser`.)

    #[test]
    fn run_readers_skip_noise_and_reject_unexpected_content() {
        // Plain content is neither noise nor an entry of the expected shape.
        let tree = parse("a{b}");
        assert!(matches!(
            split_embellishments_drop_annotations(tree.root().children()),
            Err(ExtractError::UnexpectedContent { .. })
        ));
        assert!(matches!(
            split_tack_on_fields_drop_annotations(tree.root().children()),
            Err(ExtractError::UnexpectedContent { .. })
        ));

        // Empty input and pure noise (whitespace, comments) read as no entries.
        let tree = parse("");
        assert!(split_embellishments_drop_annotations(tree.root().children()).unwrap().is_empty());
        assert!(split_tack_on_fields_drop_annotations(tree.root().children()).unwrap().is_empty());
        let tree = parse(" %c\n ");
        assert!(split_embellishments_drop_annotations(tree.root().children()).unwrap().is_empty());
        assert!(split_tack_on_fields_drop_annotations(tree.root().children()).unwrap().is_empty());
    }

    #[test]
    fn run_readers_read_owned_content() {
        // Embellishments: the owned whitespace node is noise, the copied group is the
        // entry, and its owned content reads back through the value nodes.
        let parsed = parse("{p}").materialize();
        let group = parsed.root().child(0).unwrap();
        let tree = owned_tree(&[Part::Owned("   "), Part::Copied(group)]);
        let fields = split_embellishments_drop_annotations(tree.root().children()).unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields.keyval(0).unwrap().key(), "{");
        assert_eq!(
            content_as_chars(fields.keyval(0).unwrap().value().unwrap()).unwrap(),
            "p"
        );

        // Tack-on fields: the key is the recorded command name, the value the
        // argument's (owned) content.
        let parsed = parse("\\emph{x}").materialize();
        let emph = parsed.root().child(0).unwrap();
        let tree = owned_tree(&[Part::Owned(" "), Part::Copied(emph)]);
        let fields = split_tack_on_fields_drop_annotations(tree.root().children()).unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields.keyval(0).unwrap().key(), "emph");
        assert_eq!(
            content_as_chars(fields.keyval(0).unwrap().value().unwrap()).unwrap(),
            "x"
        );
    }

    // --- annotation minting (the producer triples) --------------------------------------

    #[test]
    fn split_at_chars_general_form_mints_from_part_facts() {
        // "ab,{c}d": segment 0 = partial "ab"; segment 1 = copied group + partial "d".
        let tree = parse("ab,{c}d");
        let chars_id = tree.root().child(0).unwrap().id();
        let group_id = tree.root().child(1).unwrap().id();

        #[derive(Clone, Debug, PartialEq, Eq)]
        struct Mint {
            original: Option<crate::node::NodeId>,
            partial: Option<String>,
            segment: Option<usize>,
        }
        let split = split_at_chars(tree.root().children(), ",", |part| Mint {
            original: part.original().map(|node| node.id()),
            partial: part.partial_text().map(String::from),
            segment: part.segment_index(),
        })
        .unwrap();

        // The root and the segment wrappers are synthesized: no original.
        let root = split.tree().root();
        assert_eq!(
            *root.annotation(),
            Mint { original: None, partial: None, segment: None }
        );
        assert_eq!(
            *root.child(0).unwrap().annotation(),
            Mint { original: None, partial: None, segment: Some(0) }
        );

        // Segment 0: the partial "ab", cut out of the input's first chars node.
        let ab = split.segment(0).unwrap().first().unwrap();
        assert_eq!(
            *ab.annotation(),
            Mint {
                original: Some(chars_id),
                partial: Some("ab".into()),
                segment: Some(0)
            }
        );

        // Segment 1: the copied group derives from the input group (not a
        // partial), its child from the inner chars node; then the partial "d".
        let seg1 = split.segment(1).unwrap();
        let group = seg1.get(0).unwrap();
        assert_eq!(
            *group.annotation(),
            Mint { original: Some(group_id), partial: None, segment: Some(1) }
        );
        assert!(group.annotation().partial.is_none());
        let inner = group.child(0).unwrap();
        assert_eq!(
            inner.annotation().original,
            Some(tree.root().child(1).unwrap().child(0).unwrap().id())
        );
        // "d" is its own chars node (runs break at the group): a whole copy,
        // not a partial.
        let d = seg1.get(1).unwrap();
        assert_eq!(d.annotation().partial, None);
        assert_eq!(d.annotation().original, Some(tree.root().child(2).unwrap().id()));
    }

    #[test]
    fn split_at_chars_keep_annotations_clones_through() {
        // Annotate the input first (A = u32: the node's own index), then split:
        // copies and partials keep their original's annotation, synthesized
        // wrappers get the default.
        let tree = parse("x,{y}").annotate(|node| node.id().index() as u32 + 100);
        let split = split_at_chars_keep_annotations(tree.root().children(), ",").unwrap();

        let x = split.segment(0).unwrap().first().unwrap();
        assert_eq!(*x.annotation(), *tree.root().child(0).unwrap().annotation());
        let group = split.segment(1).unwrap().first().unwrap();
        assert_eq!(*group.annotation(), *tree.root().child(1).unwrap().annotation());
        // Synthesized wrapper/root: A::default().
        assert_eq!(*split.tree().root().annotation(), 0);
        assert_eq!(*split.tree().root().child(0).unwrap().annotation(), 0);
    }

    #[test]
    fn producers_accept_any_input_annotation_type() {
        // Input genericity (T5-A8 rider): an annotated tree splits and re-splits.
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct Stage(&'static str);

        let tree = parse("a=1,b={x,y}").annotate(|_| Stage("analysis"));
        let keyvals = parse_keyval(tree.root().children(), |part| {
            (part.entry_index(), part.original().is_some())
        })
        .unwrap();
        assert_eq!(keyvals.len(), 2);
        // Entry 0's value nodes carry entry index 0; the value-list wrapper is
        // synthesized (original = false).
        let value = keyvals.keyval(0).unwrap().value().unwrap();
        assert_eq!(*value.first().unwrap().annotation(), (Some(0), true));
        let wrapper = value.first().unwrap().parent().unwrap();
        assert_eq!(*wrapper.annotation(), (Some(0), false));
        // Entry 1's grouped value carries entry index 1.
        let value1 = keyvals.get("b").unwrap().value().unwrap();
        assert_eq!(value1.first().unwrap().annotation().0, Some(1));

        // And the output composes into the next producer with its own A.
        let resplit =
            split_at_chars(value1.first().unwrap().children(), ",", |part| {
                part.original().map(|n| *n.annotation())
            })
            .unwrap();
        assert_eq!(resplit.len(), 2);
        assert_eq!(
            *resplit.segment(0).unwrap().first().unwrap().annotation(),
            Some((Some(1), true))
        );
    }

    #[test]
    fn keyval_partials_report_their_cut_text() {
        // parse_keyval cuts at `,` and `=`: the "a" key side is flattened (no
        // node), but the value partials mint with their cut text.
        let tree = parse("k=start,rest");
        let keyvals = parse_keyval(tree.root().children(), |part| {
            (part.is_partial(), part.partial_text().map(String::from))
        })
        .unwrap();
        let value = keyvals.get("k").unwrap().value().unwrap();
        assert_eq!(
            *value.first().unwrap().annotation(),
            (true, Some("start".to_string()))
        );
    }

    #[test]
    fn run_reader_triples_mint_annotations() {
        // split_embellishments: groups read as entries (marker = the opening
        // delimiter); their content copies mint with the entry index.
        let tree = parse("{p}{q}");
        let fields = split_embellishments(tree.root().children(), |part| {
            (part.entry_index(), part.original().is_some())
        })
        .unwrap();
        assert_eq!(fields.len(), 2);
        let q = fields.keyval(1).unwrap().value().unwrap();
        assert_eq!(*q.first().unwrap().annotation(), (Some(1), true));
        assert_eq!(*fields.tree().root().annotation(), (None, false));

        let kept = split_embellishments_keep_annotations(
            parse("{p}").annotate(|_| 7u32).root().children(),
        )
        .unwrap();
        assert_eq!(*kept.keyval(0).unwrap().value().unwrap().first().unwrap().annotation(), 7);

        // split_tack_on_fields: a zero-argument field records an entry with no
        // value; only the root is synthesized.
        let tree = parse(" -- ");
        let mut calls = 0usize;
        let fields = split_tack_on_fields(tree.root().children(), |part| {
            calls += 1;
            part.entry_index()
        })
        .unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields.keyval(0).unwrap().key(), "--");
        assert!(fields.keyval(0).unwrap().value().is_none());
        assert_eq!(calls, 1); // the root only
        assert_eq!(*fields.tree().root().annotation(), None);
        let kept =
            split_tack_on_fields_keep_annotations(tree.annotate(|_| 3u8).root().children())
                .unwrap();
        assert_eq!(*kept.tree().root().annotation(), 0); // synthesized root: default
    }

    #[test]
    fn helpers_compose_over_argument_content() {
        // The end-to-end shape the package exists for: a callable argument's content,
        // split and flattened — here via the environment name-group stand-in `{…}`.
        let tree = parse("{k1,k2{x,y},k3}");
        let group = tree.root().child(0).unwrap();
        let split = split_at_chars_drop_annotations(group.children(), ",").unwrap();
        assert_eq!(split.len(), 3);
        let keys: Vec<_> = split
            .segments()
            .map(|segment| content_as_chars(segment).map(|k| k.into_owned()))
            .collect::<Result<_, _>>()
            .unwrap();
        // The protected group's interior flattens comma included — the split never
        // entered it.
        assert_eq!(keys, ["k1", "k2x,y", "k3"]);
    }

    // --- keyvals_argument / parsed_keyvals ----------------------------------------------

    /// A list `[…]` with the plain form. The key `see` has a list `{…}` as its value, the
    /// key `star` an optional marker, and every other key the default value.
    fn keyvals_parser() -> KeyValsArgumentParser<Latexlike> {
        let rule = Arc::new(GroupRule {
            group_type: GroupType::Content,
            open: "[".into(),
            close: "]".into(),
        });
        let syntax = || KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content));
        let see = KeyValsArgumentParser::new(GroupType::Content, syntax())
            .with_standalone_arguments_form(standalone_arguments_form());
        KeyValsArgumentParser::any_of([rule], syntax())
            .optional()
            .with_plain_form(None)
            .with_standalone_arguments_form(standalone_arguments_form())
            .with_key("see", Arc::new(ArgumentSpec::new(see, "see")))
            .with_key("star", Arc::new(ArgumentSpec::new(MarkerArgumentParser::new("*"), "star")))
    }

    /// Parses `input`, in which `\kv` takes one argument read by `parser`, `\b` a mandatory
    /// argument, and `\n` none.
    fn parse_kv(
        parser: impl ArgumentParser<Latexlike> + 'static,
        recovery: Recovery,
        input: &str,
    ) -> NodeTree<Latexlike> {
        use crate::latexlike::LatexlikeDriver;
        use crate::scopes::Package;
        use crate::state::ParsingState;
        let mut package = Package::new("test");
        let argument = Arc::new(ArgumentSpec::new_unnamed(parser));
        package.insert(CallableType::Macro, "kv", Arc::new(MacroSpec::new(vec![argument])));
        package.define_macro("b", ["m"]).unwrap();
        package.define_macro("n", [""; 0]).unwrap();
        let language: Language<Latexlike> = Language::new(
            LatexlikeDriver::new(recovery),
            ParsingState::lang_initial_with_packages([package]).expect("seed state"),
        );
        let result = language.parse(input).expect("test inputs parse");
        assert_eq!(result.diagnostics.is_empty(), matches!(recovery, Recovery::Strict));
        result.tree
    }

    /// `\kv` + `input`, a strict parse with [`keyvals_parser`].
    fn kv(input: &str) -> NodeTree<Latexlike> {
        parse_kv(keyvals_parser(), Recovery::Strict, &format!(r"\kv{input}"))
    }

    /// The list that the first node of the tree has as its argument.
    fn list_of<A>(tree: &NodeTree<Latexlike, A>) -> ParsedKeyVals<'_, Latexlike, A> {
        match keyvals_argument(tree.root().child(0).unwrap(), 0) {
            Ok(Some(KeyValsArgument::List(list))) => list,
            _ => panic!("expected a list"),
        }
    }

    fn text<A>(nodes: Option<NodeSlice<'_, Latexlike, A>>) -> String {
        content_as_chars(nodes.expect("provided")).unwrap().into_owned()
    }

    /// The entries of a list as `key` or `key=content`.
    fn summary<A>(list: ParsedKeyVals<'_, Latexlike, A>) -> Vec<String> {
        list.iter()
            .map(|entry| match entry.value() {
                Some(value) => format!("{}={}", entry.key().unwrap(), text(value.content())),
                None => entry.key().unwrap().into_owned(),
            })
            .collect()
    }

    fn unexpected(node: NodeRef<'_, Latexlike>) -> ExtractError {
        ExtractError::UnexpectedContent { node: node.id() }
    }

    #[test]
    fn parsed_keyvals_gives_the_entries_in_order() {
        let tree = kv("[ a = 1 , b,, a={2,3}%c\n, {c}d = ]");
        let list = list_of(&tree);
        assert_eq!(summary(list), ["a=1", "b", "a=2,3", "cd="]);
        assert_eq!((list.len(), list.is_empty()), (4, false));
        assert_eq!(list.list().group_delimiters(), Some(("[", "]")));

        assert_eq!(list.entry(1).unwrap().key().unwrap(), "b");
        assert!(list.entry(4).is_none());
        // The last of two equal keys, by the exact text.
        assert_eq!(list.get("a").unwrap().node().id(), list.entry(2).unwrap().node().id());
        assert_eq!(list.get("cd").unwrap().key_nodes().len(), 2);
        assert!(list.get(" a").is_none());

        // A key in one piece is borrowed.
        assert!(matches!(list.entry(0).unwrap().key(), Ok(Cow::Borrowed("a"))));
        // The nodes are the document's own.
        let entry = list.entry(0).unwrap();
        assert_eq!(entry.node().parent().unwrap().id(), list.list().id());
        assert_eq!(entry.key_node().parent().unwrap().id(), entry.node().id());
        // An entry has everything up to its separator, a value the key-value separator.
        let spans: Vec<_> = list.iter().map(|entry| entry.node().span().content()).collect();
        assert_eq!(spans, [" a = 1 ,", " b,", " a={2,3}%c\n,", " {c}d = "]);
        let value = entry.value().unwrap();
        assert_eq!(value.node().span().content(), " = 1 ");
        assert_eq!(value.content().unwrap().source_text(), Some("1"));

        let tree = kv("[ , ]");
        assert!(list_of(&tree).is_empty());
        assert_eq!(list_of(&tree).len(), 0);
        assert!(list_of(&tree).get("").is_none());
    }

    #[test]
    fn parsed_keyvals_does_not_trim_keys() {
        let syntax = KeyValsSyntax {
            trim_key_whitespace: false,
            ..KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content))
        };
        let parser = KeyValsArgumentParser::new(GroupType::Content, syntax)
            .with_standalone_arguments_form(standalone_arguments_form());
        let tree = parse_kv(parser, Recovery::Strict, r"\kv{ a =1}");
        let list = list_of(&tree);
        assert_eq!(list.entry(0).unwrap().key().unwrap(), " a ");
        assert!(list.get(" a ").is_some());
        assert!(list.get("a").is_none());
    }

    #[test]
    fn a_key_without_text_does_not_disturb_the_other_entries() {
        let tree = kv(r"[a=1, x\n=2, \b{z}, a=3]");
        let list = list_of(&tree);
        assert_eq!(list.len(), 4);
        let entry = list.entry(1).unwrap();
        let callable = entry.key_nodes().get(1).unwrap();
        assert_eq!(entry.key(), Err(ExtractError::NonCharsContent { node: callable.id() }));
        assert_eq!(text(entry.value().unwrap().content()), "2");
        assert!(list.entry(2).unwrap().key().is_err());
        assert_eq!(text(list.get("a").unwrap().value().unwrap().content()), "3");
        assert!(list.get("x").is_none());
    }

    #[test]
    fn keyvals_argument_tells_the_two_forms_apart() {
        let tree = kv("[My tag]");
        let argument = keyvals_argument(tree.root().child(0).unwrap(), 0).unwrap();
        let Some(KeyValsArgument::Plain(content)) = argument else {
            panic!("expected a plain value, got {argument:?}")
        };
        assert_eq!(content.source_text(), Some("My tag"));

        let tree = kv("[]");
        let argument = keyvals_argument(tree.root().child(0).unwrap(), 0).unwrap();
        assert!(matches!(argument, Some(KeyValsArgument::Plain(content)) if content.is_empty()));

        // Whitespace before the argument is part of its region and not of the list.
        let tree = kv(" [My,tag]");
        assert_eq!(summary(list_of(&tree)), ["My", "tag"]);

        // An absent argument.
        let tree = kv(" x");
        assert!(keyvals_argument(tree.root().child(0).unwrap(), 0).unwrap().is_none());
    }

    #[test]
    fn keyvals_argument_reports_what_is_no_argument_of_this_kind() {
        let tree = kv("[a,b]x");
        let (call, chars) = (tree.root().child(0).unwrap(), tree.root().child(1).unwrap());
        assert_eq!(
            keyvals_argument(call, 1).unwrap_err(),
            ExtractError::ArgumentIndexOutOfRange { node: call.id(), index: 1, count: 1 }
        );
        let error = keyvals_argument(chars, 0).unwrap_err();
        assert_eq!(error, ExtractError::NotACallable { node: chars.id() });
        assert_eq!(error.to_string(), "Invalid node 2: the node is not a callable");

    }

    /// What [`keyvals_argument`] answers for the arguments of other parsers: a plain value
    /// where a group with a class holds the content, and otherwise an error.
    #[test]
    fn keyvals_argument_on_arguments_of_other_parsers() {
        let pair = |open: &str, close: &str| {
            let (open, close) = (open.into(), close.into());
            Arc::new(GroupRule { group_type: GroupType::Content, open, close })
        };
        let group = || GroupArgumentParser::new(GroupType::Content);
        let optional = || OptionalGroupArgumentParser::new(pair("[", "]"));
        let terminated = || TerminatedArgumentParser::new(GroupType::Content, ";");
        for (tree, expected) in [
            (parse_kv(group(), Recovery::Strict, r"\kv{a,b=c}"), "a,b=c"),
            (parse_kv(group(), Recovery::Strict, r"\kv{}"), ""),
            (parse_kv(optional(), Recovery::Strict, r"\kv[a,b=c]"), "a,b=c"),
            (parse_kv(optional(), Recovery::Strict, r"\kv[]"), ""),
            (parse_kv(terminated(), Recovery::Strict, r"\kv a,b=c;"), "a,b=c"),
        ] {
            let call = tree.root().child(0).unwrap();
            let argument = keyvals_argument(call, 0).unwrap();
            let Some(KeyValsArgument::Plain(content)) = argument else {
                panic!("expected a plain value, got {argument:?}")
            };
            assert_eq!(content.source_text().unwrap_or_default(), expected);
            // The group itself is no list.
            let group = call.argument_nodes(0).unwrap().first().unwrap();
            assert_eq!(parsed_keyvals(group).unwrap_err(), unexpected(group));
        }
        let tree = parse_kv(optional(), Recovery::Strict, r"\kv x");
        assert!(keyvals_argument(tree.root().child(0).unwrap(), 0).unwrap().is_none());

        // The error names the first content node: the token, the group, or the first
        // embellishment.
        let embellishments = || EmbellishmentsArgumentParser::new(["^", "_"]);
        for tree in [
            parse_kv(group(), Recovery::Strict, r"\kv a"),
            parse_kv(group(), Recovery::Strict, r"\kv\n"),
            parse_kv(ExpressionParser, Recovery::Strict, r"\kv a"),
            parse_kv(ExpressionParser, Recovery::Strict, r"\kv{a,b}"),
            parse_kv(ExpressionParser, Recovery::Strict, r"\kv{}"),
            parse_kv(MarkerArgumentParser::new("*"), Recovery::Strict, r"\kv*"),
            parse_kv(embellishments(), Recovery::Strict, r"\kv^{a}_{b}"),
        ] {
            let call = tree.root().child(0).unwrap();
            let first = call.argument_content_nodes(0).unwrap().first().unwrap();
            assert_eq!(keyvals_argument(call, 0).unwrap_err(), unexpected(first));
        }
        // An embellishment is a group without a class, but its child is no entry.
        let tree = parse_kv(embellishments(), Recovery::Strict, r"\kv^{a}");
        let wrapper = tree.root().child(0).unwrap().child(0).unwrap();
        assert!(wrapper.is_group() && wrapper.group_type().is_none());
        let child = wrapper.child(0).unwrap();
        assert_eq!(parsed_keyvals(wrapper).unwrap_err(), unexpected(child));
    }

    #[test]
    fn a_bare_key_and_values_with_and_without_content() {
        let tree = kv("[a, a=, star=, star=*, a = {x} ]");
        let list = list_of(&tree);
        // A bare key.
        assert!(list.entry(0).unwrap().value().is_none());
        // An empty value, and one that its parser reported absent.
        for (i, name) in [(1, None), (2, Some("star"))] {
            let value = list.entry(i).unwrap().value().unwrap();
            assert_eq!(value.nodes().unwrap().source_text(), Some("="));
            assert!(value.content().unwrap().is_empty());
            assert!(value.ext().is_some());
            assert_eq!(value.spec().name.as_deref(), name);
        }
        assert_eq!(text(list.entry(3).unwrap().value().unwrap().content()), "*");

        // The region holds the separator, the noise and the delimiters, the content does not.
        let value = list.entry(4).unwrap().value().unwrap();
        assert_eq!(value.nodes().unwrap().source_text(), Some(" = {x}"));
        assert_eq!(value.content().unwrap().source_text(), Some("x"));
        let node = value.node();
        assert_eq!(node.name(), Some(""));
        assert!(Arc::ptr_eq(value.spec(), &node.spec().unwrap().arguments()[0]));
    }

    #[test]
    fn a_list_as_a_value() {
        let tree = kv("[see={sec:a, eq=b}, x]");
        let see = list_of(&tree).get("see").unwrap().value().unwrap();
        // After the separator, the group of the inner list; its children are the content.
        let inner = parsed_keyvals(see.nodes().unwrap().get(1).unwrap()).unwrap();
        assert_eq!(summary(inner), ["sec:a", "eq=b"]);
        assert_eq!(see.content().unwrap().len(), 2);
        // The value node is a callable with an argument like any other.
        assert!(matches!(
            keyvals_argument(see.node(), 0),
            Ok(Some(KeyValsArgument::List(list))) if list.list().id() == inner.list().id()
        ));
    }

    #[test]
    fn a_value_whose_list_parser_has_the_plain_form() {
        // The list `[…]` of `keyvals_parser` is optional and has the plain form.
        let parser = || {
            keyvals_parser().with_key("o", Arc::new(ArgumentSpec::new(keyvals_parser(), "o")))
        };
        let read = |input: &str| {
            let tree = parse_kv(parser(), Recovery::Strict, &format!(r"\kv[{input}, x]"));
            let value = list_of(&tree).get("o").unwrap().value().unwrap();
            match keyvals_argument(value.node(), 0) {
                Ok(Some(KeyValsArgument::List(list))) => format!("list {:?}", summary(list)),
                Ok(Some(KeyValsArgument::Plain(content))) => {
                    format!("plain {:?}", content.source_text().unwrap_or_default())
                }
                Ok(None) => String::from("none"),
                Err(error) => panic!("{input}: {error}"),
            }
        };
        assert_eq!(read("o=[a=1, b]"), r#"list ["a=1", "b"]"#);
        assert_eq!(read("o= [,]"), "list []");
        assert_eq!(read("o=[My tag]"), r#"plain "My tag""#);
        assert_eq!(read("o=[{x}]"), r#"plain "{x}""#);
        assert_eq!(read("o=[]"), "plain \"\"");
        // The parser found nothing: no key-value argument was written.
        assert_eq!(read("o="), "none");
    }

    /// The value is provided, and its content is empty and in no group.
    #[test]
    fn a_nested_list_that_was_not_written() {
        // `style` takes an optional list, `see` a mandatory one.
        let parser = || {
            let syntax = KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content));
            let style = KeyValsArgumentParser::new(GroupType::Content, syntax)
                .optional()
                .with_standalone_arguments_form(standalone_arguments_form());
            keyvals_parser().with_key("style", Arc::new(ArgumentSpec::new(style, "style")))
        };
        for (key, recovery, input) in [
            ("style", Recovery::Strict, r"\kv[style=]"),
            ("style", Recovery::Strict, "\\kv[a, style = %c\n , b]"),
            ("see", Recovery::Tolerant, r"\kv[see=]"),
            ("see", Recovery::Tolerant, r"\kv[see= , b]"),
        ] {
            let tree = parse_kv(parser(), recovery, input);
            let value = list_of(&tree).get(key).unwrap().value().unwrap();
            assert!(value.content().unwrap().is_empty());
            assert!(matches!(keyvals_argument(value.node(), 0), Ok(None)), "{input}");
        }
        for (key, value, expected) in [
            ("style", "{}", vec![]),
            ("style", "{a=1}", vec!["a=1"]),
            ("see", "{}", vec![]),
            ("see", "{a=1}", vec!["a=1"]),
        ] {
            let tree = parse_kv(parser(), Recovery::Strict, &format!(r"\kv[{key}={value}]"));
            let value = list_of(&tree).get(key).unwrap().value().unwrap();
            let Ok(Some(KeyValsArgument::List(list))) = keyvals_argument(value.node(), 0) else {
                panic!("expected a list")
            };
            assert_eq!(summary(list), expected);
        }
        // Without the separator, there is no value at all.
        let tree = parse_kv(parser(), Recovery::Strict, r"\kv[style, toc=true]");
        assert!(list_of(&tree).get("style").unwrap().value().is_none());
    }

    #[test]
    fn keyvals_argument_on_a_value_of_the_default_parser() {
        let tree = kv("[none=, blank= , key= x\\n, group={x}]");
        let list = list_of(&tree);
        let value = |key: &str| list.get(key).unwrap().value().unwrap();
        for key in ["none", "blank"] {
            assert!(value(key).content().is_some());
            assert!(matches!(keyvals_argument(value(key).node(), 0), Ok(None)), "{key}");
        }
        let first = value("key").content().unwrap().first().unwrap();
        assert_eq!(first.chars(), Some("x"));
        assert_eq!(keyvals_argument(value("key").node(), 0).unwrap_err(), unexpected(first));
        assert!(matches!(
            keyvals_argument(value("group").node(), 0),
            Ok(Some(KeyValsArgument::Plain(content))) if content.source_text() == Some("x")
        ));
    }

    #[test]
    fn misplaced_content_after_a_value_is_left_in_the_entry() {
        let tree = parse_kv(
            keyvals_parser(),
            Recovery::Tolerant,
            r"\kv[a={1} x\n{y}=z, star=* {2}, b]",
        );
        let list = list_of(&tree);
        assert_eq!(summary(list), ["a=1", "star=*", "b"]);
        // The key and the value are followed by the pre-space and `x`, `\n`, `{y}` and `=z`.
        assert_eq!(list.entry(0).unwrap().node().child_count(), 6);
        assert_eq!(list.entry(0).unwrap().node().child(5).unwrap().chars(), Some("=z"));
    }

    #[test]
    fn the_list_views_are_copy() {
        fn is_copy<T: Copy>(_: T) {}
        // An annotation type that is not `Copy` puts no bound on the views.
        let tree = kv("[a=1]").annotate(|_| String::from("note"));
        let list = list_of(&tree);
        is_copy(list);
        is_copy(KeyValsArgument::List(list));
        is_copy(list.entry(0).unwrap());
        is_copy(list.entry(0).unwrap().value().unwrap());
        // What a view returns borrows the tree and not the view.
        let key = { list.entry(0).unwrap().key().unwrap() };
        assert_eq!(key, "a");
        assert_eq!(list.entry(0).unwrap().node().annotation(), "note");
        assert!(format!("{list:?}").contains("ParsedKeyValEntry"));
    }

    // --- changed and hand-built lists -----------------------------------------------------

    /// The error type of a visitor that does not fail.
    type Never = core::convert::Infallible;

    type Cx<'t, 'c> = &'c mut RestageContext<'t, Latexlike, (), ()>;

    /// Stages a chars node with owned text, at the place of `node`.
    fn stage_chars(cx: Cx<'_, '_>, node: NodeRef<'_, Latexlike>, text: &str) -> BuildId {
        let kind = NodeKind::chars(TextContent::Owned(text.into()));
        let (span, state) = (node.span().clone(), node.parsing_state().clone());
        cx.builder().add(kind, span, state, Vec::new(), (), ()).unwrap()
    }

    /// The tree after one pass of `visitor`.
    fn restaged(
        tree: &NodeTree<Latexlike>,
        visitor: impl FnMut(NodeRef<'_, Latexlike>, Cx<'_, '_>) -> Restage<()>,
    ) -> NodeTree<Latexlike> {
        try_restaged(tree, visitor).unwrap()
    }

    /// The tree after one pass of `visitor`, or `None` if the pass does not leave a valid tree.
    fn try_restaged(
        tree: &NodeTree<Latexlike>,
        mut visitor: impl FnMut(NodeRef<'_, Latexlike>, Cx<'_, '_>) -> Restage<()>,
    ) -> Option<NodeTree<Latexlike>> {
        let mut visitor = |node: NodeRef<'_, Latexlike>,
                           cx: &mut RestageContext<'_, Latexlike, (), ()>| {
            Ok::<_, Never>(visitor(node, cx))
        };
        let output = TreeRestager::new(&mut visitor).restage(tree).ok()?;
        validate_tree(&output).unwrap();
        Some(output)
    }

    #[test]
    fn a_restage_inside_keys_and_values() {
        // The placeholder `\n` becomes characters, and a comment inside a key disappears.
        let tree = kv("[k\\n{}y%c\n z = 1, v = \\n{} w, u={\\n}]");
        assert!(list_of(&tree).entry(0).unwrap().key().is_err());
        let output = restaged(&tree, |node, cx| match node.name() {
            Some("n") => Restage::Emit(vec![
                stage_chars(cx, node, "N"),
                stage_chars(cx, node, "="),
                stage_chars(cx, node, ","),
            ]),
            _ if node.is_comment() => Restage::Emit(vec![]),
            _ => Restage::Descend(()),
        });
        assert_eq!(summary(list_of(&output)), ["kN=,yz=1", "v=N=, w", "u=N=,"]);
        assert!(list_of(&output).get("kN=,yz").is_some());

        // Every key becomes one characters node, and every value gets other content.
        let output = restaged(&output, |node, cx| {
            if is_key(&node) {
                let text = content_as_chars(node.children()).unwrap().to_uppercase();
                let chars = stage_chars(cx, node, &text);
                let (span, state) = (node.span().clone(), node.parsing_state().clone());
                let key = cx.builder().add(node.kind().clone(), span, state, vec![chars], (), ());
                Restage::Emit(vec![key.unwrap()])
            } else if node.name() == Some("") {
                let content = vec![stage_chars(cx, node, "new"), stage_chars(cx, node, "=,")];
                let argument = cx
                    .restage_argument_with_content::<Never>(node, 0, content, ())
                    .unwrap();
                let value = cx
                    .restage_invocation::<Never>(node, vec![argument], vec![], ())
                    .unwrap();
                Restage::Emit(vec![value])
            } else {
                Restage::Descend(())
            }
        });
        let list = list_of(&output);
        assert_eq!(summary(list), ["KN=,YZ=new=,", "V=new=,", "U=new=,"]);
        let value = list.get("U").unwrap().value().unwrap();
        assert_eq!(value.nodes().unwrap().first().unwrap().chars(), Some("="));
        assert!(value.nodes().unwrap().get(1).unwrap().is_group());
        assert_eq!(value.content().unwrap().len(), 2);
        // The delimiters of the list and of the entries are what they were.
        assert_eq!(list.list().group_delimiters(), Some(("[", "]")));
        let closes: Vec<_> =
            list.iter().map(|entry| entry.node().group_delimiters().unwrap().1).collect();
        assert_eq!(closes, [",", ",", ""]);
    }

    /// Whether `node` is the key group of an entry of a list.
    fn is_key(node: &NodeRef<'_, Latexlike>) -> bool {
        let classless = |node: &NodeRef<'_, Latexlike>, open: &str| {
            is_classless_group(node) && node.group_delimiters().unwrap().0 == open
        };
        classless(node, "") && node.parent().is_some_and(|parent| classless(&parent, ""))
    }

    /// The tree after a pass that replaces the content of the argument of `\kv`.
    fn with_list_content(
        tree: &NodeTree<Latexlike>,
        content: impl Fn(NodeRef<'_, Latexlike>, Cx<'_, '_>) -> Vec<BuildId>,
    ) -> NodeTree<Latexlike> {
        restaged(tree, |node, cx| {
            if node.name() != Some("kv") {
                return Restage::Descend(());
            }
            let content = content(node, cx);
            let argument =
                cx.restage_argument_with_content::<Never>(node, 0, content, ()).unwrap();
            let call = cx.restage_invocation::<Never>(node, vec![argument], vec![], ()).unwrap();
            Restage::Emit(vec![call])
        })
    }

    #[test]
    fn a_restage_that_replaces_the_content_of_a_list() {
        let tree = kv(" [a=1, b, c={2}]");
        // The entries in another order: each has its own separator, or none.
        let reversed = with_list_content(&tree, |node, cx| {
            let entries: Vec<_> = node.argument_content_nodes(0).unwrap().iter().collect();
            entries
                .into_iter()
                .rev()
                .map(|entry| copy_subtree_into(cx.builder(), entry, &mut |_| ()).unwrap())
                .collect()
        });
        let list = list_of(&reversed);
        assert_eq!(summary(list), ["c=2", "b", "a=1"]);
        assert_eq!(list.list().group_delimiters(), Some(("[", "]")));

        // No content: a list without entries, in its delimiters.
        let empty = with_list_content(&tree, |_, _| vec![]);
        assert!(list_of(&empty).is_empty());
        assert_eq!(list_of(&empty).list().group_delimiters(), Some(("[", "]")));

        // Characters are no entries, whatever they spell.
        for text in ["a", ",", " "] {
            let output = with_list_content(&tree, |node, cx| vec![stage_chars(cx, node, text)]);
            let call = output.root().child(0).unwrap();
            let chars = call.argument_content_nodes(0).unwrap().first().unwrap();
            assert_eq!(chars.parent().unwrap().group_delimiters(), Some(("[", "]")));
            assert_eq!(keyvals_argument(call, 0).unwrap_err(), unexpected(chars));
        }

        // The content of a plain value stays a plain value.
        let plain = with_list_content(&kv("[My tag]"), |node, cx| {
            vec![stage_chars(cx, node, "a,b")]
        });
        let argument = keyvals_argument(plain.root().child(0).unwrap(), 0).unwrap();
        let Some(KeyValsArgument::Plain(content)) = argument else {
            panic!("expected a plain value, got {argument:?}")
        };
        assert_eq!(content_as_chars(content).unwrap(), "a,b");
    }

    #[test]
    fn a_restage_that_removes_or_replaces_a_value() {
        let tree = kv("[a=1, b]");
        // The key-value separator is part of the value: the key is bare without it.
        let output = restaged(&tree, |node, _| match node.name() {
            Some("") => Restage::Emit(vec![]),
            _ => Restage::Descend(()),
        });
        assert_eq!(summary(list_of(&output)), ["a", "b"]);

        // Characters in its place are no value.
        let output = restaged(&tree, |node, cx| match node.name() {
            Some("") => Restage::Emit(vec![stage_chars(cx, node, "=")]),
            _ => Restage::Descend(()),
        });
        let list = output.root().child(0).unwrap().child(0).unwrap();
        let chars = list.child(0).unwrap().child(1).unwrap();
        assert_eq!(parsed_keyvals(list).unwrap_err(), unexpected(chars));
    }

    #[test]
    fn a_restage_that_empties_keys() {
        let tree = kv("[a,b]");
        for text in [None, Some(" ")] {
            let output = restaged(&tree, |node, cx| {
                match node.parent().is_some_and(|parent| is_key(&parent)) {
                    true => Restage::Emit(
                        text.iter().map(|text| stage_chars(cx, node, text)).collect(),
                    ),
                    false => Restage::Descend(()),
                }
            });
            let list = list_of(&output);
            assert_eq!(summary(list), [text.unwrap_or(""); 2]);
            // Given as the list itself, such an entry is a list without entries: its key
            // passes for an entry group without a key.
            let entry = list.entry(0).unwrap().node();
            assert_eq!(entry.child_count(), 1);
            assert!(parsed_keyvals(entry).unwrap().is_empty());
        }
    }

    /// Only the content of a value counts, whatever the nodes before it are: here the
    /// separator and the noise around it are one characters node.
    #[test]
    fn a_restage_that_merges_the_separator_with_its_noise() {
        let tree = kv("[k = %c\n v]");
        let output = restaged(&tree, |node, cx| match node.name() {
            Some("") => {
                let nodes = vec![stage_chars(cx, node, " =  "), stage_chars(cx, node, "v")];
                let spec = node.arguments().unwrap().get(0).unwrap().spec.clone();
                let content = ContentNodes::InRegion(1..2);
                let argument = RestagedArgument::provided(spec, nodes, content, ());
                let value =
                    cx.restage_invocation::<Never>(node, vec![argument], vec![], ()).unwrap();
                Restage::Emit(vec![value])
            }
            _ => Restage::Descend(()),
        });
        assert_eq!(summary(list_of(&output)), ["k=v"]);
    }

    // --- the reader against a second statement of its rules -------------------------------

    /// The entries of `list` by the documented rules, each as its node, its key and its value,
    /// or the first node that does not fit.
    #[allow(clippy::type_complexity)]
    fn oracle(
        list: NodeRef<'_, Latexlike>,
    ) -> Result<Vec<(NodeId, NodeId, Option<NodeId>)>, NodeId> {
        let classless = |node: NodeRef<'_, Latexlike>| match node.kind() {
            NodeKind::Group(data) if data.group_type.is_none() => {
                node.group_delimiters().map(|(open, close)| (open.is_empty(), close.is_empty()))
            }
            _ => None,
        };
        let is_noise = |node: &NodeRef<'_, Latexlike>| {
            node.is_comment() || node.chars().is_some_and(|text| text.trim().is_empty())
        };
        let is_value = |node: NodeRef<'_, Latexlike>| {
            let NodeKind::Callable(data) = node.kind() else { return false };
            let spec: &dyn Any = &*data.spec;
            spec.is::<StandaloneArgumentsSpec<Latexlike>>() && data.arguments.len() == 1
        };
        if classless(list).is_none() {
            return Err(list.id());
        }
        let mut entries = Vec::new();
        for entry in list.children() {
            if !matches!(classless(entry), Some((true, _))) {
                return Err(entry.id());
            }
            let nodes: Vec<_> = entry.children().iter().filter(|n| !is_noise(n)).collect();
            let Some(key) = nodes.first() else { continue };
            if classless(*key) != Some((true, true)) {
                return Err(key.id());
            }
            if let Some(other) = nodes.get(1).filter(|node| !is_value(**node)) {
                return Err(other.id());
            }
            entries.push((entry.id(), key.id(), nodes.get(1).map(|node| node.id())));
        }
        Ok(entries)
    }

    /// Compares the reader with [`oracle`], for every node of the tree given as the list and
    /// for every first argument. Returns how many nodes read as a list, and how many as a
    /// list with entries.
    fn check_reader(tree: &NodeTree<Latexlike>) -> (usize, usize) {
        let mut counts = (0, 0);
        for node in core::iter::once(tree.root()).chain(tree.root().descendants()) {
            let answer = match parsed_keyvals(node) {
                Ok(list) => {
                    counts.0 += 1;
                    counts.1 += usize::from(!list.is_empty());
                    assert_eq!(list.len(), list.iter().count());
                    Ok(list
                        .iter()
                        .map(|entry| {
                            let value = entry.value().map(|value| value.node().id());
                            (entry.node().id(), entry.key_node().id(), value)
                        })
                        .collect())
                }
                Err(ExtractError::UnexpectedContent { node }) => Err(node),
                Err(other) => panic!("another error: {other}"),
            };
            assert_eq!(answer, oracle(node), "{}", node.summary());

            let argument = node.arguments().and_then(|arguments| arguments.get(0));
            let Some(region) = argument.and_then(|argument| argument.region.as_ref()) else {
                continue;
            };
            let parent = tree.get(region.content_parent()).unwrap();
            let content = node.argument_content_nodes(0).unwrap();
            match keyvals_argument(node, 0) {
                Ok(Some(KeyValsArgument::Plain(plain))) => {
                    assert!(parent.group_type().is_some());
                    assert_eq!(plain.len(), content.len());
                }
                Ok(Some(KeyValsArgument::List(list))) => {
                    assert!(parent.is_group() && parent.group_type().is_none());
                    assert_eq!(list.list().id(), parent.id());
                }
                Err(ExtractError::UnexpectedContent { node: at }) if parent.is_group() => {
                    assert_eq!(oracle(parent), Err(at));
                }
                Err(error) => assert_eq!(error, unexpected(content.first().unwrap())),
                Ok(None) => assert!(content.is_empty() && !parent.is_group()),
            }
        }
        counts
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as usize % n
        }
        fn pick(&mut self, pieces: &[&'static str]) -> &'static str {
            pieces[self.below(pieces.len())]
        }
        fn list(&mut self) -> String {
            const PIECES: [&str; 12] =
                ["a", "é", r"\b{x,=]}", " ", "%c\n ", "{p,q=]}", "{}", ",", ",", "=", "=v", "=v"];
            let mut input = String::from("[");
            for _ in 0..self.below(10) {
                input.push_str(self.pick(&PIECES));
            }
            // A group after a group value, for instance, is an error of the parser.
            input + self.pick(&["]", ",see={a=1,b}]"])
        }
    }

    /// The tree of `\kv` + `input`, whatever the parser reports.
    fn tolerant(parser: Arc<dyn ArgumentParser<Latexlike>>, input: &str) -> NodeTree<Latexlike> {
        use crate::latexlike::LatexlikeDriver;
        use crate::scopes::Package;
        use crate::state::ParsingState;
        let mut package = Package::new("test");
        let argument = Arc::new(ArgumentSpec::new_unnamed(parser));
        package.insert(CallableType::Macro, "kv", Arc::new(MacroSpec::new(vec![argument])));
        package.define_macro("b", ["m"]).unwrap();
        let language: Language<Latexlike> = Language::new(
            LatexlikeDriver::new(Recovery::Tolerant),
            ParsingState::lang_initial_with_packages([package]).expect("seed state"),
        );
        language.parse(format!(r"\kv{input}").as_str()).expect("a tolerant parse").tree
    }

    /// Passes that drop, replace or double nodes anywhere: the reader never panics, and
    /// answers what the rules say.
    #[test]
    fn the_reader_after_random_restages() {
        let mut rng = Rng(0xfeed_f00d_dead_beef);
        let parser: Arc<dyn ArgumentParser<Latexlike>> = Arc::new(keyvals_parser());
        let (mut lists, mut refused) = (0, 0);
        for _ in 0..1500 {
            let tree = tolerant(Arc::clone(&parser), &rng.list());
            check_reader(&tree);
            let output = try_restaged(&tree, |node, cx| {
                let keep = node.parent().is_none() || node.name() == Some("kv");
                if keep || rng.below(8) != 0 {
                    return Restage::Descend(());
                }
                let text = rng.pick(&["x", " ", ",", "=", "a=b,c", ""]);
                let what = rng.below(4);
                let mut nodes = Vec::new();
                if what == 1 || what == 2 {
                    nodes.push(stage_chars(cx, node, text));
                }
                if what >= 2 {
                    nodes.push(copy_subtree_into(cx.builder(), node, &mut |_| ()).unwrap());
                }
                if what == 3 {
                    nodes.push(copy_subtree_into(cx.builder(), node, &mut |_| ()).unwrap());
                }
                Restage::Emit(nodes)
            });
            let Some(output) = output else { continue };
            check_reader(&output);
            match keyvals_argument(output.root().child(0).unwrap(), 0) {
                Ok(Some(KeyValsArgument::List(_))) => lists += 1,
                Err(_) => refused += 1,
                _ => {}
            }
        }
        assert!(lists > 200 && refused > 100, "{lists} {refused}");
    }

    /// In a tree without a key-value argument, no node reads as a list.
    #[test]
    fn the_nodes_of_other_parsers_are_no_lists() {
        use crate::constructs::{
            CharsGroupArgumentParser, TackOnFieldsArgumentParser, VerbatimArgumentParser,
        };
        use crate::latexlike::argument_specs;
        let codes = ["m", "o", "s", "r()", "v", "e{^_}", "AnyDelimited"];
        let mut parsers: Vec<Arc<dyn ArgumentParser<Latexlike>>> = codes
            .iter()
            .map(|code| Arc::clone(&argument_specs::<Latexlike, _>(&[*code]).unwrap()[0].parser))
            .collect();
        let field = Arc::new(MacroSpec::new(argument_specs(&["m"]).unwrap()));
        parsers.push(Arc::new(ExpressionParser));
        parsers.push(Arc::new(VerbatimArgumentParser::new(GroupType::Verbatim)));
        parsers.push(Arc::new(CharsGroupArgumentParser::new(GroupType::Content)));
        parsers.push(Arc::new(TerminatedArgumentParser::new(GroupType::Content, ";")));
        parsers.push(Arc::new(EmbellishmentsArgumentParser::new(["^", ",", "="])));
        parsers.push(Arc::new(
            TackOnFieldsArgumentParser::new(CallableType::Macro)
                .with_repeatable_field("b", field),
        ));
        let mut rng = Rng(0xdead_beef_cafe_f00d);
        let pieces = [
            " a", ",", "=", " ", "{", "}", "{}", "{a,b=c}", "[", "]", "^", "^{}", "_{b}", "|", "()",
            "%c\n", r"\b{}", r"\b", ";", "*",
        ];
        for parser in &parsers {
            for _ in 0..150 {
                let input: String = (0..rng.below(6)).map(|_| rng.pick(&pieces)).collect();
                let tree = tolerant(Arc::clone(parser), &input);
                assert_eq!(check_reader(&tree), (0, 0), "{input:?}");
            }
        }
    }

    /// A hand-built node.
    enum Shape<'t> {
        Chars(&'static str),
        /// A group without a class, with these delimiters.
        Classless(&'static str, &'static str, Vec<Shape<'t>>),
        /// A group with a class and these delimiters.
        Group(&'static str, &'static str, Vec<Shape<'t>>),
        Copied(NodeRef<'t, Latexlike>),
    }

    /// The tree whose root is `shape`, with owned text throughout.
    fn built(shape: Shape<'_>) -> NodeTree<Latexlike> {
        fn stage(builder: &mut NodeTreeBuilder<Latexlike>, shape: Shape<'_>) -> BuildId {
            let (kind, children) = match shape {
                Shape::Copied(node) => {
                    return copy_subtree_into(builder, node, &mut |_| ()).unwrap();
                }
                Shape::Chars(text) => {
                    (NodeKind::chars(TextContent::Owned(text.into())), Vec::new())
                }
                Shape::Classless(open, close, children) => {
                    (NodeKind::group(GroupData::untyped(open, close)), children)
                }
                Shape::Group(open, close, children) => {
                    (NodeKind::group(GroupData::new(GroupType::Content, open, close)), children)
                }
            };
            let children = children.into_iter().map(|child| stage(builder, child)).collect();
            let span = SourceSpan::entire(&Arc::new(Source::new("<generated>")));
            let state = Arc::new(ParsingState::lang_initial().expect("seed state"));
            builder.add(kind, span, state, children, (), ()).unwrap()
        }
        let mut builder = NodeTreeBuilder::new();
        let root = stage(&mut builder, shape);
        builder.finish(root).unwrap()
    }

    #[test]
    fn hand_built_lists() {
        use Shape::{Chars, Classless, Copied, Group};
        fn list(entries: Vec<Shape<'_>>) -> Shape<'_> {
            Classless("[", "]", entries)
        }
        fn entry(nodes: Vec<Shape<'_>>) -> Shape<'_> {
            Classless("", ",", nodes)
        }
        fn key(text: &'static str) -> Shape<'static> {
            Classless("", "", vec![Chars(text)])
        }
        let parsed = kv("[a=1, \\n]%c\n");
        let entries = list_of(&parsed);
        let value = || Copied(entries.entry(0).unwrap().value().unwrap().node());
        let call = || Copied(entries.entry(1).unwrap().key_nodes().first().unwrap());
        let comment = || Copied(parsed.root().child(1).unwrap());

        // Noise can stand anywhere in an entry. The separators can differ, or be missing, and
        // nothing after a value is checked.
        let tree = built(list(vec![
            entry(vec![
                Chars(" "),
                comment(),
                key("k"),
                comment(),
                Chars(" "),
                value(),
                Chars("x"),
            ]),
            Classless("", "", vec![key("l"), Chars(" ")]),
            entry(vec![]),
            Classless("", " ;; ", vec![Chars(" "), comment()]),
            Classless("", "", vec![]),
            entry(vec![key("m"), value(), key("n"), value()]),
        ]));
        let read = parsed_keyvals(tree.root()).unwrap();
        assert_eq!(summary(read), ["k=1", "l", "m=1"]);
        assert_eq!((read.len(), read.iter().count()), (3, 3));
        assert_eq!(read.entry(2).unwrap().node().id(), tree.root().child(5).unwrap().id());
        // The delimiters of the list are free.
        assert!(parsed_keyvals(built(Classless("", "", vec![])).root()).unwrap().is_empty());

        // The error names the list itself, a child of it, or a child of an entry.
        fn check(shape: Shape<'_>, path: &[usize]) {
            let tree = built(shape);
            let node = path.iter().fold(tree.root(), |node, i| node.child(*i).unwrap());
            assert_eq!(parsed_keyvals(tree.root()).unwrap_err(), unexpected(node), "{path:?}");
        }
        // Not the group of a list.
        check(Chars("a,b"), &[]);
        check(Group("[", "]", vec![]), &[]);
        check(Group("[", "]", vec![entry(vec![key("a")])]), &[]);
        check(call(), &[]);
        // An entry and a key are no lists.
        check(entry(vec![key("a")]), &[0, 0]);
        check(key("a"), &[0]);
        // Children of the list that are no entry groups.
        check(list(vec![entry(vec![key("a")]), call()]), &[1]);
        check(list(vec![value()]), &[0]);
        check(list(vec![Chars(",")]), &[0]);
        check(list(vec![Chars(" ")]), &[0]);
        check(list(vec![comment()]), &[0]);
        check(list(vec![Group("", ",", vec![key("a")])]), &[0]);
        check(list(vec![Classless("^", "", vec![key("a")])]), &[0]);
        // Entry groups whose first node is no key.
        check(list(vec![entry(vec![Chars("a")])]), &[0, 0]);
        check(list(vec![entry(vec![Chars(" "), Chars("a"), key("a")])]), &[0, 1]);
        check(list(vec![entry(vec![Group("", "", vec![Chars("a")])])]), &[0, 0]);
        check(list(vec![entry(vec![Classless("", "=", vec![Chars("a")])])]), &[0, 0]);
        check(list(vec![entry(vec![Classless("^", "", vec![Chars("a")])])]), &[0, 0]);
        check(list(vec![entry(vec![value()])]), &[0, 0]);
        // Something other than a value after the key.
        check(list(vec![entry(vec![key("a"), Chars("=")])]), &[0, 1]);
        check(list(vec![entry(vec![key("a"), Chars("="), value()])]), &[0, 1]);
        check(list(vec![entry(vec![key("a"), Chars(" "), call()])]), &[0, 2]);
        check(list(vec![entry(vec![key("a"), key("b"), value()])]), &[0, 1]);
        // The first node in the order of the source.
        check(list(vec![entry(vec![key("a"), call()]), Chars("a")]), &[0, 1]);
    }

    #[test]
    fn a_value_node_records_one_argument() {
        let parsed = kv("[a=1]");
        let value = list_of(&parsed).entry(0).unwrap().value().unwrap().node();
        for n_arguments in [0, 2] {
            let output = restaged(&parsed, |node, cx| match node.name() {
                Some("") => {
                    let spec = value.arguments().unwrap().get(0).unwrap().spec.clone();
                    let arguments = (0..n_arguments)
                        .map(|_| RestagedArgument::absent(spec.clone()))
                        .collect();
                    let value = cx
                        .restage_invocation::<Never>(node, arguments, vec![], ())
                        .unwrap();
                    Restage::Emit(vec![value])
                }
                _ => Restage::Descend(()),
            });
            let list = output.root().child(0).unwrap().child(0).unwrap();
            let node = list.child(0).unwrap().child(1).unwrap();
            assert_eq!(parsed_keyvals(list).unwrap_err(), unexpected(node));
        }
    }

    #[test]
    fn keyvals_argument_reports_designated_content_of_another_form() {
        // The content is none, one or several nodes, directly in the region.
        let parsed = kv("[a,b]");
        for count in [0, 1, 2] {
            let output = restaged(&parsed, |node, cx| match node.name() {
                Some("kv") => {
                    let nodes: Vec<_> = (0..count).map(|_| stage_chars(cx, node, "x")).collect();
                    let spec = node.arguments().unwrap().get(0).unwrap().spec.clone();
                    let content = ContentNodes::InRegion(0..count);
                    let argument = RestagedArgument::provided(spec, nodes, content, ());
                    let call = cx
                        .restage_invocation::<Never>(node, vec![argument], vec![], ())
                        .unwrap();
                    Restage::Emit(vec![call])
                }
                _ => Restage::Descend(()),
            });
            let call = output.root().child(0).unwrap();
            assert!(call.arguments().unwrap().get(0).unwrap().is_provided());
            match call.child(0) {
                Some(first) => {
                    assert_eq!(keyvals_argument(call, 0).unwrap_err(), unexpected(first));
                }
                None => assert!(matches!(keyvals_argument(call, 0), Ok(None))),
            }
        }
    }

    /// The group that holds the content decides, and the whole group is read.
    #[test]
    fn a_part_of_the_children_of_a_list_as_the_content() {
        let parsed = kv("[a=1, b, c=2]");
        for range in [0..3, 1..2, 2..3, 1..1] {
            let output = restaged(&parsed, |node, cx| match node.name() {
                Some("kv") => {
                    let list = node.child(0).unwrap();
                    let list = copy_subtree_into(cx.builder(), list, &mut |_| ()).unwrap();
                    let spec = node.arguments().unwrap().get(0).unwrap().spec.clone();
                    let content = ContentNodes::InChildrenOf(list, range.clone());
                    let argument = RestagedArgument::provided(spec, vec![list], content, ());
                    let call = cx
                        .restage_invocation::<Never>(node, vec![argument], vec![], ())
                        .unwrap();
                    Restage::Emit(vec![call])
                }
                _ => Restage::Descend(()),
            });
            let call = output.root().child(0).unwrap();
            assert_eq!(call.argument_content_nodes(0).unwrap().len(), range.len());
            assert_eq!(summary(list_of(&output)), ["a=1", "b", "c=2"]);
        }
    }
}
