# AI guide: definitions

Condensed reference: defining macros, environments, and specials for
latexlike languages. Compressed from
[Defining macros, environments, and specials](crate::guide::specs) (the full
chapter). Terms: a **callable** is anything invoked by name in the source
(macros, environments, specials in LaTeX vocabulary); a **spec** is a value
describing a callable's arguments and behavior; a **package** is an immutable
collection of definitions; the **parsing state** is the immutable snapshot of
everything that can vary during a parse (definitions, token rules, mode), and
a **delta** ([`ParsingStateDelta`](crate::core::ParsingStateDelta)) is a
plain value describing a state change.

techy ships almost no definitions: only `\begin`/`\end`
([`builtin_package`](crate::latexlike::builtin_package)). Everything else —
`\emph` included — is unresolvable until registered. Opt-in toy package for
prototyping only:
[`minidefs::minilatex_package()`](crate::latexlike::minidefs::minilatex_package).

## Registration

Build a [`Package`](crate::core::specs::Package), register specs, seed the
initial parsing state with it. Two registration forms:

| Form | Use |
|---|---|
| [`define_macro(name, codes)`](crate::core::specs::Package::define_macro) / [`define_environment(name, codes)`](crate::core::specs::Package::define_environment) | one-liners; pair callable type and spec type correctly by construction |
| [`insert(callable_type, name, spec)`](crate::core::specs::Package::insert) / [`insert_specials(callable_type, trigger, spec)`](crate::core::specs::Package::insert_specials) | general form; needed for non-default argument configurations, behaviors, custom specs |

