# Node trees

A parse produces a **node tree**: a structured representation of the source
text that your program reads, searches, transforms, and converts. This chapter
introduces the tree itself — what kinds of nodes exist and how to read them —
and then tours what techy can do with a parsed tree. The chapter stays
high-level on purpose: each tool's module documentation is the reference for
actually using it, with worked examples.

## What a parse produces

Running a parse (see [Running the parser](crate::guide::parsing)) yields a
[`ParseResult`](crate::core::ParseResult) carrying the
[`NodeTree`](crate::core::node::NodeTree) and the diagnostics collected along
the way. The tree is *flat and frozen*: all nodes of the parse live in one
indexed store, and the tree is only read after the parse — there is no
in-place mutation. Changing a tree means producing a new one (see
[transformation](#transforming-trees-techytransform) below).

You read the tree through lightweight handles:
[`NodeRef`](crate::core::node::NodeRef) is a reference to one node, and
[`NodeSlice`](crate::core::node::NodeSlice) is a view of a run of sibling
nodes. Every node records the byte range it came from (its
[span](crate::guide::concepts_overview#sources-and-spans) — the text under it
is always reachable via
[`span_content()`](crate::core::node::NodeRef::span_content), and for the preset
that text is exactly the node's own original spelling) and the
[parsing state](crate::guide::concepts_overview#parsing-state-and-deltas) it
was parsed under (so you can ask, for example, whether a node sits in math
mode).

## The node kinds

Node structure is a small, closed set — the
[`NodeKind`](crate::core::node::NodeKind) enum:

- **Characters** (`Chars`) — a run of ordinary content characters, including
  whitespace-only runs.
- **Group** (`Group`) — a delimited group (`{…}`, `$…$`); the payload records
  the delimiters as written and the group's class, and the node's children
  hold the group's contents ([`GroupData`](crate::core::node::GroupData)).
- **Callable invocation** (`Callable`) — an invocation of a
  [callable](crate::guide::concepts_overview#callable-specs-and-arguments):
  in latexlike terms, a macro, environment, or specials use. The payload
  records the name, the invocation form, the definition that parsed it, the
  parsed arguments with their content regions, and the invocation's spelling
  facts ([`CallableData`](crate::core::node::CallableData)). There are
  deliberately no separate "macro node" or "environment node" kinds: those
  differ by invocation form, not by parsed shape, and the form is data on the
  one `Callable` kind. One use of this kind is not an invocation: arguments
  recorded on their own, such as the value of a key in a
  [key-value list](#key-value-lists), are a `Callable` node with an empty name.
- **Comment** (`Comment`) — a comment; the start delimiter, the comment text,
  and the trailing newline-plus-indentation are each recorded.
- **List** (`List`) — a plain sequence of nodes: the tree root, an
  environment's body, or a multi-node argument value.

Reading is direct: kind predicates
([`is_group()`](crate::core::node::NodeRef::is_group), …), kind-specific
accessors ([`chars()`](crate::core::node::NodeRef::chars),
[`group_delimiters()`](crate::core::node::NodeRef::group_delimiters),
[`name()`](crate::core::node::NodeRef::name),
[`arguments()`](crate::core::node::NodeRef::arguments),
[`body()`](crate::core::node::NodeRef::body), …), child navigation
([`children()`](crate::core::node::NodeRef::children),
[`parent()`](crate::core::node::NodeRef::parent)), and the document-order
iterator [`descendants()`](crate::core::node::NodeRef::descendants). For
latexlike trees, the preset adds vocabulary-specific accessors on the same
`NodeRef` type ([`macro_name()`](crate::core::node::NodeRef::macro_name),
[`environment_name()`](crate::core::node::NodeRef::environment_name),
[`is_math_group()`](crate::core::node::NodeRef::is_math_group), …).

```rust
use techy::core::{Language, ParsingState};
use techy::error::Recovery;
use techy::latexlike::minidefs::minilatex_package;
use techy::latexlike::{Latexlike, LatexlikeDriver};

let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([minilatex_package()]).expect("seed state"),
);
let result = language.parse(r"one \emph{two} % three").unwrap();

// The root is a List node covering the whole input.
let root = result.tree.root();
assert!(root.is_list());
assert_eq!(root.child_count(), 4);

// Kind predicates and kind-specific accessors:
let chars = root.child(0).unwrap();
assert!(chars.is_chars());
assert_eq!(chars.chars(), Some("one "));

let emph = root.child(1).unwrap();
assert!(emph.is_callable());
assert_eq!(emph.name(), Some("emph"));       // any callable's name
assert_eq!(emph.macro_name(), Some("emph")); // preset sugar: macros only
assert_eq!(
    emph.argument_content_nodes(0).unwrap().source_text(),
    Some("two"),
);

let comment = root.child(3).unwrap();
assert!(comment.is_comment());
// The comment payload records the start delimiter, the comment text, and the
// whitespace that ended the comment; text fields resolve against the node's
// own source.
let data = comment.comment().unwrap();
assert_eq!(data.content.resolve(comment.span().source()), " three");

// Every node knows where it came from:
assert_eq!(emph.span_content(), r"\emph{two}");
assert_eq!(emph.span().range(), 4..14);

// Document-order iteration over everything beneath a node:
let texts: Vec<&str> = root.descendants().filter_map(|n| n.chars()).collect();
assert_eq!(texts, ["one ", "two", " "]);
```

For debugging, [`summary()`](crate::core::node::NodeRef::summary) renders a
compact one-line description of a node, and
[`display_tree`](crate::core::node::display_tree) renders a whole subtree.

The rest of this chapter is the tour: four modules, each consuming parsed
trees a different way.

## Extracting content: `techy::extract`

The [`extract`](crate::extract) module answers the everyday "give me the
*text*" questions over parsed node lists: flattening content to a plain
string, splitting a node list at a separator character with grouped content
protected (`\cite{a,b{x,y},c}`), and reading `key=value` lists. The splitting
helpers assemble real trees as output, so their results compose with every
other tree consumer. The reader of [a key-value list that the parser
recorded](#key-value-lists) returns a view of the tree instead. Entry points, the annotation-callback forms, and worked
examples are in the [`extract`](crate::extract) module documentation.

These helpers all read a finished tree. Inside a construct parser, where the tree
is still being built, the same reading goes through
[`ParseContext::content_as_tree`](crate::core::constructs::ParseContext::content_as_tree)
and its argument-side companion, which copy the nodes in question into a small tree
of their own that every helper above then applies to — see [Writing a construct
parser](crate::guide::construct_parsers).

### Key-value lists

There are two ways to read `key=value` content, and the parser of the argument
decides which one applies:

- **The parser recorded the list.** An argument declared with
  [`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser)
  ([how to declare one](crate::guide::specs#key-value-arguments)) is in the tree as
  a list. [`keyvals_argument`](crate::extract::keyvals_argument) reads it and
  returns a view: the entries, keys and values are the document's own nodes, with
  their ids and annotations, and nothing is copied. Prefer this pair for an
  argument that you declare yourself.
- **The argument is ordinary content**, for instance a `{…}` or `[…]` argument
  declared with the code `m` or `o`.
  [`parse_keyval`](crate::extract::parse_keyval) splits it afterwards and returns
  copies of the pieces in a tree of its own. Use it for content whose parser you
  do not choose.

Neither function does the other's work: `parse_keyval` does not read a recorded
list, and `keyvals_argument` does not split content. Call `keyvals_argument` only
for an argument that a `KeyValsArgumentParser` read. The tree does not record which
parser read an argument: a `{…}` argument of another parser comes back as a plain
value, separators included, and an argument that is a single token is an error.

A recorded list looks like this, here for `\plot[width = {5cm}, draft]` (each group
is shown with its two delimiters):

```text
Group "[" "]"                     the list
├─ Group "" ","                   the entry "width = {5cm},"
│  ├─ Group "" ""                 its key
│  │  └─ Chars "width"
│  └─ Callable ""                 its value: argument 0 is " = {5cm}", with the content "5cm"
│     ├─ Chars " "
│     ├─ Chars "="                the key-value separator
│     ├─ Chars " "
│     └─ Group "{" "}"
│        └─ Chars "5cm"
└─ Group "" ""                    the entry " draft", which has a bare key
   ├─ Chars " "
   └─ Group "" ""                 its key
      └─ Chars "draft"
```

- **The list** is a group with the delimiters of the argument and *without a class*
  ([`group_type()`](crate::core::node::NodeRef::group_type) is `None`). The group of a
  plain value keeps the class of its delimiters, which is how the two forms are told
  apart. The children of a list are its entries and nothing else.
- **An entry** is a group without a class that opens with nothing and closes with the
  entry separator, or with nothing if the end of the list ends it. It holds everything
  of its part of the list, so its span includes the whitespace and comments around the
  key and the value, and the separator. A part of the list that holds only whitespace and
  comments, or nothing, as in `[a,,b]`, is such a group without a key. The view does not
  count it as an entry.
- **A key** is a group without a class and with empty delimiters.
- **A value** is a complete argument record, on a callable node with an empty name whose
  spec is a [`StandaloneArgumentsSpec`](crate::core::specs::StandaloneArgumentsSpec). It
  keeps what every argument has: its spec, all its nodes, the designated content, and the
  extension data. The key-value separator is one of its nodes, outside the content, so the
  span of the value node begins right after the key. For the text of a value, take its
  content, not its node.

A pass over the whole tree meets these nodes as well. Recognize a value by the type of
its spec, not by its empty name.

The view spares you this structure. `keyvals_argument` answers `None` if no
key-value argument was written, and otherwise a
[`KeyValsArgument`](crate::extract::KeyValsArgument): `List` for a list, or `Plain`
with the content nodes, if the argument was declared with the plain form and holds
no separator. A list ([`ParsedKeyVals`](crate::extract::ParsedKeyVals)) gives its
entries in order, repeated keys included
([`iter()`](crate::extract::ParsedKeyVals::iter)), and by name, where the last entry
of the name answers ([`get(key)`](crate::extract::ParsedKeyVals::get)). Of an entry
you read:

- [`key()`](crate::extract::ParsedKeyValEntry::key), the text of the key, or
  [`key_nodes()`](crate::extract::ParsedKeyValEntry::key_nodes). A key that
  contains a callable has no text. `key()` is then an error, and the rest of the
  list stays readable.
- [`value()`](crate::extract::ParsedKeyValEntry::value), which is `None` for a bare
  key (`draft`). If there is a value,
  [`content()`](crate::extract::ParsedKeyValValue::content) returns its content
  nodes. They are empty for `draft=`, also if the key has a parser of its own and that
  parser found no argument.

If the parser of a value is itself a `KeyValsArgumentParser`, read this value in the
same way: `keyvals_argument(value.node(), 0)`. If that parser found no list, as in
`style=`, the result is `None`, although the value is provided: no key-value argument was
written. For `style={}`, the result is a list without entries.
[Learn techy by example](crate::guide::learn_by_example#extracting-content) shows
all of this in code.

The reader checks the structure, and never takes characters for a separator by their
text. It also reads a list that a [`transform`](#transforming-trees-techytransform) pass
has changed, as long as the nodes keep the shape above. Anything else is
[`ExtractError::UnexpectedContent`](crate::extract::ExtractError::UnexpectedContent),
which names the first node that does not fit: a child of the list that is not an entry,
an entry whose first node (whitespace and comments aside) is not a key, or a node other
than a value right after the key. What follows a value is not checked, because it was
reported when the document was parsed.
[`parsed_keyvals`](crate::extract::parsed_keyvals) states the rules in full. It reads a
list from its group node, and refuses a group with a class.

## Traversing: `techy::visit`

The [`visit`](crate::visit) module is read-only structural traversal:
[`TreeWalker`](crate::visit::TreeWalker) drives a
[`NodeVisitor`](crate::visit::NodeVisitor) over a subtree in document order,
with an enter/exit call pair around each node's children and per-node control
over the traversal (descend, skip the children, or stop). Use it when the
flat [`descendants()`](crate::core::node::NodeRef::descendants) iterator is
not enough — when your pass needs to know about nesting, or needs a hook
after a node's children. The contract and examples are in the
[`visit`](crate::visit) module documentation.

## Transforming trees: `techy::transform`

The [`transform`](crate::transform) module is tree-to-tree transformation.
Because trees are frozen, editing is expressed as **restaging**:
[`TreeRestager`](crate::transform::TreeRestager) walks the input tree and stages a new
tree, with a visitor deciding per node whether to carry it over (descending
into its children) or to emit a replacement — drop a node, rewrite it,
splice in nodes from another tree. Output nodes carry a consumer-chosen
annotation type, which is also the idiom for tracking which input node an
output node came from. The callback contract, the region-editing operations,
and worked examples are in the [`transform`](crate::transform) module
documentation.

A pass can replace the content of an argument with
[`restage_argument_with_content`](crate::transform::RestageContext::restage_argument_with_content).
For a [key-value argument](#key-value-lists), as for any `[…]` argument, the content is
the nodes inside the group, and the delimiters stay. For a list, these nodes are the
entries, so the new content must consist of entry groups. Characters such as `a, b` are
not a list, and
[`keyvals_argument`](crate::extract::keyvals_argument) refuses the result. Ask
`keyvals_argument` on the input tree which form the argument has.

- Every entry carries its own separator. A pass that drops an entry drops its separator
  as well. The last entry usually has none, so an entry that is put behind it needs a
  separator before it: restage the former last entry with the separator as its closing
  delimiter.
- To change a single value, replace the content of argument `0` of the value node. The
  key-value separator and the delimiters of the value stay. A pass that drops the value
  node leaves a bare key.

## Composing a value: `techy::recompose`

The [`recompose`](crate::recompose) module folds a tree into a single value —
plain text, HTML, a token stream, anything you can concatenate:
[`TreeRecomposer`](crate::recompose::TreeRecomposer) drives a
[`Recomposer`](crate::recompose::Recomposer) that answers one instruction per
node (emit this piece, or concatenate the children's pieces). Re-emitting a
tree's exact source spelling is one shipped recomposer, the preset's
[`source_recomposer`](crate::latexlike::source_recomposer) — the natural
finish of a transformation pipeline: restage the tree, then recompose the
result back to source text. The instruction vocabulary, the state threading,
and worked examples are in the [`recompose`](crate::recompose) module
documentation.

## Choosing between them

- Just need text out of an argument or a list, or the entries of a key-value
  argument? — [`extract`](crate::extract).
- Scanning or analyzing, without producing a new tree? —
  [`descendants()`](crate::core::node::NodeRef::descendants) for flat
  queries, [`visit`](crate::visit) for structure-aware passes.
- Changing the document? — [`transform`](crate::transform) to produce the
  new tree, then [`recompose`](crate::recompose) (with the preset's
  [`source_recomposer`](crate::latexlike::source_recomposer)) to render it
  back to source text.
- Converting to another format? — [`recompose`](crate::recompose) with your
  own [`Recomposer`](crate::recompose::Recomposer).

Read next: [Defining macros, environments, and
specials](crate::guide::specs) — the definitions that shape what these trees
contain.
