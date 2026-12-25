# Serializing parses

This chapter introduces [`techy::serialize`](crate::serialize): writing what a
parse produced — the node tree, its parsing states and sources, the specs and
packages it used, the diagnostics — into a format-independent value model, and
rebuilding it elsewhere. It is an introduction to the everyday flow; the
[module documentation](crate::serialize) is the reference (vocabulary, the write
and read paths step by step, every table's layout, the engine, the errors) and
this chapter does not repeat it.

**When you would serialize.** To cache parses (parse many inputs over time,
append each parse to a stream, reread them later without reparsing — a corrupt
cache is a clean error, never a wrong tree); to hand parse results to another
process (a parser service feeding a renderer or a site builder); to pin the
output of a parse in a snapshot test (the rendering is deterministic and
diffable); or simply to inspect a parse as readable JSON.

**The model in one paragraph.** A [`SerdeSession`](crate::serialize::SerdeSession)
holds one *table* per kind of object — sources, states, specs, providers, trees,
diagnostics, parse results — and writes each object into its table **once**,
referring to it everywhere else by its *position*; that is how the sharing a
tree relies on (one state for thousands of nodes, one source for every span)
survives. What a session emits is a [`Segment`](crate::serialize::Segment): for
every table, the entries new since the last emission. The segments one session
emits form a *stream*; positions are numbered across the stream, so a reader
absorbs one stream's segments in order. Nothing here needs a cargo feature;
the optional `serde` feature adds the rendering through serde formats.

## A cache: write today, read tomorrow

The whole flow in one scenario. Today's process parses, serializes the parse
result as its segment's *main entry*, and keeps the segment as one JSON line
(this needs the `serde` feature). Tomorrow's process holds its own language and
its own session; it needs two things the writer did not: the *readers* of specs
and providers, registered by the preset's
[`latexlike::serialize::register`](crate::latexlike::serialize::register), and a
*reading environment* — a [`KnownProviders`](crate::serialize::KnownProviders)
holding the packages the parse used, so that every spec resolves to the very
instance this program holds.
[`push_segment`](crate::serialize::SerdeSession::push_segment) then hands back
the main entry in the reader's own numbering. Both sides declare the same
*profile*: a stream written for another configuration is refused up front.

```rust
# #[cfg(feature = "serde")]
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use std::sync::Arc;
use techy::core::{Language, ParsingState};
use techy::error::Recovery;
use techy::latexlike::minidefs::{self, minilatex_package};
use techy::latexlike::serialize::{register, register_package_recipes};
use techy::latexlike::{Latexlike, LatexlikeDriver};
use techy::serialize::{KnownProviders, ParseResultSerialization, SerdeSession, Segment};

// The program's language, built the same way on both days.
fn build_language() -> Result<Language<Latexlike>, Box<dyn std::error::Error>> {
    Ok(Language::new(
        LatexlikeDriver::new(Recovery::Tolerant),
        ParsingState::lang_initial_with_packages([minilatex_package()])?,
    ))
}

// Today: parse, serialize, keep the line (in a file, a database row, …).
let language = build_language()?;
let result = Arc::new(language.parse(r"Hello \emph{world}")?);
let mut writer = SerdeSession::<Latexlike>::new();
writer.set_profile("my-app cache");
let position = writer.serialize_parse_result(&result)?;
let cached: String = serde_json::to_string(&writer.take_segment_with_main(position)?)?;

// Tomorrow: a fresh process, its own language, a reading session.
let language = build_language()?;
let mut known = KnownProviders::<Latexlike>::new();
for provider in language.initial_state().scopes().providers() {
    known.insert(Arc::clone(provider));                 // the packages this program holds
}
register_package_recipes(&mut known);                   // recipes for the preset's own
minidefs::register_package_recipes(&mut known);         // packages, in case it does not
let mut reader = SerdeSession::<Latexlike>::new();
reader.set_profile("my-app cache");
reader.set_user_data(known);
register(&mut reader)?;                                 // the readers, once per session

let segment: Segment = serde_json::from_str(&cached)?;
let (table, index) = reader.push_segment(segment)?.expect("the segment names its main entry");
let parse_results = reader.standard_tables().expect("standard tables").parse_results;
assert_eq!(table, parse_results.id());
let result = reader.parse_result(parse_results.position(index))?;
assert_eq!(result.tree.root().child(1).unwrap().macro_name(), Some("emph"));
# Ok(()) }
# #[cfg(not(feature = "serde"))]
# fn main() {}
```

A cache of many parses is the same stream continued: every further parse
result goes into the writer with `serialize_parse_result`, and each
`take_segment_with_main` yields the next line.

## Reading then appending

A session that absorbed a stream can continue it: intern the next parse and
emit a segment that refers back to what it already holds — nothing is written
twice.

```rust
# use std::sync::Arc;
# use techy::core::{Language, ParsingState};
# use techy::error::Recovery;
# use techy::latexlike::{Latexlike, LatexlikeDriver};
# use techy::serialize::{ParseResultSerialization, SerdeSession};
# let language: Language<Latexlike> = Language::new(
#     LatexlikeDriver::new(Recovery::Tolerant), ParsingState::lang_initial()?);
# let mut known = techy::serialize::KnownProviders::<Latexlike>::new();
# for provider in language.initial_state().scopes().providers() { known.insert(Arc::clone(provider)); }
# let mut reader = SerdeSession::<Latexlike>::new();
# reader.set_user_data(known);
# techy::latexlike::serialize::register(&mut reader)?;
# let mut writer = SerdeSession::<Latexlike>::new();
# writer.serialize_parse_result(&Arc::new(language.parse("a")?))?;
# reader.push_segment(writer.take_segment())?;
let next = Arc::new(language.parse("The next input")?);
let position = reader.serialize_parse_result(&next)?;
let continuation = reader.take_segment_with_main(position)?;   // the stream's next segment
# assert!(!continuation.is_empty());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Arguments on their own

A spec that holds argument parsers has no serialized description. It is written as
a reference, *definition such-and-such of package so-and-so*, which the reading
program resolves to its own instance. The value of a key in a
[key-value list](crate::guide::specs#key-value-arguments) seems to break this rule:
its spec, a [`StandaloneArgumentsSpec`](crate::core::specs::StandaloneArgumentsSpec),
is created during the parse, so no package holds it. It is written through its
**owner**, the spec of the callable whose argument the list is: a reference to the
owner, and for each argument spec a short value by which the owner finds it again,
such as *argument 0, key `mark`*. After reading, the node of the value refers to the
very argument spec that the reading program's own definition holds for the key.

You declare nothing for this, neither per key nor per list. The owner itself must be
serializable, as any spec with arguments must be. For the preset's spec types, this
means that its package is built with
[`Package::new_shared`](crate::core::specs::Package::new_shared) and that the spec
carries the stamp of this package. The one-line definitions add the stamp by
themselves, but a macro with a key-value argument is inserted as a value, so you add
it:

```rust
# use std::sync::Arc;
# use techy::core::constructs::{KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup};
# use techy::core::specs::{ArgumentSpec, Package};
# use techy::core::{Language, ParsingState};
# use techy::error::Recovery;
# use techy::extract::{self, KeyValsArgument};
# use techy::latexlike::{
#     argument_specs, standalone_arguments_form, CallableType, GroupType, Latexlike,
#     LatexlikeDriver, MacroSpec,
# };
# use techy::serialize::{ParseResultSerialization, SerdeSession};
# let mark = argument_specs(["s"])?.remove(0);
# let options = KeyValsArgumentParser::new(
#     GroupType::Content,
#     KeyValsSyntax::new(KeyValsValueGroup::Class(GroupType::Content)),
# )
# .with_standalone_arguments_form(standalone_arguments_form())
# .with_key("mark", Arc::clone(&mark));
# let options = Arc::new(ArgumentSpec::new(options, "options"));
let package = Package::<Latexlike>::new_shared("mydefs", |package| {
    let stamp = package.provenance_for(CallableType::Macro, "plot").expect("a shared package");
    let plot = MacroSpec::new(vec![options]).with_provenance(stamp);
    package.insert(CallableType::Macro, "plot", plot);
});
# let language: Language<Latexlike> = Language::new(
#     LatexlikeDriver::new(Recovery::Strict),
#     ParsingState::lang_initial_with_packages([package])?,
# );
# let result = Arc::new(language.parse(r"\plot{mark=*, draft}")?);
# let mut writer = SerdeSession::<Latexlike>::new();
# let position = writer.serialize_parse_result(&result)?;
# let mut known = techy::serialize::KnownProviders::<Latexlike>::new();
# for provider in language.initial_state().scopes().providers() { known.insert(Arc::clone(provider)); }
# let mut reader = SerdeSession::<Latexlike>::new();
# reader.set_user_data(known);
# techy::latexlike::serialize::register(&mut reader)?;
# let (_, index) = reader.push_segment(writer.take_segment_with_main(position)?)?.unwrap();
# let parse_results = reader.standard_tables().unwrap().parse_results;
# let result = reader.parse_result(parse_results.position(index))?;
# let plot = result.tree.root().child(0).unwrap();
# let Some(KeyValsArgument::List(list)) = extract::keyvals_argument(plot, 0)? else { panic!() };
# assert!(Arc::ptr_eq(list.get("mark").unwrap().value().unwrap().spec(), &mark));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Behind this are four methods with default implementations, in two pairs. **Nobody has
to implement them, unless a parser reads with argument specs that are not the declared
ones of the callable:**

- **An argument parser of yours that holds argument specs** and records parts of its
  argument with them, as `KeyValsArgumentParser` does for its keys, overrides
  [`ArgumentParser::serialize_nested_argument_spec`](crate::core::constructs::ArgumentParser::serialize_nested_argument_spec)
  and
  [`deserialize_nested_argument_spec`](crate::core::constructs::ArgumentParser::deserialize_nested_argument_spec).
  It must hold these argument specs. One that it creates anew in every parse cannot be
  found again.
- **A callable spec of yours that owns such arguments** although no declared argument of
  it leads to their argument specs, for instance because its construct parser reads them
  directly, overrides
  [`CallableSpec::serialize_owned_argument_spec`](crate::core::specs::CallableSpec::serialize_owned_argument_spec)
  and
  [`deserialize_owned_argument_spec`](crate::core::specs::CallableSpec::deserialize_owned_argument_spec).
  The default finds the declared arguments, and what their parsers find with the first
  pair.

What can go wrong, in both directions:

- Writing:
  [`SerializeError::MissingArgumentsOwner`](crate::serialize::SerializeError::MissingArgumentsOwner)
  if the arguments were parsed outside any argument and no owner was
  [announced](crate::guide::custom_lang#arguments-on-their-own), and
  [`SerializeError::UnidentifiedArgumentSpec`](crate::serialize::SerializeError::UnidentifiedArgumentSpec)
  if the owner does not find an argument spec. A missing stamp on the owner is
  [`SerializeError::MissingProvenance`](crate::serialize::SerializeError::MissingProvenance),
  as for every spec.
- Reading:
  [`DeserializeError::UnresolvedArgumentSpec`](crate::serialize::DeserializeError::UnresolvedArgumentSpec)
  if the definition of the reading program has no such argument spec, for instance
  because a key was removed from its list since the data was written.

## Where to read on

A parse read back is a new tree over the same shared sources, states, and spec
instances; what exactly a round trip preserves and what it does not (node ids,
tree tags, the concrete condition types of diagnostics) is stated at the end of
the module documentation's [Reading](crate::serialize#reading) section. The
rules that bind a stream (one stream per session, absorb before append,
profiles, JSON Lines) are its [Streams](crate::serialize#streams) section, and
everything else — the value model and its rendering, each table's layout,
sources kept outside the stream, custom tables and annotation types, how a
language or framework opts in (its own value types derive their conversions with
[`SerializableValue`](derive@crate::serialize::SerializableValue) /
[`DeserializableValue`](derive@crate::serialize::DeserializableValue)), every
error — follows on the same page.

Read next: back to the [Developer Guide](crate::guide#developer-guide) index —
the other chapters on extending and embedding techy.
