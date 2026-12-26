# Brief: key-value arguments (parser, reader, arguments on their own)

*Implementation brief for the request of the FLM build `keyval-arguments` to techy. It
is written for a session that did not follow the design discussion. The facts of techy
were read at version 0.2.0 (commit `b642968`).*

## 0. How to read this brief

- **Section 2 lists decisions that Philippe made.** Do not reopen them. They are
  recorded in `dev-docs/DESIGN_RATIONALE.md` as [§dd-dr:keyvals-argument],
  [§dd-dr:keyvals-tree-shape] and [§dd-dr:standalone-arguments].
- **Section 11 lists points that this brief chose by default.** Philippe reviews them.
  Ask him before you depart from one, and tell him if one proves wrong.
- **Every new name in this brief is a proposal.** Philippe approves names. Check each
  one against [§dd-arch:naming] and [§dd-dr:superseded-names] before you keep it.
- **The work has two packages.** Work package 1 (sections 3 to 6) is the parser, the
  node for arguments on their own, and the reader. Work package 2 (section 7) is the
  serialization of that node. Package 1 is complete without package 2: its trees parse,
  read and re-emit, and writing them reports a typed error until package 2 lands.
- **This folder is a work-branch document.** Remove it before the branch merges into
  `main`. The register holds no reference to it. [corrected during the build]
