# Defining macros, environments, and specials

techy ships almost no definitions of its own (see
[Language syntax](crate::guide::language_syntax#no-definitions-ship-by-default)):
the macros, environments, and specials your documents use are registered by
you. This chapter shows how, for latexlike languages: a definition is a
**spec** — a value describing a callable's arguments and behavior — registered
under a name in a **package**, and packages are loaded into the parsing state
the parser starts from.

## Packages and registration

A [`Package`](crate::core::specs::Package) is an immutable collection of
definitions: build it once with inserts, then load it wholesale. The quickest
registrations are the one-liners
[`define_macro`](crate::core::specs::Package::define_macro) and
[`define_environment`](crate::core::specs::Package::define_environment),
which take the name and the argument codes (next section). The general form
is [`insert`](crate::core::specs::Package::insert), which takes the callable
type ([`CallableType`](crate::latexlike::CallableType): macro, environment,
or specials), the name, and a spec value you build yourself — that is where
non-default argument configurations and behaviors come in. Loading happens
when the language is built:
[`ParsingState::lang_initial_with_packages`](crate::core::ParsingState::lang_initial_with_packages)
seeds the initial parsing state with your packages.

```rust
use techy::core::{Language, ParsingState};
use techy::core::specs::Package;
use techy::error::Recovery;
use techy::latexlike::{
    argument_specs_named, CallableType, Latexlike, LatexlikeDriver, MacroSpec,
};

let mut package: Package<Latexlike> = Package::new("mydefs");

// One-liners: callable type and spec type paired correctly by construction.
package.define_macro("emph", ["m"]).unwrap();
package.define_environment("quotation", ["o"]).unwrap();

// The same registration spelled out — here with *named* arguments:
package.insert(
    CallableType::Macro,
    "cite",
    MacroSpec::new(argument_specs_named([("o", "detail"), ("m", "keys")]).unwrap()),
);

let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);

let result = language.parse(r"\cite[p. 7]{knuth}").unwrap();
let cite = result.tree.root().child(0).unwrap();
assert_eq!(
    cite.argument_content_nodes_named("keys").unwrap().unwrap().source_text(),
    Some("knuth"),
);
```

Definitions resolve through a stack of providers searched innermost-first
([scopes and packages](crate::guide::concepts_overview#scopes-and-packages)):
loading a package that redefines a name shadows the definition below it —
that is the entire override model. A package, or any single entry in it, can
also be restricted to certain parsing modes (math-only scripts, text-only
ligatures): see
[`set_visible_modes`](crate::core::specs::Package::set_visible_modes) and
[`insert_in_modes`](crate::core::specs::Package::insert_in_modes).

## The spec types

The preset ships three declarative spec types, one per callable type:

- [`MacroSpec`](crate::latexlike::MacroSpec) — a macro's argument list as
  plain data, plus an optional **after-effect**
  ([`with_after_effect`](crate::latexlike::MacroSpec::with_after_effect)): a
  parsing-state change every invocation leaves behind for the content that
  follows it, the way a `\newcommand`-style definition makes a name usable
  for the rest of the group.
- [`EnvironmentSpec`](crate::latexlike::EnvironmentSpec) — an environment's
  arguments (parsed after `\begin{name}`) plus its **body behavior**: how the
  region up to `\end{name}` is handled.
- [`SpecialsSpec`](crate::latexlike::SpecialsSpec) — a specials callable's
  argument list; the trigger sequence is the registration key, passed to
  [`insert_specials`](crate::core::specs::Package::insert_specials), not
  stored in the spec.

```rust
use techy::core::{Language, ParsingState};
use techy::core::specs::Package;
use techy::error::Recovery;
use techy::latexlike::{argument_specs, CallableType, Latexlike, LatexlikeDriver, SpecialsSpec};

let mut package = Package::new("mydefs");
package.insert_specials(
    CallableType::Specials,
    "_",
    SpecialsSpec::new(argument_specs(["m"]).unwrap()),
);
let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);

let result = language.parse("x_{down}").unwrap();
let sub = result.tree.root().child(1).unwrap();
assert_eq!(sub.specials_name(), Some("_"));
assert_eq!(sub.argument_content_nodes(0).unwrap().source_text(), Some("down"));
```

An environment's definition can change how its whole body parses.
[`with_body_delta`](crate::latexlike::EnvironmentSpec::with_body_delta)
installs a [parsing-state
delta](crate::guide::concepts_overview#parsing-state-and-deltas) for the
body's extent — an `equation`-like environment entering math mode is one
line:

```rust
use techy::core::{Language, ParsingState, ParsingStateDelta};
use techy::core::specs::Package;
use techy::error::Recovery;
use techy::latexlike::{CallableType, EnvironmentSpec, Latexlike, LatexlikeDriver, Mode};

let mut package = Package::new("mydefs");
package.insert(
    CallableType::Environment,
    "equation",
    EnvironmentSpec::new(Vec::new())
        .with_body_delta(ParsingStateDelta::new().mode(Mode::Math)),
);
let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);

let result = language.parse(r"\begin{equation}x+y\end{equation}").unwrap();
let body = result.tree.root().child(0).unwrap().body().unwrap();
assert_eq!(body.get(0).unwrap().parsing_state().mode(), Mode::Math);
```

For bodies that must not be tokenized at all — `verbatim`-style environments
— register an
[`EnvironmentSpec::from_behavior`](crate::latexlike::EnvironmentSpec::from_behavior)
with the shipped [`VerbatimBehavior`](crate::latexlike::VerbatimBehavior),
which reads the body as raw text up to the literal `\end{name}`; custom body
handling in general goes through the
[`EnvironmentBehavior`](crate::latexlike::EnvironmentBehavior) trait.

These types are conveniences, not requirements: any
[`CallableSpec`](crate::core::specs::CallableSpec) implementation can be
registered, including specs that take over parsing of their invocation
entirely (`\verb`-like constructs) — see
[Custom construct parsers](crate::guide::construct_parsers).

## Argument codes

Argument structures are declared with short codes, one code per argument, in
the style of LaTeX's `xparse` package:
[`argument_specs(["o", "m"])`](crate::latexlike::argument_specs) declares an
optional `[…]` argument followed by a mandatory one. The most common codes:
`m` (mandatory `{…}` group), `o` (optional `[…]` group), `s` (optional `*`
marker), `v` (delimited verbatim, `\verb`-style). The full code table — the
`t`/`r`/`d`/`e` forms and the word codes — is on
[`argument_specs`](crate::latexlike::argument_specs); the compact whole-spec
string form (`"om"`, as used by pylatexenc's spec database) is
[`argument_specs_from_str`](crate::latexlike::argument_specs_from_str). A
malformed code is reported immediately at construction time, not at parse
time.

**Names**: [`argument_specs_named`](crate::latexlike::argument_specs_named)
takes `(code, name)` pairs, and named arguments unlock the by-name access
family
([`argument_content_nodes_named`](crate::core::node::NodeRef::argument_content_nodes_named)
and siblings) — the robust access path, whose error contract distinguishes a
misspelled name from a merely absent argument.

**The single-expression fallback — a documented trap.** The `m` code keeps
TeX's fallback: if no `{…}` group follows, a single expression is taken
instead (`\frac12` reads two one-character arguments). That also means a
*missing* group is not diagnosed — the argument silently consumes whatever
sibling content follows. Where arguments are machine-written or config-like
and the fallback is unwanted, use the word code `BracedOnly`: the same
mandatory group with the fallback off (see the code table on
[`argument_specs`](crate::latexlike::argument_specs)).

**The typed alternative.** The code factory is convenience, never a
requirement: each code resolves to a configured argument parser
([`GroupArgumentParser`](crate::core::constructs::GroupArgumentParser),
[`OptionalGroupArgumentParser`](crate::core::constructs::OptionalGroupArgumentParser),
…), and you can build
[`ArgumentSpec`](crate::core::specs::ArgumentSpec)s from those parser types
directly — that is also how per-argument parsing-state deltas are attached
(a `\text`-style argument that leaves math mode, for instance; see the
[`ArgumentSpec`](crate::core::specs::ArgumentSpec) documentation), and how
the parsers that no code selects are reached, such as
[`TerminatedArgumentParser`](crate::core::constructs::TerminatedArgumentParser)
for an argument that runs up to a fixed string (`\phf … \endphf`), and
[`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser) for a
list of keys and values, the subject of the next section.

## Key-value arguments

`\includegraphics[width=5cm, angle=90, draft]{…}` takes options as a list of keys
and values. An argument declared with
[`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser) is read
as such a list during the parse: every entry, key and value becomes a node of the
tree, and every key can have a value parser of its own. A plain list such as
`\cite{knuth, lamport}` is the same argument without values.

No argument code stands for this parser, because it needs a configuration. A
complete example, which you can copy and adapt:

```rust
use std::sync::Arc;
use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
use techy::core::specs::{ArgumentSpec, Package};
use techy::core::token::GroupRule;
use techy::core::{Language, ParsingState, ParsingStateDelta};
use techy::error::Recovery;
use techy::extract::{self, KeyValsArgument};
use techy::latexlike::{
    argument_specs, standalone_arguments_form, CallableType, GroupType, Latexlike,
    LatexlikeDriver, MacroSpec, Mode,
};

let pair = |open: &str, close: &str| {
    Arc::new(GroupRule { group_type: GroupType::Content, open: open.into(), close: close.into() })
};

// The list: `[…]`, with `,` and `=` as separators, and `{…}` to protect a value.
let list = KeyValsArgumentParser::any_of(
    [pair("[", "]")],
    KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")])),
)
.optional()
.with_standalone_arguments_form(standalone_arguments_form());

// `caption` takes a braced group and nothing else.
let caption = argument_specs(["BracedOnly"]).unwrap().remove(0);
// `formula` is read like any other value, but in math mode.
let formula = ArgumentSpec::new(list.value_parser(), "formula")
    .with_state_delta(ParsingStateDelta::new().mode(Mode::Math));
let list = list.with_key("caption", caption).with_key("formula", Arc::new(formula));

// `\plot[…]{…}`: the list, then a mandatory argument declared with a code.
let mut arguments = vec![Arc::new(ArgumentSpec::new(list, "options"))];
arguments.extend(argument_specs(["m"]).unwrap());

let mut package: Package<Latexlike> = Package::new("mydefs");
package.insert(CallableType::Macro, "plot", MacroSpec::new(arguments));
let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);

let result = language
    .parse(r"\plot[width = 5cm, caption={Rise, then fall}, formula=x+y, draft]{data.csv}")
    .unwrap();
let plot = result.tree.root().child(0).unwrap();
let Some(KeyValsArgument::List(options)) = extract::keyvals_argument(plot, 0).unwrap() else {
    panic!("this argument is a list")
};
assert_eq!(options.len(), 4);
let content = |key: &str| options.get(key).unwrap().value().unwrap().content().unwrap();
assert_eq!(content("width").source_text(), Some("5cm"));
assert_eq!(content("caption").source_text(), Some("Rise, then fall"));
assert_eq!(content("formula").first().unwrap().parsing_state().mode(), Mode::Math);
assert!(options.get("draft").unwrap().value().is_none()); // a bare key
assert_eq!(plot.argument_content_nodes(1).unwrap().source_text(), Some("data.csv"));
```

[Node trees](crate::guide::node_trees#key-value-lists) describes the reading side,
[`extract::keyvals_argument`](crate::extract::keyvals_argument), and the tree of a list.

**The delimiters.**
[`new`](crate::core::constructs::KeyValsArgumentParser::new) takes any group of a
class, such as `{…}`, and
[`any_of`](crate::core::constructs::KeyValsArgumentParser::any_of) delimiter pairs
of the parser's own, such as `[…]`. The argument is mandatory unless you call
[`optional`](crate::core::constructs::KeyValsArgumentParser::optional), and there
is no single-expression fallback for it.

**The syntax**
([`KeyValsSyntax`](crate::core::constructs::KeyValsSyntax)) is fixed when the
parser is created: the entry separator (`,`), the key-value separator (`=`, or
`None` for a list of keys only), whether whitespace and comments around keys and
around values are left out of them (both on by default), and the delimiters that
can protect a value. These delimiters are either a group class
([`KeyValsValueGroup::Class`](crate::core::constructs::KeyValsValueGroup::Class)),
which works only where the parsing state recognizes the group, or rules of the
list's own
([`KeyValsValueGroup::Rules`](crate::core::constructs::KeyValsValueGroup::Rules)),
which also work under a parsing state that reads the braces as characters. A
separator inside a group, or inside an argument of a callable, is content.

**The form of a value node.** A list with a key-value separator needs
[`with_standalone_arguments_form`](crate::core::constructs::KeyValsArgumentParser::with_standalone_arguments_form):
a value is recorded on a callable node without a name, and the language says which
callable type and invocation syntax stand on it. For a latexlike language, pass
[`latexlike::standalone_arguments_form()`](crate::latexlike::standalone_arguments_form),
as above. For another language, see
[Arguments on their own](crate::guide::custom_lang#arguments-on-their-own).

**Configuration errors.** The builder checks nothing. If this form is missing, a key
is given twice, the separators are equal or whitespace, or a list of delimiter rules
is empty, the parser reports an implementation error each time it runs, even where
the argument is absent. This error stops a tolerant parse as well, so parse one
input that uses the definition to test it.

**Keys** can hold any nodes, unless
[`with_keys_as_plain_characters`](crate::core::constructs::KeyValsArgumentParser::with_keys_as_plain_characters)
is set. Stray separators make no entries: `[a, , b,]` has two.

**Values.** [`with_key`](crate::core::constructs::KeyValsArgumentParser::with_key)
gives a key an [`ArgumentSpec`](crate::core::specs::ArgumentSpec) for its value.
Any argument parser can read a value, another `KeyValsArgumentParser` included
(`style={color=red, width=2}`). The value of every other key is read by the spec
set with
[`with_unknown_key_value`](crate::core::constructs::KeyValsArgumentParser::with_unknown_key_value),
or else by the default value parser. This one reads a group in the protecting
delimiters, as in `caption={a, b}`, or everything up to the next entry separator,
as in `width=5cm`. For a key that only needs another parsing state, combine it
with a state delta, as `formula` does above
([`value_parser`](crate::core::constructs::KeyValsArgumentParser::value_parser)).

A bare key and an empty value are different, and the tree keeps them apart:

| Written | Read as |
|---|---|
| `[draft]` | a **bare key**: the entry has no value |
| `[draft=]` | an **empty value**: the entry has a value, and its content is empty |

A value is also empty if the key has a parser of its own and that parser finds no
argument, for instance `[mark=]` with an optional star as the value of `mark`.

**The parsing state of the content.** A state delta on the argument's own spec
covers the whole argument, including the whitespace and comments before the list. To
change only how the content of the list is read, give the parser a *content state
delta*
([`with_content_state_delta`](crate::core::constructs::KeyValsArgumentParser::with_content_state_delta)).
It applies between the delimiters of the list, and the state delta of a value comes on
top of it. By default, groups nested in the list inherit it. Call
[`without_content_state_delta_in_nested_groups`](crate::core::constructs::KeyValsArgumentParser::without_content_state_delta_in_nested_groups)
to read them without it: a user can then put markup in braces into a list in which `\`
is otherwise a character. This setting covers the groups in keys, in plain values, and in
values that the default value parser reads. A value with a parser of another type, such as
`BracedOnly` for `caption` above, and the arguments of a callable keep the delta, with the
groups in them.

The delta changes only what it names. In the example below, commands and specials are off,
but `$` still opens a math group and `%` still begins a comment. To make them characters,
too, set the group rules
([`GroupOverrides::rules`](crate::core::token::GroupOverrides::rules)) to those that the
list needs, and turn comments off
([`CommentOverrides::disable`](crate::core::token::CommentOverrides::disable)).

```rust
use std::sync::Arc;
use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
use techy::core::specs::{ArgumentSpec, Package};
use techy::core::token::{CommandOverrides, SpecialsOverrides, TokenRulesOverrides};
use techy::core::{Language, ParsingState, ParsingStateDelta};
use techy::error::Recovery;
use techy::extract::{self, KeyValsArgument};
use techy::latexlike::{CallableType, GroupType, Latexlike, LatexlikeDriver, MacroSpec};

// `\cite{…}`: a list of keys, without values, in which `\` and `~` are characters.
let keys = KeyValsArgumentParser::new(
    GroupType::Content,
    KeyValsSyntax {
        key_value_separator: None,
        ..KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content))
    },
)
.with_content_state_delta(ParsingStateDelta::new().rules(TokenRulesOverrides {
    commands: CommandOverrides::disable(),
    specials: SpecialsOverrides::disable(),
    ..TokenRulesOverrides::default()
}))
.without_content_state_delta_in_nested_groups();

let mut package: Package<Latexlike> = Package::new("mydefs");
package.define_macro("emph", ["m"]).unwrap();
package.insert(
    CallableType::Macro,
    "cite",
    MacroSpec::new(vec![Arc::new(ArgumentSpec::new(keys, "keys"))]),
);
let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);

let result = language.parse(r"\cite{doi:a\b~c, manual:{\emph{Title}, 2020}}").unwrap();
let cite = result.tree.root().child(0).unwrap();
let Some(KeyValsArgument::List(keys)) = extract::keyvals_argument(cite, 0).unwrap() else {
    panic!("this argument is a list")
};
let keys: Vec<_> = keys.iter().collect();
assert_eq!(keys.len(), 2);
assert_eq!(keys[0].key().unwrap(), r"doi:a\b~c");
// Characters, and then a group with a macro invocation in it.
let braces = keys[1].key_nodes().get(1).unwrap();
assert_eq!(braces.child(0).unwrap().macro_name(), Some("emph"));
```

**The plain form.** Some arguments take a list or simple content, like the tag in
`\item[My tag]`. With
[`with_plain_form`](crate::core::constructs::KeyValsArgumentParser::with_plain_form),
an argument without a separator at its top level is a plain value, with the nodes
inside the group as its content. Its group has the class of its delimiters, whereas
the group of a list has no class. The class passed to the method is the one of a
lone group to look through, as the code `o` does for `{…}`:

| Written | with `.with_plain_form(Some(GroupType::Content))` |
|---|---|
| `[My tag]` | the plain value `My tag` |
| `[Hello, world]` | a list of the keys `Hello` and `world` |
| `[{Hello, world}]` | the plain value `Hello, world` |
| `[tag=x]` | a list: the key `tag` with the value `x` |

Without the plain form, every argument is a list, and `[My tag]` has the one key
`My tag`.

**What is reported.** Besides a missing mandatory argument and a missing closing
delimiter, the parser has three conditions of its own:

- [`UnexpectedContentAfterValue`](crate::core::constructs::UnexpectedContentAfterValue)
  (error): something other than whitespace and comments follows a value before the
  next entry separator, as in `[caption={a} b]`;
- [`KeyNotPlainCharacters`](crate::core::constructs::KeyNotPlainCharacters)
  (error): a key contains a group, a callable or a comment, in a list that allows
  characters only;
- [`SeparatorReadAsSpecials`](crate::core::constructs::SeparatorReadAsSpecials)
  (warning): the language reads a separator as the beginning of specials, for
  instance of `,,`, so that it does not separate anything. Right after a value, specials
  are unexpected content as well. If they begin with the entry separator, as in
  `[caption={a},,b]`, you get this warning and then the error; other specials give the
  error only.

**What is left to you.** An unknown key, a repeated key and a key without a value
are not reported, because only your definition knows what is allowed. Check them
when you read the list.
[Learn techy by example](crate::guide::learn_by_example#extracting-content) shows
such a loop.

A paragraph break is not reported either. In the preset's default style it is
whitespace, trimmed like other whitespace. Under
[`ParagraphBreakStyle::Specials`](crate::latexlike::ParagraphBreakStyle::Specials) it
is a node, and so it is content of the key or value it stands in, and unexpected
content after a complete value such as `{a}`. If your language does not allow
paragraph breaks in a list, report them when you read the list. If blank lines
should be plain whitespace in either style, turn the paragraph rules off in the
content state delta
([`ParagraphOverrides::disable`](crate::core::token::ParagraphOverrides::disable)).
This covers the whole list, including the inside of `{…}`, unless
`without_content_state_delta_in_nested_groups` is set. In the state delta of the
argument's spec, it covers the inside of `{…}` in every case, and also lets the list open
after a blank line.

**The pitfall: a value parser with a single-expression fallback.** The parser of a
value does not know the separators of the list. If `caption` above had the code
`m`, the empty value in `[caption=, draft]` would be filled by the fallback, which
takes the next single expression: the comma. The comma then separates nothing, and
the error, if there is one, is reported for `draft`. Use `BracedOnly`, or
[`with_expression_fallback(false)`](crate::core::constructs::GroupArgumentParser::with_expression_fallback)
on the parser type, and the missing group is reported instead.

## Scoped and body-scoped definitions

A definition need not be document-global. Because definitions live on the
scope stack of the changeable parsing state, an environment can carry
definitions that exist *only inside its body*: give the environment a body
delta that pushes a package, and the definitions revert when the body ends.
The shipped exemplar is [`minidefs`](crate::latexlike::minidefs)' `\item`,
defined only inside `itemize`/`enumerate` bodies. The same technique with
your own vocabulary:

```rust
use std::sync::Arc;
use techy::core::specs::{Package, ScopeOp, SpecsProvider};
use techy::core::{Language, ParsingState, ParsingStateDelta};
use techy::error::Recovery;
use techy::latexlike::{CallableType, EnvironmentSpec, Latexlike, LatexlikeDriver};

// `\note` lives in its own package…
let mut note_defs: Package<Latexlike> = Package::new("mydefs.note");
note_defs.define_macro("note", ["m"]).unwrap();
let note_defs: Arc<dyn SpecsProvider<Latexlike>> = Arc::new(note_defs);

// …which the `notes` environment's body pushes onto the scope stack.
let mut package: Package<Latexlike> = Package::new("mydefs");
package.insert(
    CallableType::Environment,
    "notes",
    EnvironmentSpec::new(Vec::new()).with_body_delta(
        ParsingStateDelta::new().scope_op(ScopeOp::Push(note_defs)),
    ),
);

let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);

// Inside the body, `\note` resolves; past `\end{notes}`, it is gone again.
assert!(language.parse(r"\begin{notes}\note{a}\end{notes}").is_ok());
assert!(language.parse(r"\note{a}").is_err());
```

Definitions can also be added and removed mid-parse at the sibling level
(`\newcommand`-style constructs): the mutable-by-replacement provider is
[`Scope`](crate::core::specs::Scope), addressed by
[`ScopeOp`](crate::core::specs::ScopeOp) /
[`DefinitionOp`](crate::core::specs::DefinitionOp) operations carried on
parsing-state deltas.

## Registration pitfalls

Two silent traps and one non-check, all documented on the API items:

- **Never include the escape character in a registered name.** Register
  `"emph"`, not `"\\emph"`: command tokens carry their name *without* the
  escape character, so an escape-prefixed registration can never match — the
  definition is silently unreachable. techy defends where the mistake happens: an
  unresolved command's diagnostic suggests escape-prefixed near-misses. To catch it
  before any document uses the commands, run
  [`check_provider_commands_shadowed_by_escape`](crate::core::specs::check_provider_commands_shadowed_by_escape)
  once on the built providers: it warns when all of a provider's commands are
  escape-shadowed. See [`Package::insert`](crate::core::specs::Package::insert).
- **The `m` code's single-expression fallback** can silently consume sibling
  content when a group was intended — see
  [the argument-codes section](#argument-codes) above. As the parser of a value
  in a [key-value list](#key-value-arguments), it can take the separator that
  follows an empty value.
- **Registration performs no spec-type/callable-type cross-check —
  deliberately.** A plain macro-shaped spec registered under the environment
  type is legitimate: its declared arguments parse after `\begin{name}` and
  the body takes the default handling. The one-liners
  ([`define_macro`](crate::core::specs::Package::define_macro) /
  [`define_environment`](crate::core::specs::Package::define_environment))
  make the correct pairing structural in the common case. See
  [`Package::insert`](crate::core::specs::Package::insert).

## Resolving external sources: `\input`-like inclusion

techy performs no input/output of its own; reading files is the calling
application's capability, plugged in through the
[`SourceResolver`](crate::source::SourceResolver) trait. A resolver turns a
reference string (`chapter-one.tex`) into content; it is configured on the
driver
([`with_source_resolver`](crate::latexlike::LatexlikeDriver::with_source_resolver)),
and without one, nothing is ever resolved. The core never interprets
reference strings — path semantics, and recursion policy, belong to the
resolver ([`check_include_chain`](crate::source::check_include_chain) is the
ready-made cycle-and-depth check). For tests and preloaded setups there is
the in-memory [`MapResolver`](crate::source::MapResolver).

The standard filesystem recipe — resolving references against a base
directory on disk:

```rust,no_run
use std::path::PathBuf;
use techy::core::specs::Package;
use techy::core::{Language, ParsingState};
use techy::error::Recovery;
use techy::latexlike::{
    input_macro_spec, BodyMarker, CallableType, Latexlike, LatexlikeDriver,
};
use techy::source::{
    check_include_chain, ResolveError, ResolvedContent, SourceResolver, SourceSpan,
};

/// Resolves references against a base directory on disk.
struct DirectoryResolver {
    base: PathBuf,
}

impl SourceResolver for DirectoryResolver {
    fn resolve(
        &self,
        reference: &str,
        triggered_at: &SourceSpan,
    ) -> Result<ResolvedContent, ResolveError> {
        let path = self.base.join(reference);
        // The canonical path doubles as the include-chain key and the origin label.
        let canonical = path
            .canonicalize()
            .map_err(|error| ResolveError::new(reference, error.to_string()))?;
        // Refuse include cycles and runaway nesting (recursion policy is ours).
        check_include_chain(
            reference,
            &canonical,
            triggered_at,
            |origin: &Option<String>| origin.as_ref().map(PathBuf::from),
            Some(20),
        )?;
        let content = std::fs::read_to_string(&canonical)
            .map_err(|error| ResolveError::new(reference, error.to_string()))?;
        Ok(ResolvedContent::new(content)
            .with_origin(Some(canonical.to_string_lossy().into_owned())))
    }
}

let mut package: Package<Latexlike> = Package::new("mydefs");
package.insert(
    CallableType::Macro,
    "input",
    input_macro_spec(false, BodyMarker::not_body()),
);
let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict)
        .with_source_resolver(DirectoryResolver { base: PathBuf::from("book-src") }),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);
let result = language.parse(r"\input{chapter-one.tex}").unwrap();
```

The `\input` definition itself is the opt-in
[`input_macro_spec`](crate::latexlike::input_macro_spec)
([`InputMacroSpec`](crate::latexlike::InputMacroSpec)): the referenced
content is parsed at the invocation point into the same tree, and the two
mandatory constructor choices — whether state changes made inside the
included file persist past the `\input`, and how the attached content is
marked — are documented on the item. The file-name argument is a chars-group
([`CharsGroupArgumentParser`](crate::core::constructs::CharsGroupArgumentParser)):
its contents read as plain characters, so `\input{my_file.tex}` keeps its
underscore and a command inside the braces is part of the name, not markup.

An invocation shape of your own — an options argument ahead of the file name,
or the file name parsed by another argument parser — is
[`InputMacroSpec::new`](crate::latexlike::InputMacroSpec::new) with the full
argument list. One argument must be named `"reference"`
([`InputMacroSpec::REFERENCE_ARGUMENT_NAME`](crate::latexlike::InputMacroSpec::REFERENCE_ARGUMENT_NAME)):
the file name is read from that argument wherever it stands, and a list
without it is refused when the spec is built
([`NoReferenceArgumentError`](crate::latexlike::NoReferenceArgumentError)).
The other arguments are parsed and staged like any macro's.

```rust
use techy::latexlike::{argument_specs_named, BodyMarker, InputMacroSpec, Latexlike};

// `\include[options]{file}`
let arguments = argument_specs_named::<Latexlike, _, _, _>([
    ("o", "options"),
    ("m", InputMacroSpec::<Latexlike>::REFERENCE_ARGUMENT_NAME),
])
.unwrap();
let include = InputMacroSpec::new(arguments, false, BodyMarker::not_body()).unwrap();
# let _ = include;
```

A resolver that hands over only part of what it read — a file minus a leading
front-matter block the resolver consumed itself, say — keeps line numbers true
to the file with
[`ResolvedContent::with_line_number_offset`](crate::source::ResolvedContent::with_line_number_offset):
the minted source then numbers its first line as the file does. Byte offsets and
spans stay relative to the content handed over.

## Beyond latexlike

Everything above is the latexlike path: preset spec types registered under
the preset's three callable types. For a language with its own callable
vocabulary, the same machinery is used directly — the general contracts are
[`CallableSpec`](crate::core::specs::CallableSpec),
[`ArgumentSpec`](crate::core::specs::ArgumentSpec),
[`SpecsProvider`](crate::core::specs::SpecsProvider), and the
[`core::specs`](crate::core::specs) module is the entry point; the Developer
Guide chapters [The parsing model](crate::guide::parsing_model) and
[Defining a custom language](crate::guide::custom_lang) cover that route.

Read next: [Running the parser](crate::guide::parsing) — recovery policies,
parser settings, and working with diagnostics.