```rust
use techy::core::{Language, ParsingState};
use techy::core::specs::Package;
use techy::error::Recovery;
use techy::latexlike::{
    argument_specs_named, CallableType, Latexlike, LatexlikeDriver, MacroSpec,
};

let mut package: Package<Latexlike> = Package::new("mydefs");
package.define_macro("emph", ["m"]).unwrap();
package.define_environment("quotation", ["o"]).unwrap();
// General form, with named arguments (unlocks by-name access):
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

Resolution model: definitions live on a stack of providers searched
innermost-first
([scopes and packages](crate::guide::concepts_overview#scopes-and-packages)).
Loading a package that redefines a name shadows the definition below it —
that is the entire override model; there is no separate mechanism.

## Argument codes

One code string per argument, `xparse`-style, resolved eagerly by
[`argument_specs`](crate::latexlike::argument_specs) (list form,
`["o", "m"]`) or
[`argument_specs_from_str`](crate::latexlike::argument_specs_from_str)
(compact whole-spec string, `"om"` — the form pylatexenc's spec database
uses). A malformed code is an `Err` at construction time, not at parse time.
Full table (from the [`argument_specs`](crate::latexlike::argument_specs)
documentation):

| Code | Argument |
|---|---|
| `m` or `{` | mandatory `{…}` group, **with** the single-expression fallback (`\frac12` reads two one-character arguments) |
| `o` or `[` | optional `[…]` group |
| `s` or `*` | optional `*` marker |
| `t<c>` | optional single-character marker `<c>` |
| `r<c1><c2>` | required group delimited `<c1>`…`<c2>` (no expression fallback) |
| `d<c1><c2>` | optional group delimited `<c1>`…`<c2>` |
| `v` / `v<c1><c2>` | delimited verbatim (`\verb`-style); auto-matched or prescribed delimiters |
| `e{<chars>}` | embellishments: one marker per character, each followed immediately by an expression, any order, each at most once |
| `AnyDelimited` / `AnyDelimitedOptional` | group delimited by any of `{}` `[]` `()` `<>` (list-form-only word codes) |
| `BracedOnly` | mandatory content-class group with the expression fallback **off** (list-form-only word code) |

**Names**: [`argument_specs_named`](crate::latexlike::argument_specs_named)
takes `(code, name)` pairs; named arguments unlock
[`argument_content_nodes_named`](crate::core::node::NodeRef::argument_content_nodes_named)
and siblings — the robust access path (its error contract distinguishes a
misspelled name from an absent argument).

**Typed alternative**: each code resolves to a configured argument-parser
value ([`GroupArgumentParser`](crate::core::constructs::GroupArgumentParser),
[`OptionalGroupArgumentParser`](crate::core::constructs::OptionalGroupArgumentParser),
…) which you can build directly into
[`ArgumentSpec`](crate::core::specs::ArgumentSpec)s — that is also how
per-argument parsing-state deltas are attached (a `\text`-style argument
that restores the enclosing non-math context: recipe on
[`Event::ExitMathContext`](crate::latexlike::Event)), and how parsers that
no code selects are reached — e.g.
[`TerminatedArgumentParser`](crate::core::constructs::TerminatedArgumentParser)
for content up to a fixed terminator (`\phf … \endphf`, code spans, raw
strings; raw vs parsed is the argument spec's state delta, e.g.
`TokenRulesOverrides::disable_all()`), and
[`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser)
for `[key=value, key]` (next section).

## Key-value arguments

[`KeyValsArgumentParser`](crate::core::constructs::KeyValsArgumentParser)
reads `key=value, key, …` during the parse; entries, keys, and values become
nodes of the tree, and each key can have a value parser of its own. No
argument code selects it. Read the result with
[`extract::keyvals_argument`](crate::extract::keyvals_argument)
([AI guide: node trees](crate::guide::ai_guide_trees#key-value-lists)).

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
let list = KeyValsArgumentParser::any_of(            // `[…]`; `::new(class, syntax)` for `{…}`
    [pair("[", "]")],
    KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")])), // `,` `=`, trimming on
)
.optional()                                          // default: mandatory
.with_standalone_arguments_form(standalone_arguments_form()); // required if values can occur

// A value parser of its own (`BracedOnly`, not `m`), and the default one in math mode:
let title = argument_specs(["BracedOnly"]).unwrap().remove(0);
let formula = ArgumentSpec::new(list.value_parser(), "formula")
    .with_state_delta(ParsingStateDelta::new().mode(Mode::Math));
let list = list.with_key("title", title).with_key("formula", Arc::new(formula));

let mut package: Package<Latexlike> = Package::new("mydefs");
package.insert(
    CallableType::Macro,
    "plot",
    MacroSpec::new(vec![Arc::new(ArgumentSpec::new(list, "options"))]),
);
let language: Language<Latexlike> = Language::new(
    LatexlikeDriver::new(Recovery::Strict),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);
let result = language.parse(r"\plot[title={A, B}, formula=x+y, width = 5cm, draft]").unwrap();
let plot = result.tree.root().child(0).unwrap();
let Some(KeyValsArgument::List(options)) = extract::keyvals_argument(plot, 0).unwrap() else {
    panic!("this argument is a list")
};
let content = |key: &str| options.get(key).unwrap().value().unwrap().content().unwrap();
assert_eq!(content("title").source_text(), Some("A, B"));
assert_eq!(content("formula").first().unwrap().parsing_state().mode(), Mode::Math);
assert_eq!(content("width").source_text(), Some("5cm"));
assert!(options.get("draft").unwrap().value().is_none()); // bare key
```

| Setting | Effect |
|---|---|
| [`KeyValsSyntax`](crate::core::constructs::KeyValsSyntax) | fixed at construction: `entry_separator`, `key_value_separator` (`None` = keys only, as in `\cite{a,b}`), `trim_key_whitespace`, `trim_value_whitespace`, `value_group` |
| [`KeyValsValueGroup::Class`](crate::core::constructs::KeyValsValueGroup::Class) / [`Rules`](crate::core::constructs::KeyValsValueGroup::Rules) | delimiters that protect a value (`title={a, b}`): `Class` = group rules that the state itself declares, so no protection where the state reads braces as characters; `Rules` = the list's own pairs, working under every state |
| [`with_key`](crate::core::constructs::KeyValsArgumentParser::with_key) / [`with_unknown_key_value`](crate::core::constructs::KeyValsArgumentParser::with_unknown_key_value) | `Arc<ArgumentSpec>` for the value of one key / of every other key (default: the default value parser). Any argument parser works, another `KeyValsArgumentParser` included |
| [`value_parser`](crate::core::constructs::KeyValsArgumentParser::value_parser) | the list's default value parser, to combine with a state delta |
| [`with_content_state_delta`](crate::core::constructs::KeyValsArgumentParser::with_content_state_delta) | a state delta for everything between the delimiters of the list (commands and specials off: `\` and `~` are characters in keys, but `$` still opens a group and `%` a comment). The scan for the opening delimiter is not under it, unlike under the delta of the argument's spec; the delta of a value's spec is applied on top |
| [`without_content_state_delta_in_nested_groups`](crate::core::constructs::KeyValsArgumentParser::without_content_state_delta_in_nested_groups) | groups nested in the list are read without that delta; arguments of callables and values with a parser of another type keep it |
| [`with_plain_form(unwrap)`](crate::core::constructs::KeyValsArgumentParser::with_plain_form) | an argument with **no top-level separator** is a plain value: `[My tag]`. `[Hello, world]` stays a list of two keys; with `Some(GroupType::Content)`, `[{Hello, world}]` is the plain value `Hello, world`. Without the setting, `[My tag]` is a list with one key |
| [`with_keys_as_plain_characters`](crate::core::constructs::KeyValsArgumentParser::with_keys_as_plain_characters) | a group, callable, or comment inside a key is [`KeyNotPlainCharacters`](crate::core::constructs::KeyNotPlainCharacters) |

Rules and pitfalls:

- Next to other arguments (`\plot[…]{…}`), append the specs of the codes:
  `arguments.extend(argument_specs(["m"]).unwrap())`, then
  `MacroSpec::new(arguments)`.
- **A value parser must not have a single-expression fallback.** It does not
  know the separators: under the code `m`, `[title=, draft]` makes the comma
  the value of `title`, and the error, if any, is reported at `draft`. Use
  `BracedOnly` or
  [`with_expression_fallback(false)`](crate::core::constructs::GroupArgumentParser::with_expression_fallback).
- **Unknown keys, repeated keys, and missing values are not reported.** Check
  them when reading the list.
- **Paragraph breaks are not reported.** Default style: whitespace, trimmed.
  [`ParagraphBreakStyle::Specials`](crate::latexlike::ParagraphBreakStyle::Specials):
  a node, so content of the key or value, and `UnexpectedContentAfterValue` after a
  complete value (`{a}`). To refuse them, check when reading the list. To make
  blank lines plain whitespace in either style, use
  [`ParagraphOverrides::disable`](crate::core::token::ParagraphOverrides::disable)
  in the content state delta; it reaches inside `{…}`, too, unless
  `without_content_state_delta_in_nested_groups` is set. In the state delta of the
  *argument's* spec, it always does, and it also lets the list open after a blank line.
- After a value, only whitespace and comments may precede the next entry
  separator; `[title={a} b]` is
  [`UnexpectedContentAfterValue`](crate::core::constructs::UnexpectedContentAfterValue).
- Separators inside a group or a callable's argument are content. A separator
  that begins specials (`,,`) separates nothing: warning
  [`SeparatorReadAsSpecials`](crate::core::constructs::SeparatorReadAsSpecials).
  Right after a value, specials that begin with the *entry* separator
  (`[title={a},,b]`) give this warning and then the error
  `UnexpectedContentAfterValue` at the same place; other specials give the error only.
- Stray separators make no entries: `[a, , b,]` has two.
- State changes made in one entry (a definition, say) do not reach the next.
- Misconfiguration (a key given twice, equal or whitespace separators, an empty
  rule list, no standalone-arguments form) is an implementation error when the
  parser *runs*, in tolerant parses too.

## Spec types

| Type | Registered under | Notes |
|---|---|---|
| [`MacroSpec`](crate::latexlike::MacroSpec) | `CallableType::Macro` | argument list as plain data; optional sibling after-effect via [`with_after_effect`](crate::latexlike::MacroSpec::with_after_effect) — a state delta every invocation leaves behind for the content following it (`\newcommand`-style definitions), no custom parser needed |
| [`EnvironmentSpec`](crate::latexlike::EnvironmentSpec) | `CallableType::Environment` | arguments parsed after `\begin{name}`, plus body behavior |
| [`SpecialsSpec`](crate::latexlike::SpecialsSpec) | `CallableType::Specials`, via [`insert_specials`](crate::core::specs::Package::insert_specials) | trigger sequence is the registration key, not stored in the spec; longest trigger match wins |

These are conveniences: any
[`CallableSpec`](crate::core::specs::CallableSpec) implementation can be
registered, including specs that take over parsing of their invocation
entirely (`\verb`-like) — see
[Custom construct parsers](crate::guide::construct_parsers).

## Environment body behavior

An environment's definition can change how its whole body parses.

**Mode change** —
[`with_body_delta`](crate::latexlike::EnvironmentSpec::with_body_delta)
installs a delta for the body's extent (`equation`-like → math mode):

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

**Verbatim body** — for bodies that must not be tokenized at all, register
[`EnvironmentSpec::from_behavior`](crate::latexlike::EnvironmentSpec::from_behavior)
with [`VerbatimBehavior`](crate::latexlike::VerbatimBehavior) (reads raw
text up to the literal `\end{name}`); general custom body handling is the
[`EnvironmentBehavior`](crate::latexlike::EnvironmentBehavior) trait. The
`\verb` macro shape is not a behavior but an argument code: `v`.

## Scoped and body-scoped definitions

Definitions need not be document-global. An environment body can push its
own package — the definitions revert structurally when the body ends
(shipped exemplar: [`minidefs`](crate::latexlike::minidefs)' `\item`,
defined only inside `itemize`/`enumerate` bodies):

```rust
use std::sync::Arc;
use techy::core::specs::{Package, ScopeOp, SpecsProvider};
use techy::core::{Language, ParsingState, ParsingStateDelta};
use techy::error::Recovery;
use techy::latexlike::{CallableType, EnvironmentSpec, Latexlike, LatexlikeDriver};

let mut note_defs: Package<Latexlike> = Package::new("mydefs.note");
note_defs.define_macro("note", ["m"]).unwrap();
let note_defs: Arc<dyn SpecsProvider<Latexlike>> = Arc::new(note_defs);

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
assert!(language.parse(r"\begin{notes}\note{a}\end{notes}").is_ok());
assert!(language.parse(r"\note{a}").is_err()); // gone outside the body
```

Mid-parse changes at the sibling level (`\newcommand`-style constructs):
the mutable-by-replacement provider is
[`Scope`](crate::core::specs::Scope), addressed by
[`ScopeOp`](crate::core::specs::ScopeOp) /
[`DefinitionOp`](crate::core::specs::DefinitionOp) operations carried on
parsing-state deltas returned by construct parsers.

**Mode-restricted visibility**: a whole package or a single entry can be
visible only in certain parsing modes (math-only scripts, text-only
ligatures) —
[`set_visible_modes`](crate::core::specs::Package::set_visible_modes),
[`insert_in_modes`](crate::core::specs::Package::insert_in_modes).

## Traps

All documented on the API items; all silent:

| Trap | Fact | Defense |
|---|---|---|
| Escape character in a registered name | Command tokens carry the name *without* the escape character; registering `"\\emph"` instead of `"emph"` can never match — the definition is silently unreachable | The unresolved-command diagnostic suggests escape-prefixed near-misses; `check_provider_commands_shadowed_by_escape`, run once on the built providers (no parse runs it), warns when *all* of a provider's commands are escape-shadowed. See [`Package::insert`](crate::core::specs::Package::insert) |
| `m` single-expression fallback | A missing `{…}` group is not diagnosed; the argument silently swallows whatever sibling expression follows | Use the word code `BracedOnly` where arguments are machine-written or config-like, and always for a value in a [key-value list](#key-value-arguments) |
| No spec-type/callable-type cross-check | [`insert`](crate::core::specs::Package::insert) accepts a macro-shaped spec under the environment type — deliberately legitimate (its arguments parse after `\begin{name}`, body takes default handling), so no error flags a *mistaken* pairing | Use the one-liners ([`define_macro`](crate::core::specs::Package::define_macro) / [`define_environment`](crate::core::specs::Package::define_environment)); they make the pairing structural |

## `\input`-like inclusion

techy performs no input/output. Wiring has two opt-in halves — without
either, nothing resolves:

1. **The definition**:
   [`input_macro_spec`](crate::latexlike::input_macro_spec)
   ([`InputMacroSpec`](crate::latexlike::InputMacroSpec)) — never preloaded;
   its two mandatory constructor choices (whether state changes inside the
   included file persist past the `\input`; how the attached content is
   marked) are documented on the item. The reference argument carries plain
   text — `\input{{chap.tex}}` or a callable inside the braces raises
   [`InvalidSourceReferenceArgument`](crate::core::constructs::InvalidSourceReferenceArgument)
   and resolves nothing. An argument list of your own (`\input[options]{file}`,
   another parser for the file name) is
   [`InputMacroSpec::new`](crate::latexlike::InputMacroSpec::new); the reference
   is read from the argument **named `"reference"`**, wherever it stands, and a
   list without one is refused at construction
   ([`NoReferenceArgumentError`](crate::latexlike::NoReferenceArgumentError)).
2. **The resolver**: a [`SourceResolver`](crate::source::SourceResolver)
   configured on the driver
   ([`with_source_resolver`](crate::latexlike::LatexlikeDriver::with_source_resolver)).
   The core never interprets reference strings — path semantics and
   recursion policy belong to the resolver
   ([`check_include_chain`](crate::source::check_include_chain) is the
   ready-made cycle-and-depth check). In-memory resolver for tests:
   [`MapResolver`](crate::source::MapResolver). The standard filesystem
   recipe (doc-tested `DirectoryResolver`) is in
   [the specs chapter](crate::guide::specs#resolving-external-sources-input-like-inclusion).

The resolved content parses at the invocation point into the same tree
(retrieved via the callable's attached slot,
`slot_content_nodes_named("attached")`):

```rust
use techy::core::specs::Package;
use techy::core::{Language, ParsingState};
use techy::error::Recovery;
use techy::latexlike::{
    input_macro_spec, BodyMarker, CallableType, Latexlike, LatexlikeDriver,
};
use techy::source::MapResolver;

let mut resolver = MapResolver::new();
resolver.insert("preamble.tex", "hello {world}");

let mut package: Package<Latexlike> = Package::new("mydefs");
package.insert(
    CallableType::Macro,
    "input",
    input_macro_spec(false, BodyMarker::not_body()),
);
let language = Language::new(
    LatexlikeDriver::new(Recovery::Strict).with_source_resolver(resolver),
    ParsingState::lang_initial_with_packages([package]).expect("seed state"),
);
let result = language.parse(r"a \input{preamble.tex} b").unwrap();
let input = result.tree.root().child(1).unwrap();
assert_eq!(input.span_content(), r"\input{preamble.tex}");
assert_eq!(
    input.slot_content_nodes_named("attached").unwrap().source_text().unwrap(),
    "hello {world}",
);
```

## Beyond latexlike

For a language with its own callable vocabulary, use the general contracts
directly: [`CallableSpec`](crate::core::specs::CallableSpec),
[`ArgumentSpec`](crate::core::specs::ArgumentSpec),
[`SpecsProvider`](crate::core::specs::SpecsProvider) — entry point
[`core::specs`](crate::core::specs); see
[AI guide: custom languages](crate::guide::ai_guide_custom_lang).