- **The tree of a list and the reader** follow the owner's ruling of section 13, point 4.
  Sections 4 and 5 and section 10 state the shape as built. [changed by the owner's ruling on the tree shape]

## 1. Purpose

techy pairs a parser that records the structure of an argument in the tree with a
reader in `techy::extract` that returns it: `EmbellishmentsArgumentParser` with
`split_embellishments`, `TackOnFieldsArgumentParser` with `split_tack_on_fields`. A
key-value argument has the reader only: it is parsed as an ordinary group, and
`extract::parse_keyval` splits a copy of its content afterwards.

This work adds the missing pair:

- **A parser** that reads `key=value, key, …` once, during the parse, and records each
  entry, each key and each value as nodes of the document's tree. A comma-separated
  list (`\cite{a,b}`) is the same argument without `=`.
- **A reader** that returns these nodes as a view. It builds no tree and copies nothing.
- **A way to record arguments on their own**, with no command or specials in front of
  them. The value of a key is such an argument.

Not part of this work:

- No validation of keys or values. techy reads them; the language reports an unknown
  key or a missing value.
- No change to `parse_keyval`, `split_at_chars`, `KeyVals` or the existing parsers.
- No change to the tokenizer, no new node kind, no new callable type in the preset, and
  no argument code in the preset.

pylatexenc has no parser of this kind, so there is no parity target.

## 2. Decisions

| # | Decision | Decisive reason |
|---|---|---|
| D1 | One parser reads the argument once, during the parse. A paired reader returns a view. | A split after the parse copies nodes, reruns after every rewrite, and cannot give a value its own parser. |
| D2 | The parser reads content as ordinary nodes, by *stretches*. A stretch ends at the next top-level entry separator, key-value separator, or at the end of the list. | One mechanism serves keys, plain values and the plain form. |
| D3 | The plain form is an option. With it on, an argument that holds **no top-level separator at all** is a plain value, recorded exactly as `OptionalGroupArgumentParser` records it. With it off, every stretch is a key: `[x]` is the key `x`. | One pass decides the form, and no node is cut again. |
| D4 | A key holds any nodes. An option requires keys to be characters; a violation is an error, and the entry is kept. | A comma list of rich values and a template placeholder in key position need nodes. |
| D5 | A separator is one character. It is matched as a character token of the state that is reading. Nested groups and invocations protect it. | The content loop's stop condition does this without any change to the tokenizer. |
| D6 | A specials token that begins with a separator, at the list's own level, gets a warning where it stands. The warning is recorded only if the list's own state may claim that character. | The language's specials must not hide a separator silently. A value's own state is the business of its spec. |
| D7 | Each key has an `ArgumentSpec` for its value, and one spec serves unknown keys. The value's parser is called right after the key-value separator, under the list's state plus the spec's delta. | "Each key should simply be allowed to have its own parser, all the way." |
| D8 | After a value, only whitespace may stand before the entry separator or the end. Anything else is one error that names the key. The parser then reads on to the next entry separator and keeps what it read. | The list parser must find its place again after any value parser. |
| D9 | The default value parser reads a braced group, or plain content up to the entry separator. It carries its own brace pair. | A braced value must work even where the argument's state reads `{` as a character. |
| D10 | Two flags control whitespace, one for keys and one for values. Both are on by default. | Keys and values are separate concerns. |
| D11 | An empty stretch, or one that holds only whitespace and comments, makes no entry. Its group in the tree has no key, and the reader skips it. [changed by the owner's ruling on the tree shape] | The tree stays span-tiled with ordinary noise nodes. |
| D12 | The list is a group without a class. Its children are entry groups without a class, closed by the entry separator. The key is a group without a class and with empty delimiters, always. The value is a standalone-arguments node, and the key-value separator is a characters node in the region of its argument. [changed by the owner's ruling on the tree shape] | The reader never guesses: it reads recorded data only. A callable appears only where an argument spec really ran, and the value keeps the full argument record. |
| D13 | Arguments on their own are a `Callable` node with an empty name. The language supplies the callable type and the syntax record. | The tree laws already admit this node. In the latexlike family the specials form fits unchanged. |
| D14 | The node's spec is a core spec with dynamic argument specs and an **owner**. It serializes through the owner. The serializer, the tree driver and the tree format do not change. | An argument spec has no by-value form ([§dd-dr:instance-not-lookup]). The owner is an object that the reading program can find again. |
| D15 | The reader returns a borrowed view, not a `KeyVals`. | `KeyVals` owns a copied tree. Consumers need the document's own nodes. |

## 3. Reading rules

### 3.1 Configuration

| Setting | Values | Default |
|---|---|---|
| Delimiters | a group class of the state (`{…}`), or the parser's own rules (`[…]`), as `GroupArgumentParser` takes them | required |
| Optional | absent silently when no opening delimiter follows; otherwise a missing argument is `MissingMandatoryArgument` | mandatory |
| Adjacent | as `require_adjacent()` of the group parsers | off |
| Entry separator | one `char` | `,` |
| Key-value separator | one `char`, or none | `=` |
| Plain form | off, or on with an optional class for the look-through of a lone brace group | off |
| Keys must be characters | on or off | off |
| Trim key whitespace | on or off | on |
| Trim value whitespace | on or off | on |
| Value spec of a known key | key text → `Arc<ArgumentSpec<L>>` | none |
| Value spec of an unknown key | `Arc<ArgumentSpec<L>>` | the default value parser, no delta |
| Brace pair of the default value | a group class of the state, or the parser's own rules | required if values can occur |
| Standalone-arguments form | callable type and syntax record (section 4.4) | required if values can occur |
| Content state delta | a `ParsingStateDelta`, applied between the delimiters of the list (section 13, point 5) | none |
| Content state delta in nested groups | inherited, or not applied to the groups that the list opens itself | inherited |

The parser validates its configuration where it runs and reports
`ImplementationErrorKind::MisconfiguredParser`, as the other standard parsers do:
duplicate keys, the two separators equal, a separator that is a whitespace character, a
key-value separator without the standalone-arguments form, an empty rule list in `any_of`,
and an empty rule list for the brace pair where values can occur. [corrected during the
build]

### 3.2 Opening and absence

The parser opens as the group argument parsers do: the leading noise scan (or the
adjacency peek), then the opening delimiter of the configured class or rules. With no
opening delimiter the argument is absent, and nothing is consumed. There is no
single-expression fallback.

### 3.3 Stretches

Inside the list, the parser reads one **stretch** at a time with the standard content
loop, under the list's interior state. A stretch ends, with the token not consumed, at:

1. a top-level character token equal to the entry separator;
2. a top-level character token equal to the key-value separator, if one is configured;
3. the list's own closing delimiter;
4. the end of the input, or a closing delimiter of another group.

"Top-level" is what the content loop tests at its own nesting level. A group or an
invocation inside a stretch is consumed whole by its own parser, so a separator inside
it is content. Whatever a nested parser consumes is never looked at again.

Cases 3 and 4 end the list. Case 4 is an unclosed list: the parser reports
`UnclosedGroup` exactly as `GroupParser` does, and the list group records an empty
closing delimiter.

### 3.4 The plain form

With the plain form on, the parser looks at how the **first** stretch ends:

- **It ends at the list's end** (case 3 or 4 above). No separator stands at top level.
  The argument is a plain value. Its nodes are the stretch's nodes, exactly as read. No
  whitespace is trimmed and no node is cut.
- **It ends at a separator.** The argument is a list, and the stretch is its first key.

With the plain form off, the argument is always a list.

The plain value is recorded exactly as `OptionalGroupArgumentParser` records it (for
delimiters of a group class: as `GroupArgumentParser` records a group): the same group
node, the same children, the same content designation, and the look-through of a lone
brace group if a class is configured for it. The first stretch is the same read under
the same states. The equality holds only for a driver that keeps the standard group parser
(section 13, point 3). [corrected during the build]

| Written, plain form on | Read as |
|---|---|
| `[My tag]` | plain value `My tag` |
| `[{one,two}]` | plain value `one,two` (lone brace group looked through) |
| `[one,two]` | list: keys `one`, `two` |
| `[tag=x]` | list: key `tag`, value `x` |
| `[]` | plain value, empty |

### 3.5 Keys

In a list, each stretch is a key.

- **Empty stretch.** A stretch with no node, or with only whitespace and comments, that
  ends at the entry separator or at the end of the list makes no entry. Its nodes stay
  in the tree, in a group without a key (section 4.1). [changed by the owner's ruling on the tree shape]
- **Empty key.** The same stretch followed by the key-value separator makes an entry
  with an empty key.
- **Trimming.** With key trimming on, whitespace and comments at both ends of the
  stretch are not part of the key (section 4.3 says where they go). Whitespace means
  `char::is_whitespace`. A paragraph break that the driver records as whitespace
  characters is trimmed like other whitespace, around keys and values. With trimming off,
  the key is the stretch as read. [corrected during the build]
- **Characters only.** With that option on, a key that holds a node other than a
  `Chars` node is the error `KeyNotPlainCharacters`, reported at the first such node.
  In a tolerant parse the entry stays as it was read.
- **Key text.** The text of a key is its nodes flattened by the rule of
  `extract::content_as_chars`: characters contribute their text, comments are skipped,
  groups and lists contribute their children, and a callable means the key has no text.
  Nothing is trimmed beyond what key trimming removed from the tree.

What follows the key decides the entry:

- the entry separator or the end of the list: the key is **bare**, and the entry has no
  value;
- the key-value separator: a value follows (section 3.6).

### 3.6 Values

1. **The spec.** The parser looks the key text up among the known keys. A key that is
   not known, or that has no text, uses the spec for unknown keys.
2. **The state.** The value's state is the list's interior state with the spec's
   `parsing_state_delta` applied. The interior state still expects the list's closing
   delimiter, so a value parser cannot run past the end of the list unless its delta
   says so.
3. **The call.** The parser calls `spec.parser.parse_argument(cx, &spec)` right after
   the key-value separator, as `parse_declared_arguments` calls an argument parser. The
   value parser owns its leading whitespace, as every argument parser does.
4. **The record.** The result goes into a standalone-arguments node (section 4.4):
   provided with its nodes, content designation and ext. `key=` is provided and empty, also
   if the value parser reported the argument absent: the key-value separator stands in the
   argument's region, and an absent argument has none. A bare key has no such node. [changed by the owner's ruling on the tree shape]

After the value (D8):

- **Value trimming on.** The parser scans whitespace and comments. The entry separator
  or the end of the list must follow.
- **Value trimming off.** The entry separator or the end of the list must follow
  directly, with no whitespace before it.
- **Otherwise** the parser reports `UnexpectedContentAfterValue`, with the key text (the
  key as written, if it has no text), at the first token that should not be there. In a
  tolerant parse it reads on with the content loop to the next top-level entry separator
  or the end of the list and keeps the nodes in the entry. It continues from the end that
  this run found and does not read that token again, because a state effect in the content
  may have changed how the token reads. [corrected during the build]

The list parser reports this error, the characters-only error and the unclosed list. It
does not report an unknown key or a missing value.

### 3.7 The default value parser

It is an `ArgumentParser` of its own type, created by the list parser from the list's
settings: the entry separator, value trimming and the brace pair. A key whose value only
needs another parsing state uses it with a delta in its `ArgumentSpec`.

1. **Leading noise.** With trimming on it runs the standard noise scan under its own
   state. `code=%x` under a raw-text state shows why the state is its own. The scan also
   skips whitespace that this state reads as characters, since a raw-text state has no
   whitespace rules; the scan after a value does the same. [corrected during the build]
2. **Braced.** If the next token opens a group of the configured brace pair, the value
   is that group, and its content is the group's children. With trimming off, the brace
   must follow the key-value separator directly.
3. **Plain.** Otherwise the value is what the content loop reads up to the first
   top-level entry separator or the end of the list. With trimming on, whitespace and
   comments at both ends are outside the content. With trimming off, the content is
   everything that was read.
4. **Never absent.** An empty value is provided, with empty content.

The brace pair is either a group class of the state, or rules of the parser's own.
In the class form, only group rules that the state itself declares delimit a value. The
list's own `[…]` is a temporary rule and does not, so `key=[x]y` in a `[…]` list is plain
content. Rules of its own are installed as temporary group rules for the value, in addition
to the temporary rules already in force, but only where the value's state does not already
read the same pair with the same class; otherwise the list's `]` would stay a delimiter in
`title=\textbf{a]b}`. Inside a group of an installed rule, only that pair stays temporary.
A braced value then works whatever the argument's state does with braces, and a brace
pair also protects a separator inside a plain value. [corrected during the build]

| Written, trimming on | Read as |
|---|---|
| `key = {my value} , other=2` | braced value `my value`, then `other` |
| `key={ a }` | braced value `␣a␣`, with its spaces |
| `key=my value , other=2` | plain value `my value` |
| `key={a,b}` | braced value `a,b` |
| `key=a{b,c}d` | plain value `a{b,c}d` |
| `key=` | provided, empty |
| `key={a} b`, `key={a}{b}` | `UnexpectedContentAfterValue` |

### 3.8 A key with a parser of its own

Any `ArgumentParser` can read a value. The only condition is D8.

- `see={sec:a, eq:b}`: the key `see` has this same list parser as its value parser,
  with `{…}` as delimiters and no key-value separator.
- `style={color=red, width=2}`: the same, with a key-value separator and keys of its
  own.
- `code=|a,b|`: a verbatim parser.

A key with such a parser has no plain value. `see=sec:a` gives the diagnostic of the
value parser (a missing argument), then `UnexpectedContentAfterValue` for `sec:a`.

### 3.9 Separators and the language's own syntax

A separator is found as a character token (D5). So:

- **A state that reads the separator character as something else hides it.** That can
  be a specials trigger, a command escape, a comment start or a group delimiter.
- **The list's own state.** The parser cannot change how its state tokenizes. It warns
  instead (D6): when a specials token whose text begins with a separator stands at the
  top level of a key stretch or of a default plain value, and the list's interior state
  may claim that character (`state.trigger_chars()`, `TriggerChars::may_start`), the
  parser records the warning `SeparatorReadAsSpecials` at that token. For the entry
  separator this covers key stretches, default plain values, and the token right after any
  value, where the error `UnexpectedContentAfterValue` follows the warning; for the
  key-value separator, key stretches. [corrected during the build]
- **The plain form.** No warning is recorded for an argument that turns out to be a
  plain value: the specials reading is the right one there.
- **A value's own state.** If only the value's delta makes the character a specials
  trigger, no warning is recorded. The spec's author decided it.

### 3.10 Diagnostics

| Condition (proposed name) | Id | Severity | Span | Tolerant parse |
|---|---|---|---|---|
| `UnexpectedContentAfterValue { key }` | `core.arguments.unexpected-content-after-value` | error | the first token after the value that is neither whitespace nor a separator; the whitespace itself, if it alone is the problem (value trimming off) [corrected during the build] | reads on to the next entry separator, keeps the nodes in the entry |
| `KeyNotPlainCharacters` | `core.arguments.key-not-plain-characters` | error | the first node of the key that is not characters | the entry stays as read |
| `SeparatorReadAsSpecials { separator, specials }` | `core.arguments.separator-read-as-specials` | warning | the specials token | nothing changes |
| `UnclosedGroup` (existing) | `core.groups.unclosed-group` | error | as `GroupParser` | as `GroupParser` |
| `MissingMandatoryArgument` (existing) | | error | as `GroupArgumentParser` | absent |

Errors go through `ParseContext::recover`. The warning is pushed on the session's
diagnostics with the live frames, as `parse_construct` pushes
`DescentLimitApproaching`. It never aborts a parse.

## 4. Tree shape

### 4.1 A list

[changed by the owner's ruling on the tree shape]

For `\item[tag = {My tag}, x]` with both trimming flags on:

```
Group "[" "]"      no class         the list
├─ Group "" ","    no class         entry      span: tag = {My tag},
│   ├─ Group "" "" no class         key        span: tag     children: Chars "tag"
│   └─ Callable "" (standalone)     value      span: ␣=␣{My tag}
│        arg 0   region: Chars " ", Chars "=", Chars " ", Group {My tag}
│                content: My tag    spec: the value spec of `tag`
└─ Group "" ""     no class         entry      span: ␣x
    ├─ Chars " "                    noise before the key
    └─ Group "" "" no class         key        children: Chars "x"
```

- **The list** is the group of the argument, with its delimiters as written and without a
  class. Its children are entry groups and nothing else.
- **An entry group** is `GroupData::untyped("", <separator>)`: the closing delimiter is the
  entry separator as written, or empty for the last stretch. There is one per stretch. A
  stretch that a separator ends always has its group, even an empty one; the last stretch
  has one only if it holds at least one node. So `[a,,b]` has three children and two
  entries, `[a,]` one child, `[a, ]` two children and one entry, `[]` none, `[ ]` one child
  and no entry.
- **An entry group holds all nodes of its stretch**, and its span is the whole stretch with
  the separator. After an `UnexpectedContentAfterValue`, the nodes read up to the next entry
  separator follow the value node.
- **A key** is `GroupData::untyped("", "")` over the key's nodes. An empty key is a
  group with no child and an empty span. A stretch of noise alone has no key group.
- **A value** follows its key immediately. Its argument's region is the noise before the
  key-value separator, the separator as a one-character `Chars` node, then what the value's
  parser returned. The content is what that parser designated.
- **A bare key** has no value node. `key=` has a value node with empty content. The two
  differ in the tree. A value parser that reported the argument absent gives the same as an
  empty value.
- **A list as a value** is the same shape one level down: the value node's argument
  holds a list group.
- **Separators as text.** They are recorded as a place in the source where the language
  obeys span tiling, and as owned text otherwise.

### 4.2 The plain form, and how to tell the two forms apart

[changed by the owner's ruling on the tree shape]

The plain form has the tree of `OptionalGroupArgumentParser`: the group with the class of its
delimiter rule, its children as read, and a content designation that names the children of
the group (or of the lone brace group).

In both forms the content is the children of a group (`ContentNodes::InChildrenOf`). The
**class of this group** tells the forms apart:

| Form | Content of the argument | Class of the content parent |
|---|---|---|
| plain | the children of the group, or of the lone brace group | the class of the delimiter rule |
| list | all children of the list group: the entry groups | none |

### 4.3 Where whitespace and comments go

[changed by the owner's ruling on the tree shape]

The rules keep every byte in exactly one child, so the tree stays span-tiled.

| Noise | With trimming on | With trimming off |
|---|---|---|
| before a key | a child of the entry, before the key group | inside the key group |
| after a bare key | a child of the entry, after the key group | inside the key group |
| between a key and the key-value separator | in the region of the value, before the separator node | inside the key group |
| before a value | in the region of the value, after the separator node | part of the value's content (default parser) |
| after a plain value of the default parser | in the region of the value, after the content | part of the value's content |
| after any other value, before the entry separator | a child of the entry, after the value node | not allowed (`UnexpectedContentAfterValue`) |
| an empty or noise-only stretch | children of its entry group, which has no key | the same |

Trimming cuts a `Chars` node at its edge where the content loop merged whitespace with
characters. Owned text is not cut in a language that obeys span tiling: its whitespace stays
in the key or value (section 6.4). [corrected during the build]

### 4.4 Arguments on their own

The value node is a `Callable` node:

| Field | Value |
|---|---|
| `callable_type` | supplied by the language |
| `name` | empty |
| `spec` | a `StandaloneArgumentsSpec` (below) |
| `arguments` | one `ParsedArgument`: the value spec, the region, the content designation, the ext; always provided in a list [changed by the owner's ruling on the tree shape] |
| `slots` | none |
| `invocation_syntax` | supplied by the language |
| children | exactly the nodes of the argument region |
| span | the span of its children, from the end of the key on; the key-value separator is one of them [changed by the owner's ruling on the tree shape] |

The parser stages it with `ParseContext::stage_node`. `stage_invocation` does not
apply: there is no trigger token.

**What the language supplies** is the pair of the callable type and the syntax record,
as one plain value. In the latexlike family this is the specials form:
`CallableTypeId::specials_callable()` with `LatexlikeInvocationSyntax::specials_form()`.
The preset's pin for specials ("the name is a byte prefix of the node's span") holds
trivially for an empty name, and the source recomposer emits the children only. The
preset needs no change. Paragraph-break nodes are the precedent of specials nodes that
no specials trigger produced: a consumer recognizes such a node by its spec.

**`StandaloneArgumentsSpec<L>`** is a new core `CallableSpec`:

- It is created at parse time by the parser that stages the node.
- It holds its argument specs, here the one value spec, and returns them from
  `arguments()`. The node's parsed argument #0 is then the spec's declared argument #0.
- It holds an **owner**: `Option<Arc<dyn CallableSpec<L>>>`, the callable spec whose
  arguments were being parsed (section 6.6). Package 2 uses it.
- No name is meant to resolve to it. If a provider holds it all the same, its invocation
  parser reports `MisconfiguredParser` at the trigger token. [corrected during the build]
- Within one run of the list parser, entries that share a value spec share one
  `StandaloneArgumentsSpec`.

A consumer recognizes a standalone-arguments node by the type of its spec
(`ArgumentParser` and `CallableSpec` both support downcasting through `Any`).

## 5. Proposed public API

All names are proposals (section 0).

```rust
// techy::core::constructs

/// The syntax of a key-value list. Fixed when the parser is created, because the
/// default value parser is built from it.
pub struct KeyValsSyntax<L: Lang> {
    pub entry_separator: char,                 // ','
    pub key_value_separator: Option<char>,     // Some('=')
    pub trim_key_whitespace: bool,             // true
    pub trim_value_whitespace: bool,           // true
    pub value_group: KeyValsValueGroup<L>,     // the brace pair of the default value
}

impl<L: Lang> KeyValsSyntax<L> {
    /// The defaults above, for this brace pair. [added during the build]
    pub fn new(value_group: KeyValsValueGroup<L>) -> KeyValsSyntax<L>;
}

pub enum KeyValsValueGroup<L: Lang> {
    Class(L::GroupTypeId),
    Rules(Vec<Arc<GroupRule<L>>>),
}

pub struct KeyValsArgumentParser<L: Lang> { /* … */ }

impl<L: LangHasGroups> KeyValsArgumentParser<L> {
    /// Delimited by any group of class `group_type` of the state. Mandatory.
    pub fn new(group_type: L::GroupTypeId, syntax: KeyValsSyntax<L>) -> Self;
    /// Delimited by one of the parser's own rules. Mandatory.
    pub fn any_of(rules: impl IntoIterator<Item = Arc<GroupRule<L>>>, syntax: KeyValsSyntax<L>) -> Self;
    pub fn optional(self) -> Self;
    pub fn require_adjacent(self) -> Self;
    pub fn with_plain_form(self, unwrap_lone_group: Option<L::GroupTypeId>) -> Self;
    pub fn with_keys_as_plain_characters(self) -> Self;
    pub fn with_standalone_arguments_form(self, form: StandaloneArgumentsForm<L>) -> Self;
    pub fn with_key(self, key: impl Into<Box<str>>, value: Arc<ArgumentSpec<L>>) -> Self;
    pub fn with_unknown_key_value(self, value: Arc<ArgumentSpec<L>>) -> Self;
    /// The default value parser of this list, to build a value spec with a state delta:
    /// `ArgumentSpec::new(parser.value_parser(), "eq").with_state_delta(math)`.
    pub fn value_parser(&self) -> Arc<KeyValsValueArgumentParser<L>>;
}

/// The default parser of a value. Created by a `KeyValsArgumentParser` only.
pub struct KeyValsValueArgumentParser<L: Lang> { /* … */ }

/// What the language records on a standalone-arguments node.
pub struct StandaloneArgumentsForm<L: Lang> {
    pub callable_type: L::CallableTypeId,
    pub invocation_syntax: L::InvocationSyntax,
}

// techy::core::specs
pub struct StandaloneArgumentsSpec<L: Lang> { /* owner, arguments */ }

// ParseContext
pub fn with_arguments_owner<R>(&mut self, owner: &Arc<dyn CallableSpec<L>>, f: impl FnOnce(&mut Self) -> R) -> R;
pub fn arguments_owner(&self) -> Option<Arc<dyn CallableSpec<L>>>;
```

```rust
// techy::extract

/// What a key-value argument holds: a plain value, or a list.
pub enum KeyValsArgument<'t, L: Lang, A = ()> {
    Plain(NodeSlice<'t, L, A>),
    List(ParsedKeyVals<'t, L, A>),
}

/// Reads argument `index` of `node`. `None` if the argument is absent, or if it is provided
/// with empty content in no group. [ruled by the owner after the review]
pub fn keyvals_argument<'t, L: Lang, A>(node: NodeRef<'t, L, A>, index: usize)
    -> Result<Option<KeyValsArgument<'t, L, A>>, ExtractError>;

/// Reads a list from its group node, which has no class. For a value that is itself a
/// key-value argument, use `keyvals_argument(value.node(), 0)`.
/// [changed by the owner's ruling on the tree shape]
pub fn parsed_keyvals<'t, L: Lang, A>(list: NodeRef<'t, L, A>)
    -> Result<ParsedKeyVals<'t, L, A>, ExtractError>;

impl ParsedKeyVals<'t, L, A> {
    pub fn list(&self) -> NodeRef<'t, L, A>;
    pub fn len(&self) -> usize;                 // entries, duplicates counted
    pub fn is_empty(&self) -> bool;
    pub fn entry(&self, i: usize) -> Option<ParsedKeyValEntry<'t, L, A>>;
    pub fn iter(&self) -> impl Iterator<Item = ParsedKeyValEntry<'t, L, A>>;
    /// The last entry whose key text is `key`. Entries whose key has no text are skipped.
    pub fn get(&self, key: &str) -> Option<ParsedKeyValEntry<'t, L, A>>;
}

impl ParsedKeyValEntry<'t, L, A> {
    pub fn node(&self) -> NodeRef<'t, L, A>;            // the entry group, separator included
    pub fn key_node(&self) -> NodeRef<'t, L, A>;        // the key group
    pub fn key_nodes(&self) -> NodeSlice<'t, L, A>;
    pub fn key(&self) -> Result<Cow<'t, str>, ExtractError>;   // NonCharsContent if no text
    pub fn value(&self) -> Option<ParsedKeyValValue<'t, L, A>>; // None for a bare key
}

impl ParsedKeyValValue<'t, L, A> {
    pub fn node(&self) -> NodeRef<'t, L, A>;            // the standalone node, with the `=`
    pub fn spec(&self) -> &'t Arc<ArgumentSpec<L>>;
    pub fn nodes(&self) -> Option<NodeSlice<'t, L, A>>;    // the argument's region
    pub fn content(&self) -> Option<NodeSlice<'t, L, A>>;  // the designated content
    pub fn ext(&self) -> Option<&'t ArgumentExt<L>>;
}
```

Notes on the reader:

- It reads node data and the structure of section 4, never spans, and it never recognizes a
  separator by its text. [changed by the owner's ruling on the tree shape]
  - `keyvals_argument`: an absent argument is `None`. If the content is the children of a
    group with a class, it is a plain value; of a group without a class, a list, read by
    `parsed_keyvals`. Content in no group is `UnexpectedContent`; empty content in no group
    is `None`, because no key-value argument was written. [ruled by the owner after the review]
  - `parsed_keyvals`: the node must be a group without a class, and every child an entry
    group (no class, empty opening delimiter). In an entry group, noise aside, the first
    node must be a key group (no class, empty delimiters), and the next one, if any, a
    callable with a `StandaloneArgumentsSpec` and exactly one argument. What follows the
    value is not checked. An entry group of noise alone is skipped.
  - Anything else is `ExtractError::UnexpectedContent` at the first node that does not fit.
- `keyvals_argument` on a node that is not a callable, or with an index beyond the
  arguments, returns the new variants `ExtractError::NotACallable` and
  `ExtractError::ArgumentIndexOutOfRange`. An argument whose content is a single token is
  `UnexpectedContent`, not a plain value. [corrected during the build]
- It must accept a tree that a rewrite changed inside a key or inside a value: other
  nodes in the key group, merged or trimmed characters nodes.
- The views are `Copy` wrappers over `NodeRef`. They build nothing.
- The preset gains one small helper, `latexlike::standalone_arguments_form`, that returns
  the `StandaloneArgumentsForm` of the specials form for a family language. [corrected
  during the build]

## 6. Implementation notes for work package 1

### 6.1 Placement

- A new file `techy/src/constructs/keyvals_parser.rs` for the list parser, the default
  value parser, the three conditions and the tests. Export the public items from
  `core/constructs.rs`.
- `StandaloneArgumentsSpec` beside `StdCallableSpec` in `techy/src/spec/`, exported
  from `core/specs.rs`. `StandaloneArgumentsForm` with the parser.
- The reader in `techy/src/extract.rs`.
- Bounds as the sibling parsers have them: `L: LangHasGroups`, `ArgumentExt<L>: Default`,
  `L::InvocationSyntax: FromInvocation<L>` (required by `parse_nodes`).

### 6.2 Machinery to reuse

| Need | Existing piece |
|---|---|
| leading noise, adjacency, absence | `scan_argument_noise`, `peek_adjacent_argument`, `stage_pre_space`, `missing_mandatory` |
| the parser's own delimiters | `probe_minted_group` in `argument_parsers.rs` (make it visible in `constructs`) |
| the group shell | the body of `GroupParser::parse`: `group_interior_state`, the `group` frame, `UnclosedGroup`, `node_text_content`, the staging of the group node. `TerminatedArgumentParser` is the precedent of a parser that stages its group itself |
| a stretch | `ParseContext::parse_nodes` with `TokenStopKind::Predicate`, and the resume pattern documented on `parse_nodes` |
| calling a value parser | the body of `parse_declared_arguments`: `derive_state`, `with_frame`, `with_parsing_state`, `parse_argument` |
| a wrapper group | `EmbellishmentsArgumentParser`: `GroupData::untyped`, and its span computation for both values of `OBEYS_SPAN_TILING` |
| key text during the parse | `ParseContext::staged_nodes`, with the flattening rule of `extract::content_as_chars` written over `StagedNodeView` |

### 6.3 The interior loop

```
enter the list: contents state → interior state (expects the list's close) → group frame
loop:
    run the content loop under the interior state
        stop predicate: a Char token equal to a separator → stop, not consumed;
                        remember which separator matched (a Cell);
                        remember each Specials token that begins with a separator (for D6)
    how the run ended:
        own close (StopCause::UnexpectedGroupClose whose delimiter is the list's close),
        or end of input, or a foreign close:
            first stretch, plain form on, no separator seen → plain value: done
            otherwise → make the bare-key entry (if the stretch is a key) and finish
        entry separator → stage the entry group with the separator as its closing
            delimiter, also for a stretch without a key; consume it
        key-value separator → make the key; stage the separator node; consume it;
            read the value (3.6); stage the value node, with the noise before the separator
            and the separator in its region; check what follows (D8)
        [changed by the owner's ruling on the tree shape]
close the list: consume the own close, or report UnclosedGroup; stage the list group
```

Points to get right:

- **The stop token.** The run leaves it unconsumed at its own start, with its
  pre-space already flushed into the preceding nodes. Record the separator from the
  span in `StopCause::TokenCondition`, and move the reader with the `after` position.
  For a close, read the delimiter off the span in `StopCause::UnexpectedGroupClose`; do
  not peek the token again under another state.
- **Every run starts from the interior state.** State effects of an invocation inside
  one stretch or value do not carry to the next entry (section 11). The plain form is a
  single run, so it behaves as an ordinary group interior.
- **The first stretch with the plain form on** must not be touched before the form is
  known: no trimming, no cut. Record the D6 candidates and discard them if the form is
  plain.
- **After a value**, `scan_argument_noise` leaves the next token's pre-space unstaged.
  Stage it with `stage_pre_space` before consuming a separator or the close. On the
  error path the content loop reads that pre-space itself.
- **The value's state** derives from the interior state, so it keeps the expected close
  and the parser's own delimiter rules. A set of temporary rules in a delta replaces the
  whole list: when the default value parser installs its brace rules, it must add them
  to the temporary rules that are in force.
- **The D6 qualifier inside the default value parser.** The default value parser does
  not see the list's state. Let the list parser call it through an inherent method that
  takes the qualifier; `parse_argument` calls the same method with the qualifier off.
- **Frames.** Use the same `group` frame as `GroupParser`, so the diagnostics of a
  plain value carry the same traceback as under `OptionalGroupArgumentParser`. Parse a
  value under `FrameTitle::Quoted { label: "value of key", name: <the key's span> }`.
- **Descent guard.** The content loop does not count nested lists: a value is read between
  two content runs, not inside one. The list therefore runs as a private construct through
  `ParseContext::parse_construct`, as a group does, and the guard counts that level.
  [corrected during the build]
- **`can_match_empty`** is `true` for an optional parser and `false` for a mandatory
  one. The default value parser answers `true`.

### 6.4 Cutting a characters node at its edge

The content loop builds maximal `Chars` nodes: the whitespace before a separator is part
of the node that precedes it. Trimming needs that whitespace as a node of its own. Write
one private helper that cuts a staged `Chars` node in two at a byte offset:

- It reads the node through `cx.staged_nodes()` and stages two new `Chars` nodes with
  `cx.stage_node`, under the state the original node recorded. The original node is not
  claimed, and the tree builder drops it, as it drops the speculative nodes of an absent
  argument.
- For span-backed content it records the two exact sub-spans. This is the case of every
  language that obeys span tiling.
- Owned content is not cut where the language obeys span tiling: two siblings with one
  span would break the tiling law. The generated whitespace stays in the key or value
  (ruled by Philippe). In a language without span tiling, the helper records the two owned
  pieces, each with the whole span of the original node, as `extract` does for a piece cut
  out of owned content. [corrected during the build]

The edge noise of a stretch is then: its leading and trailing nodes that are comments or
whitespace-only `Chars` nodes, and the whitespace cut off the first and the last `Chars`
node of what remains.

### 6.5 A language with `OBEYS_SPAN_TILING = false`

Follow `EmbellishmentsArgumentParser`: where the language obeys span tiling, compute the
span of a wrapper group from its children; otherwise take the span that the reader
describes between two stream positions (`ParseContext::source_span_within`). The span of an
entry that a separator ends is always the range from the start of the stretch to the end of
the separator. [changed by the owner's ruling on the tree shape] Record a separator with
`node_text_content`-style data, never by assuming that a span spells the character.

### 6.6 The arguments owner

A parser does not know today which callable it parses an argument for. Add this one
fact to the parse:

- `ParserSession` keeps a private stack of owners, beside the frame stack and the state
  stack. `ParseContext::with_arguments_owner` pushes for the duration of a closure, and
  `ParseContext::arguments_owner` returns the innermost one.
- `parse_declared_arguments` sets the callable spec it was given as the owner while
  each argument is parsed. A custom invocation parser that calls argument parsers
  itself sets it the same way.
- The list parser reads the owner when it creates a `StandaloneArgumentsSpec`. With no
  owner known, the spec has none; the tree parses and reads as usual.

No public struct gains a field.

## 7. Work package 2: serialization

### 7.1 The principle

A parsed argument is plain data except its spec, which holds a parser. techy writes such
an object as an identity and resolves it to the live instance when reading
([§dd-dr:instance-not-lookup]). Today the only reference to an argument spec is
"argument #i of the node's callable spec", and a callable spec is found again through
its provenance stamp.

For a standalone-arguments node this rule already holds on the node: its parsed argument
is the declared argument of its `StandaloneArgumentsSpec`. What remains is to write the
`StandaloneArgumentsSpec` itself. It does so through its **owner**, an object that the
reading program can find again and that can find the argument specs again.

The serializer engine, the tree driver and the tree format do not change, and they
learn nothing about lists.

### 7.2 The pieces

1. **Two hooks on `CallableSpec`**, with defaults, bounded `where L: SerializableLang`:
   - `serialize_owned_argument_spec(&self, argument_spec, cx) -> Result<SerialValue, SerializeError>`
   - `deserialize_owned_argument_spec(&self, value, cx) -> Result<Arc<ArgumentSpec<L>>, DeserializeError>`

   The default looks in `self.arguments()`. A declared argument spec that is the very
   `Arc` is written as its index. Otherwise the default asks each declared argument's
   parser (hook 2) and writes the index with the parser's value. Reading reverses this.
2. **Two hooks on `ArgumentParser`**, with defaults:
   - `serialize_nested_argument_spec(&self, argument_spec, cx) -> Result<Option<SerialValue>, SerializeError>`; the default answers `None`: the spec is not one of this parser's.
   - `deserialize_nested_argument_spec(&self, value, cx) -> Result<Arc<ArgumentSpec<L>>, DeserializeError>`; the default is an error.
3. **The list parser's answers.** It compares the `Arc` with its key table and with the
   unknown-key spec, and writes the slot: the key, or "unknown". If none matches, it
   asks the parser of each of its value specs and writes the slot with that value. A
   list as a value resolves this way, one level at a time. A direct match is written bare
   (`{"key": …}`, `"unknown"`; an index for the owner), a nested match as
   `{"slot", "nested"}` or `{"argument", "nested"}`. The search asks each value spec once
   and refuses more than 64 open lists with `NestingTooDeep`, because a custom parser can
   lead a list back to itself. Its record is user data of the session, under a private
   type. [corrected during the build]
4. **`StandaloneArgumentsSpec` as an object of the specs table**, under a new core
   identifier (proposed `core.standalone-arguments-spec`):
   `{"owner": <index into specs>, "arguments": [<value from the owner>, …]}`. Writing
   interns the owner and asks it for each value. Reading resolves the owner entry and
   asks it for each argument spec. Register the reader in `register_core_readers`. The
   engine already supports an entry that refers to another entry of its table, and
   reports a cycle as an error. The spec has an iterative `Drop`, because serialized data
   can hold a chain of owners of any length. [corrected during the build]
5. **Errors.** A spec without an owner, and an owner that cannot identify an argument
   spec, are typed write errors. A value that the owner cannot resolve is a typed read
   error. Add the variants; do not reuse `ArgumentSpecOutOfBand`, whose message is about
   the index rule. They are `SerializeError::MissingArgumentsOwner`,
   `SerializeError::UnidentifiedArgumentSpec` and
   `DeserializeError::UnresolvedArgumentSpec`. [corrected during the build]

### 7.3 The owner rule

The owner is an object that the reading program can find again and that answers the two
hooks. Today that is a callable spec: it is the only object that has such an identity
and leads to argument specs. In the common case it is the spec of the enclosing
callable, which the language declares anyway. A construct parser that stages standalone
arguments outside any declared argument names its own spec as the owner, and that spec
overrides the two hooks.

The language declares nothing per key, per list or per language.

## 8. Tests

Parser (strict and tolerant, with `check_tree_invariants` and the preset's checker on
every tree):

- each row of the tables in sections 3.4 and 3.7;
- bare key and `key=`: two different trees; a value parser that reports absent gives a
  provided value with empty content; [changed by the owner's ruling on the tree shape]
- the shape of section 4.1: the children of a list are entry groups only, how many there are
  for empty stretches, the class of the group in both forms, and the spans of entries, keys
  and values; [changed by the owner's ruling on the tree shape]
- empty stretches: `a,,b`, a trailing separator, `a, ,b`, `[=v]`;
- both trimming flags, on and off, with whitespace and comments at every position of
  section 4.3;
- the characters-only option: a group, a command and a comment inside a key;
- separators inside a group, inside an argument of an invocation, inside an environment
  body: all content;
- `UnexpectedContentAfterValue`: the diagnostic names the key, and the parse resumes at
  the next entry;
- a list as a value, key-values as a value, a verbatim value, a value under a raw-text
  delta (`code=%x`), a value under a math delta;
- the default value's own brace pair under an argument state that reads braces as
  characters;
- an unclosed list, at the end of the input and at a foreign close;
- no key-value separator configured: `=` is content of a key;
- **differential test of the plain form:** for a set of inputs without top-level
  separators, the tree and the diagnostics equal those of `OptionalGroupArgumentParser`
  with the same rules;
- the warning of D6: a language with a `,,` specials; no warning for a plain value; no
  warning when only the value's delta claims the character;
- the descent guard counts a deep chain of nested lists;
- misconfigurations are implementation errors, also under tolerant recovery;
- a language with `OBEYS_SPAN_TILING = false` (the in-crate scripted reader);
- the source recomposer of the preset re-emits every test input byte for byte.

Reader:

- entries in order, duplicates kept, `get` answers the last;
- key text, and `NonCharsContent` for one entry without failing the others;
- the two forms through `keyvals_argument`, also for a list as a value; a list group
  through `parsed_keyvals`; [corrected during the build]
- a tree changed by a restage inside a key and inside a value (a placeholder replaced
  by characters, merged characters nodes);
- a restage that replaces the content of a list keeps its delimiters; one that removes a
  value node leaves a bare key; [changed by the owner's ruling on the tree shape]
- the arguments of other parsers through `keyvals_argument`, and hand-built trees that break
  each rule of section 5: `UnexpectedContent` at the first node that does not fit. [changed by the owner's ruling on the tree shape]

Serialization (package 2):

- a round trip of a tree with entries: the argument specs read back are the very `Arc`s
  of the parser's key table;
- a nested list; an unknown key; a tree with two lists that share a parser;
- a standalone-arguments spec without an owner: the typed write error;
- a custom owner that overrides the two hooks.

## 9. Documentation and records

- **Rustdoc** on every new public item, user-facing, with examples. It never refers to
  the developer documents.
- **Module documentation:** the table in `constructs/argument_parsers.rs`, the header of
  `extract.rs`, the facades `core/constructs.rs` and `core/specs.rs`.
- **Guides:** `docs/specs.md` (argument parsers), `docs/node-trees.md` and
  `docs/learn-by-example.md` (the reader, beside `parse_keyval`), `docs/custom-lang.md`
  (the standalone-arguments form that a language supplies), `docs/serialize.md` (the
  owner hooks), and the matching `docs/ai-guide*.md` pages.
- **`docs/panics.md`:** no new panic is expected. If one appears, it needs Philippe's
  approval and an entry there.
- **`dev-docs/ARCHITECTURE.md`:** replace the two "implementation pending" notes in
  [§dd-arch:constructs] and [§dd-arch:serialization] by the description of what was
  built, and describe the reader in [§dd-arch:nodes].
- **`dev-docs/DESIGN_RATIONALE.md`:** the three entries exist. Remove their
  "implementation pending" sentence, and amend them with what the implementation
  taught.
- **`dev-docs/serialize_schema.md`:** the new identifier in section 4.3, and the values
  that the owner and the list parser write.
- **`CLAUDE.md`:** the topology list, where it enumerates the items of `techy::extract`
  and `techy::core::specs`.

## 10. What changes for FLM

*This is the complete report for the FLM build, refreshed after the implementation.
[corrected during the build]*

### 10.1 The request, point by point

Section numbers are those of the request.

| Request | Outcome |
|---|---|
| §3.1 one `ArgumentSpec` per key | as asked: `with_key`, and `with_unknown_key_value` for every other key |
| §3.1 separators | each is one character |
| §3.1 whitespace settings | two flags: keys, values |
| §3.2 rules of the list | as asked; a key may hold any nodes; a new option requires characters |
| §3.3 an entry is a callable named by its key | an entry is a group; its key is a group; its value is a standalone-arguments node (section 10.3). Of the properties of §3.6: property 1 changes, in that the span of an entry node is its whole stretch, with the whitespace and comments around key and value and with the entry separator, while the key and its span are recorded as asked (the key group); property 2 holds, with `value.content()` as the content nodes, since the key-value separator is a node of the value's region outside its content, and with the limit of section 10.3 for a value that its own parser reports as absent; properties 3, 4, 5 and 7 hold. [changed by the owner's ruling on the tree shape] |
| §3.4 plain form when no `=` stands at top level | plain form when **no separator** stands at top level: `\item[Hello, world]` is two keys and needs `\item[{Hello, world}]` |
| §3.5 the reader | a view, as asked. The key text is not trimmed by the reader: key trimming decides what the key holds |
| §3.6 property 6 | holds for every argument that is a plain value, with the limit of section 10.4 |
| §3.7 a brace pair protects | as asked, with the two forms of section 10.4 |
| §3.8 whitespace before the opening brace | governed by the value trimming flag |
| §3.9 a key with a parser of its own | as asked |

### 10.2 What FLM sets up

- **The parser.** `KeyValsArgumentParser::new(class, syntax)` for the delimiters of a group
  class, `any_of(rules, syntax)` for delimiters of its own such as `[…]`. It is mandatory
  unless `optional()` is set. The plain form is off unless `with_plain_form(…)` is set.
- **The standalone-arguments form.** A list with a key-value separator needs
  `with_standalone_arguments_form(…)`. A latexlike language passes
  `latexlike::standalone_arguments_form()`, which is the specials form.
- **Value specs with a state of their own.** `list.value_parser()` returns the default value
  parser, to put into an `ArgumentSpec` with a state delta.
- **A state for the content** (the later request, section 13, point 5).
  `with_content_state_delta(delta)` reads everything between the delimiters of the list under
  the state of the argument plus `delta`. For the targets of `\ref{a,b}`, this is a delta
  that turns commands and specials off. The state delta of the argument's spec is not the
  place for it: it also covers the whitespace and comments before the list. A value that
  needs what the delta turns off turns it on again in the delta of its own spec
  (`enabled: Some(true)`).
- **Groups in the content.** By default a group nested in the list inherits the content state
  delta, so a brace group in a target is read as characters.
  `without_content_state_delta_in_nested_groups()` reads such a group without the delta, as
  FLM code. `CharsGroupArgumentParser`, which reads `\label{…}`, has the opposite default.
- **An expression fallback must be off** in the parser of a value. The parser of a value
  does not know the separators, so a `GroupArgumentParser` with its default fallback reads
  the `,` of `[title=, draft]` as the value.
- **Misconfigurations** (duplicate keys, equal or whitespace separators, no
  standalone-arguments form, an empty rule list) are implementation errors when the parser
  runs, and stop a tolerant parse too.
- **An invocation parser of FLM's own** that calls argument parsers itself wraps each call in
  `cx.with_arguments_owner(spec, …)`. `parse_declared_arguments` and the standard
  invocation parser do it already. Without the call the tree parses and reads, but the
  values have the owner of the enclosing argument or none, and writing them can fail: with
  `SerializeError::MissingArgumentsOwner` where there is none, and usually with
  `SerializeError::UnidentifiedArgumentSpec` where it is the wrong one.

### 10.3 The tree, and reading it

[changed by the owner's ruling on the tree shape]

**The tree of a list**, for `\kv[a = 1, b]`:

```
group "[" … "]"       no class     the list
├─ group "" … ","     no class     entry  "a = 1,"
│  ├─ group "" … ""   no class     key:   Chars "a"
│  └─ callable ""                  value  " = 1"
│       region:  " "  "="  " "  "1"       content: "1"
└─ group "" … ""      no class     entry  " b"
   ├─ Chars " "
   └─ group "" … ""   no class     key:   Chars "b"
```

- **A list group has no class.** `group_type()` is `None`, and the delimiters are those
  written. In the plain form the group has the class of its delimiter rule. FLM code that
  finds the `[…]` of an argument by its class finds it for a plain value only.
- **The missing class does not identify a list among all groups.** Embellishments are groups
  without a class, too. Find lists through the argument.
- **The content of a list argument** (`argument_content_nodes`) is its entry groups, as the
  content of a plain value is the nodes inside its group. The delimiters are outside in both
  forms.
- **An entry group** holds its whole stretch. Its closing delimiter is the entry separator,
  or empty if the end of the list ends it. A stretch without a key (`[a,,b]`, `[a, ]`) has a group of this
  form, too, and is no entry.
- **The span of an entry node** is the whole stretch: whitespace and comments around key and
  value, and the separator. To point a diagnostic at a key or a value, use the span of
  `key_node()` or the content of the value.
- **The span of a value node** begins right after the key and includes the key-value
  separator. `value.nodes()` includes the separator and the noise around it;
  `value.content()` does not.
- **An empty value.** `draft` has no value: `entry.value()` is `None`. `draft=` has a value
  with empty content. A value whose own parser found nothing (`mark=` with an optional star)
  is recorded the same way. To tell the two apart, look at the spec of the value. The value
  view has no `is_provided()`: whether an entry has a value is `entry.value().is_some()`.
  [ruled by the owner after the review]

**The reader.**

- **The entry point is `extract::keyvals_argument(node, index)`.** It returns `None` for an
  absent argument, `KeyValsArgument::Plain(nodes)` or `KeyValsArgument::List(list)`. It reads
  the whole group of a list, also if the content designation covers only a part of its
  children. [ruled by the owner after the review]
- **A value that is itself a key-value argument** is read with
  `keyvals_argument(value.node(), 0)`. If its parser found no list (`style=`), the result is
  `None`; `style={}` is a list without entries. [ruled by the owner after the review]
- **Use the reader only for arguments that a `KeyValsArgumentParser` read.** It cannot tell
  which parser ran. The `{…}` of a `GroupArgumentParser` comes back as a plain value.
- **`get` returns the last entry** of a key. Duplicates, unknown keys and missing values are
  not diagnosed; FLM reports them.
- **What it refuses**, as `ExtractError::UnexpectedContent` at the first node that does not
  fit:
  - an argument with content in no group, such as a single token (empty content in no group
    is `None`); [ruled by the owner after the review]
  - for `parsed_keyvals`, a group with a class, such as `{a}` or the group of a plain value;
  - a child of a list that is not an entry group: characters, comments, whitespace too;
  - an entry whose first node, whitespace and comments aside, is not a key group;
  - a node other than a value next to the key, such as a separator as characters.

  It does not check what follows a value, nor which separators the entries have. A group
  without a class reads as an empty list if it has no children, or if all its children are
  entry groups without a key.

**Passes over the tree.**

- **Unknown nodes.** A pass meets the groups without a class, and value nodes, which are
  callables of the specials form with an empty name. `specials_name()` answers `Some("")`
  for them. Recognize them by the type of their spec, `StandaloneArgumentsSpec`.
- **Inside keys and values** a restage pass may change anything.
- **The content of a list** can be replaced with `restage_argument_with_content`. The
  delimiters stay, and the new content must be entry groups.
- **Entries** can be dropped or put in another order. Each carries its own separator, and
  an entry that the end of the list ends has none. If such an entry is no longer the last one,
  it needs a separator to be written back correctly.
- **A value** keeps its key-value separator if the content of its argument is replaced. If its
  node is dropped, the key is bare.

### 10.4 Limits to know

- **The plain form and a driver with its own group parser.** The list stages its own group.
  If FLM's driver overrides `make_group_parser`, that parser does not run for the group of a
  key-value argument, in either form, and the plain form then differs from what
  `OptionalGroupArgumentParser` gives. Groups inside the list go through the driver
  (section 13, point 3).
- **Blank lines.** techy reports nothing of its own for a paragraph break in a list, and will
  not (section 13, point 1). If FLM refuses them, it defines its own condition and reports it
  when it reads the entries. With the preset's default paragraph-break style, a blank line is
  whitespace and is trimmed. If the driver records paragraph breaks as callables
  (`ParagraphBreakStyle::Specials`), a blank line is content of the key or value, after a
  braced value it is `UnexpectedContentAfterValue`, and in a key that must be plain characters
  it is `KeyNotPlainCharacters`.
- **Blank lines as plain whitespace.** A language gets this in either style if it turns the
  paragraph rules off in the state delta of the argument (`ParagraphOverrides::disable()`).
  The delta covers the whole argument: a paragraph inside the braces of a value is lost as
  well, and the opening delimiter may follow a blank line. Where braces should protect a
  paragraph, do not use it.
- **Specials that begin with a separator** (`,,`) hide it, and the parser records the warning
  `SeparatorReadAsSpecials`. Right after a value, specials that begin with the entry separator
  give this warning and then the error `UnexpectedContentAfterValue`, both at the specials;
  a strict parse stops at the error. What follows a value is read under the state of the
  list: with a raw-text value, `[code=a,,b]` is such a case (section 13, point 2).
- **The brace pair of a value.** `KeyValsValueGroup::Class` counts only group rules that the
  state declares: under a state that reads braces as characters a value has no protection,
  and the list's own `[…]` never delimits a value. `KeyValsValueGroup::Rules` works under
  every state, with one limit: under a state that does not read the braces itself, a braced
  argument of a command protects a separator but not the closing delimiter of the list, so
  `[code=\b{a]b}]` ends at the first `]`.
- **What the nested-groups setting covers.** A group in a key, in a plain value, in the
  content after a value, and in a value that the default value parser reads, with the braces
  of such a value; the delta of the value's own spec stays in force there. It does not cover
  the arguments of a command, nor a value with a parser of another type, a nested list
  included: these keep the delta, with the groups in them.
- **Limits of the nested-groups setting.** Whether a group opens at all is decided under the
  delta: if the delta turns the group rules off, `{` is a character. A group starts from the
  state at the beginning of its key or value, so a definition made earlier in the same key or
  value is unknown inside it. With both settings, a scope operation that fails in the delta
  of a value's spec is reported twice for a value that holds a group. Temporary group rules
  in the delta end at the opening delimiter of the list: group rules for the content go in
  `GroupOverrides::rules`.
- **Leaving math mode inside a nested group.** The content of the list still encloses its
  nested groups. A nested group can be in math mode where the content is not: the delta
  leaves math mode, or the delta of a value's spec enters it. A command in such a group that
  leaves math mode (`Event::ExitMathContext`) returns to the state of the content, with the
  delta. Where the delta only restricts what is read and no value enters math mode, this
  does not occur.
- **State effects do not cross entries.** A definition made in one entry is unknown in the
  next.
- **Generated text is not cut.** Whitespace at the end of text that a construct generated,
  rather than read from the source, stays in the key or value.
- **Depth.** Every nested list counts for the descent guard.

### 10.5 Serialization

- FLM declares nothing for keys, lists or value nodes. A value node is written through its
  owner, the callable spec of the argument that holds the list, and reading returns the
  argument specs that the reading program's callable holds.
- The owner itself must be serializable, which for the shipped spec types means a provenance
  stamp, as for every other callable of the tree.
- The reading program needs a list with the same keys. A key that its parser has no spec for
  is `DeserializeError::UnresolvedArgumentSpec`.
- A parser of FLM's own that holds argument specs and stages standalone arguments with them
  overrides `serialize_nested_argument_spec` and `deserialize_nested_argument_spec`. It must
  hold these specs: a spec created anew in every parse cannot be written
  (`SerializeError::UnidentifiedArgumentSpec`).
- A reading session needs the core readers (`register_core_readers`), which the preset's
  `register` calls. Segments written before this feature read as before.

## 11. Points chosen by default in this brief

Philippe has not decided these. Each is the choice this brief makes.

1. **All names** of section 5 and of the conditions. The build added these names:
   `KeyValsSyntax::new`, `latexlike::standalone_arguments_form`,
   `ExtractError::NotACallable`, `ExtractError::ArgumentIndexOutOfRange`,
   `SerializeError::MissingArgumentsOwner`, `SerializeError::UnidentifiedArgumentSpec` and
   `DeserializeError::UnresolvedArgumentSpec`. [corrected during the build]
   The later request added `KeyValsArgumentParser::with_content_state_delta` and
   `KeyValsArgumentParser::without_content_state_delta_in_nested_groups`.
   [added with the content state]
2. **Telling the forms apart** by the class of the content's group (section 4.2): ruled, see
   section 13, point 4. [changed by the owner's ruling on the tree shape]
3. **Syntax settings are fixed at construction** (`KeyValsSyntax`), because the default
   value parser is built from them. The other options are builder methods.
4. **State effects do not cross entries**: every stretch and every value starts from the
   list's interior state.
5. **Whitespace is `char::is_whitespace`**, and comments at the edge of a key or of a
   plain value count as noise.
6. **Neither the reader nor the key lookup trims.** Key trimming decides what the key
   group holds.
7. **Key text follows the flattening rule of `content_as_chars`**, during the parse and
   in the reader, so `{tag}=x` is the key `tag`.
8. **With value trimming off**, whitespace between a braced or custom value and the
   entry separator is `UnexpectedContentAfterValue`.
9. **The placement of noise** of section 4.3: ruled with the tree shape. The trailing
   whitespace of a default plain value stays inside the value node. [changed by the owner's ruling on the tree shape]
10. **`[=v]`** makes an entry with an empty key.
11. **A value parser that reports absent** gives a value node whose argument is provided, with
    empty content: the separator needs a region. Ruled so: for the list, the key-value
    separator means that the value is given (section 13, point 4).
    [changed by the owner's ruling on the tree shape]
12. **The unknown-key spec defaults** to the default value parser with no delta.
13. **The claimed-separator warning** looks at the first character of a specials token
    only. A specials trigger that contains a separator later is not detected.
14. **The preset** gains a helper for the standalone-arguments form and nothing else.
15. **Settled during the build, for the owner to confirm.** The supervisor accepted these
    points without a ruling. The text of a departure stands where it is marked "[corrected during
    the build]" or "[added during the build]". Two points have no such mark: the heading
    slugs are listed only here, and the last point is described in section 10.4.
    - Section 3.1: an empty rule list, in `any_of` or for the brace pair, is a
      misconfiguration.
    - Section 3.6: a key without text is quoted as written in `UnexpectedContentAfterValue`,
      and the list continues from the end that the recovery found, without reading the token
      again.
    - Section 3.7: the noise scans around a value also skip whitespace that the state reads as
      characters.
    - Section 3.7: a value's own brace rules are installed only where the state does not read
      the same pair already, and only that pair stays temporary inside; in the class form the
      list's own delimiters never delimit a value.
    - Section 3.10: the span of `UnexpectedContentAfterValue` is the whitespace, if this alone
      is the problem.
    - Section 4.4: a `StandaloneArgumentsSpec` that a provider holds reports
      `MisconfiguredParser` when it is invoked.
    - Section 5: `KeyValsSyntax::new`, and the helper `latexlike::standalone_arguments_form`.
    - Section 5: a nested key-value argument is read with `keyvals_argument(value.node(), 0)`.
      `parsed_keyvals` refuses one in the plain form. [changed by the owner's ruling on the tree shape]
    - Section 5: `ExtractError::NotACallable` and `ExtractError::ArgumentIndexOutOfRange`, and
      content that is a single token is `UnexpectedContent`. Empty content in no group is
      `None`. [ruled by the owner after the review]
    - Section 6.3: the list runs as a construct through `parse_construct`, so the descent guard
      counts nested lists.
    - Section 7.2: the wire form of the list parser's slots, the limit of 64 open lists
      (`NestingTooDeep`), and the iterative `Drop` of `StandaloneArgumentsSpec`.
    - Section 7.2: the error variants `MissingArgumentsOwner`, `UnidentifiedArgumentSpec` and
      `UnresolvedArgumentSpec`.
    - The new heading slugs in the guides: `specs#key-value-arguments`,
      `node_trees#key-value-lists`, `custom_lang#arguments-on-their-own` and
      `serialize#arguments-on-their-own`.
    - The serializer keeps the record of a running search in the user data of the session,
      under a private type.
    - A value's own delimiters do not protect the closing delimiter of the list inside an
      argument of a callable, under a state that does not read those delimiters.
    - The content state (section 13, point 5): a group that is read without the delta starts
      from the state that the match of the opening delimiter yields, as the nested groups of
      `CharsGroupArgumentParser` start from the outer state. The state of the groups in a
      value is derived where the first group of that value opens, and not for a value without
      one. The states of the list stay among the enclosing states of its nested groups
      (section 10.4). [added with the content state]

## 12. Release

- The work adds types, functions and defaulted trait methods. No existing public item
  changes, and no public struct gains a field. Verify this before the release.
- FLM requires `techy = "0.2.0"`, which accepts a 0.2.x release and not 0.3.0. The
  version number is Philippe's decision.
- FLM's second work package starts once a release carries package 1. Package 2 can
  follow in the same release or in a later one.

## 13. Open points and rulings

Philippe has ruled on points 1 to 5. Point 6 is open. The register states points 1 to 3
and 5 in [§dd-dr:keyvals-argument] and point 4 in [§dd-dr:keyvals-tree-shape].
[changed by the owner's ruling on the tree shape; points 5 and 6 added with the content state]

1. **A paragraph break in a list: ruled.** The core reports nothing of its own for it and
   gets no condition for it; a language that needs one provides it itself.
   - What the driver records for the break decides. Whitespace characters are whitespace. A
     node of its own (`ParagraphBreakStyle::Specials`) is content: of a key, of a value that
     the default value parser reads, or after a complete value (`UnexpectedContentAfterValue`).
   - *Rejected:* a core condition (`ParagraphBreakInKeyVals`); treating a break that is a
     callable as noise at the edges of keys and values.
2. **The token after a value: ruled.**
   - The list reads it under its own state, also after a default plain value that stopped at a
     separator under the value's state. With `,,` as specials of the list and a raw-text
     value, `[code=a,,b]` gives `UnexpectedContentAfterValue` at `,,`.
   - If the token is specials that begin with the entry separator, the warning
     `SeparatorReadAsSpecials` is recorded at it, before the error. Specials that begin with
     the key-value separator get no warning there.
   - *Rejected:* accepting the end that the default plain value found.
3. **The group of the list: ruled, "at least for now".** The list stages its own group,
   `ParseDriver::make_group_parser` does not see it, and the plain form equals
   `OptionalGroupArgumentParser` only for a driver that keeps the standard group parser. This
   is documented.
   - *Rejected for now:* a driver hook for the list's group.
4. **The tree of a list and the reader: ruled.** [changed by the owner's ruling on the tree shape]
   - *Refused:* a reader that takes a characters node among the entries for a separator by its
     text. "This is a poor workaround. Not good. Never guess."
   - *The ruling:* "The proposed node structure is good, using group nodes with no class." The
     list is a group without a class. Its children are entry groups without a class, closed by
     the entry separator. The key-value separator belongs to the region of the value's
     argument. The content of the argument is the children of its group in both forms, and the
     class of the group tells the forms apart (section 4).
   - The reader reads recorded data only and reports what does not fit (section 5).
   - *Rejected:* a class of its own for the list group; the other alternatives stand in
     [§dd-dr:keyvals-tree-shape].
   - *Ruled afterwards:* a value whose parser reports it as absent is recorded as provided,
     with empty content. The list's record does not know what the value's parser takes for
     provided, and for a list the key-value separator means that the value is given.
   - *Ruled afterwards:* `keyvals_argument` answers `None` for a provided argument whose
     content is empty and in no group. The parser always requires delimiters, so no key-value
     argument was written, and a valid input such as `[style=]` is no error. Content in no
     group stays `UnexpectedContent` at the first content node. [ruled by the owner after the review]
   - *Ruled afterwards:* a content designation that covers only a part of the children of a
     list group stays as built: the reader goes by the group and reads all of it.
     [ruled by the owner after the review]
5. **The state of the content: ruled.** A later request of FLM: "A parsing state for the
   interior of a list and for its nested groups." Philippe: "Build your version of request 1
   as recommended." The three recommended choices:
   - *Scope.* The delta covers the whole content, not the keys alone: keys, the token after a
     value, and the base of each value's own delta.
   - *Which groups can be read without it.* Every group that the list's own reading opens: in
     a key, in a default plain value, and the braces of a default braced value. The arguments
     of commands and a language's own value parser are not affected, and a value's own delta
     stays in force inside.
   - *Default.* Nested groups inherit the delta.
6. **Group classes for the list, the entry and the key: not built, and not ruled.** The same
   request asked for them, as a minor point, so that a tree dump can tell these groups from
   others. The advice given was against it: the class of a group is the class of a delimiter
   rule of the language, and the reader tells a list from the plain form by the missing class
   ([§dd-dr:keyvals-tree-shape]). A dump that knows the argument can label these nodes
   through the reader: `keyvals_argument` answers `List` for a list, and its entries give
   the entry, key and value nodes.
