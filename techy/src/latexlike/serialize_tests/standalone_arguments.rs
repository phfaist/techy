//! The serialization of arguments on their own ([`StandaloneArgumentsSpec`]): trees with
//! key-value lists, the owner's and the argument parsers' references to argument specs,
//! and the errors of both directions.

use super::*;

use crate::constructs::{
    ConstructParserResult, KeyValsArgumentParser, KeyValsSyntax, KeyValsValueGroup,
    MarkerArgumentParser, ParseContext,
};
use crate::extract::{keyvals_argument, KeyValsArgument, ParsedKeyVals};
use crate::latexlike::{standalone_arguments_form, GroupType};
use crate::node::{display_tree, NodeRef};
use crate::serialize::SerialValueError;
use crate::spec::{ArgumentParser, ArgumentSpec, ParsedArgumentNodes};
use crate::token::GroupRule;
use alloc::format;
use alloc::sync::Weak;

type KeyVals = KeyValsArgumentParser<Latexlike>;
type Spec = Arc<ArgumentSpec<Latexlike>>;
type AnySpec = Arc<dyn CallableSpec<Latexlike>>;

// --- fixtures ---------------------------------------------------------------------------

fn pair(open: &str, close: &str) -> Arc<GroupRule<Latexlike>> {
    Arc::new(GroupRule { group_type: GroupType::Content, open: open.into(), close: close.into() })
}

/// `[…]`, mandatory.
fn list() -> KeyVals {
    let syntax = KeyValsSyntax::new(KeyValsValueGroup::Rules(vec![pair("{", "}")]));
    KeyVals::any_of([pair("[", "]")], syntax)
        .with_standalone_arguments_form(standalone_arguments_form())
}

fn spec(parser: impl ArgumentParser<Latexlike> + 'static) -> Spec {
    Arc::new(ArgumentSpec::new_unnamed(parser))
}

/// The package `kv` with the given macros, all stamped.
fn kv_package(macros: impl IntoIterator<Item = (&'static str, Vec<Spec>)>) -> Arc<Package<Latexlike>> {
    Package::new_shared("kv", |package| {
        for (name, arguments) in macros {
            let provenance = package.provenance_for(CallableType::Macro, name).unwrap();
            package.insert(CallableType::Macro, name, MacroSpec::new(arguments).with_provenance(provenance));
        }
    })
}

fn kv_language(package: Arc<Package<Latexlike>>) -> Language<Latexlike> {
    language(Recovery::Strict, [package as Arc<dyn SpecsProvider<Latexlike>>])
}

/// Parses `input` and reads the tree back in an environment with the same packages. The
/// harness compares the trees; under the `serde` feature, the segment goes through JSON.
fn round_trip(language: &Language<Latexlike>, input: &str) -> (ParseResult<Latexlike>, NodeTree<Latexlike, ()>) {
    let result = parse(language, input);
    let back = round_trip_tree(session_factory(seed_providers(language)), &result.tree, ignore_annotations);
    (result, back)
}

/// The list that argument `index` of `node` is.
fn list_of(node: NodeRef<'_, Latexlike>, index: usize) -> ParsedKeyVals<'_, Latexlike, ()> {
    match keyvals_argument(node, index).unwrap() {
        Some(KeyValsArgument::List(list)) => list,
        _ => panic!("argument #{index} is not a list"),
    }
}

/// Everything that the reader returns for `list`.
fn read(list: ParsedKeyVals<'_, Latexlike, ()>) -> Vec<String> {
    let nodes = |slice: Option<crate::node::NodeSlice<'_, Latexlike>>| {
        slice.map(|slice| slice.iter().map(|node| display_tree(node).to_string()).collect::<Vec<_>>())
    };
    list.iter()
        .map(|entry| {
            let key_nodes = nodes(Some(entry.key_nodes()));
            let value = entry.value().map(|v| (v.is_provided(), nodes(v.nodes()), nodes(v.content())));
            format!("{:?} {key_nodes:?} {value:?}", entry.key().ok())
        })
        .collect()
}

/// The value spec of the last entry `key`.
fn value_spec<'t>(list: ParsedKeyVals<'t, Latexlike, ()>, key: &str) -> &'t Spec {
    list.get(key).unwrap().value().unwrap().spec()
}

/// The list that is the value of the last entry `key`.
fn value_list<'t>(list: ParsedKeyVals<'t, Latexlike, ()>, key: &str) -> ParsedKeyVals<'t, Latexlike, ()> {
    list_of(list.get(key).unwrap().value().unwrap().node(), 0)
}

fn str_value(text: &str) -> SerialValue {
    SerialValue::Str(String::from(text))
}

fn map<const N: usize>(entries: [(&str, SerialValue); N]) -> SerialValue {
    SerialValue::Map(entries.into_iter().map(|(key, value)| (String::from(key), value)).collect())
}

fn key(name: &str) -> SerialValue {
    map([("key", str_value(name))])
}

/// What the owner of argument #0 writes for `nested`, the value of the argument's parser.
fn in_argument_0(nested: SerialValue) -> SerialValue {
    map([("argument", SerialValue::Int(0)), ("nested", nested)])
}

/// The `arguments` of the standalone-arguments entries of `segment`, in order.
fn written_arguments(segment: &Segment) -> Vec<SerialValue> {
    let mut value = segment.to_serial_value();
    find_table_entries_mut(&mut value, "specs")
        .iter()
        .filter(|entry| map_field(entry, "identifier") == Some(&str_value("core.standalone-arguments-spec")))
        .map(|entry| map_field(map_field(entry, "data").unwrap(), "arguments").unwrap().clone())
        .collect()
}

/// Interns a spec that holds `arguments` and has the given owner.
fn write(owner: Option<&AnySpec>, arguments: &[&Spec]) -> Result<Segment, SerializeError> {
    let mut session = SerdeSession::<Latexlike>::new();
    write_in(&mut session, owner, arguments).map(|()| session.take_segment())
}

fn write_in(
    session: &mut SerdeSession<Latexlike>,
    owner: Option<&AnySpec>,
    arguments: &[&Spec],
) -> Result<(), SerializeError> {
    let spec: AnySpec =
        Arc::new(StandaloneArgumentsSpec::new(owner.cloned(), arguments.iter().map(|spec| Arc::clone(spec))));
    session.intern_spec(&spec).map(|_| ())
}

fn macro_spec(package: &Arc<Package<Latexlike>>, name: &str) -> AnySpec {
    Arc::clone(package.get(CallableType::Macro, name).unwrap())
}

// --- round trips --------------------------------------------------------------------------

#[test]
fn the_argument_specs_of_the_entries_read_back_as_the_ones_of_the_parser() {
    let title = spec(MarkerArgumentParser::new("*"));
    let unknown = Arc::new(ArgumentSpec::new(list().value_parser(), "other"));
    let options =
        list().with_key("title", Arc::clone(&title)).with_unknown_key_value(Arc::clone(&unknown));
    let language = kv_language(kv_package([("kv", vec![spec(options)])]));

    // Known and unknown keys, a value reported as absent, an empty value, a repeated key,
    // a bare key, a key with nodes, a key without text, comments, whitespace.
    let input = "\\kv[title=*, draft, a = {x, y} , title=,b=,a=1%c\n,{k}=2,\\kv[a=3]=4]";
    let (result, back) = round_trip(&language, input);
    let (before, after) = (list_of(result.tree.root().child(0).unwrap(), 0), list_of(back.root().child(0).unwrap(), 0));
    assert_eq!(after.len(), 8);
    assert_eq!(read(before), read(after));
    for entry in after.iter() {
        let Some(value) = entry.value() else { continue };
        let expected = if entry.key().is_ok_and(|key| key == "title") { &title } else { &unknown };
        assert!(Arc::ptr_eq(value.spec(), expected), "{entry:?}");
    }
    // The parser of `title` found nothing: the value is provided, and empty.
    let title = after.get("title").unwrap().value().unwrap();
    assert!(title.is_provided() && title.content().unwrap().is_empty());

    // The owner of a value is the very spec of the callable as well.
    let node = after.get("a").unwrap().value().unwrap().node();
    let standalone: &dyn Any = &**node.spec().unwrap();
    let owner = standalone.downcast_ref::<StandaloneArgumentsSpec<Latexlike>>().unwrap().owner().unwrap();
    assert!(Arc::ptr_eq(owner, back.root().child(0).unwrap().spec().unwrap()));
}

#[test]
fn nested_lists_are_resolved_level_by_level() {
    let depth = spec(MarkerArgumentParser::new("*"));
    let inner_unknown = Arc::new(ArgumentSpec::new_unnamed(list().value_parser()));
    let inner = list()
        .with_key("depth", Arc::clone(&depth))
        .with_unknown_key_value(Arc::clone(&inner_unknown));
    let middle = list().with_key("inner", spec(inner));
    let outer_unknown = spec(middle);
    let first = spec(MarkerArgumentParser::new("!"));
    let outer = list().with_key("first", Arc::clone(&first)).with_unknown_key_value(outer_unknown);
    let language = kv_language(kv_package([("kv", vec![spec(outer)])]));

    let input = "\\kv[first=!,any=[inner=[depth=*,free=x]]]";
    let (result, back) = round_trip(&language, input);
    let (before, after) = (list_of(result.tree.root().child(0).unwrap(), 0), list_of(back.root().child(0).unwrap(), 0));
    assert_eq!(read(before), read(after));
    let inner = value_list(value_list(after, "any"), "inner");
    assert_eq!(read(value_list(value_list(before, "any"), "inner")), read(inner));
    assert!(Arc::ptr_eq(value_spec(after, "first"), &first));
    assert!(Arc::ptr_eq(value_spec(inner, "depth"), &depth));
    assert!(Arc::ptr_eq(value_spec(inner, "free"), &inner_unknown));

    // The values, each with its slot.
    let mut writer = SerdeSession::<Latexlike>::new();
    writer.serialize_tree(&result.tree).unwrap();
    let nested = |slot: SerialValue, nested: SerialValue| map([("slot", slot), ("nested", nested)]);
    let in_inner = |slot| nested(str_value("unknown"), nested(key("inner"), slot));
    let mut written = written_arguments(&writer.take_segment());
    let expected = [
        key("first"),
        str_value("unknown"),
        nested(str_value("unknown"), key("inner")),
        in_inner(key("depth")),
        in_inner(str_value("unknown")),
    ];
    for value in expected {
        let value = SerialValue::List(vec![in_argument_0(value)]);
        let at = written.iter().position(|w| *w == value).unwrap_or_else(|| panic!("{value:?} in {written:?}"));
        written.remove(at);
    }
    assert!(written.is_empty(), "{written:?}");
}

#[test]
fn lists_and_callables_can_share_a_parser() {
    let marker = spec(MarkerArgumentParser::new("*"));
    let parser: Arc<dyn ArgumentParser<Latexlike>> = Arc::new(list().with_key("m", Arc::clone(&marker)));
    let argument = || Arc::new(ArgumentSpec::new_unnamed(Arc::clone(&parser)));
    let language = kv_language(kv_package([
        ("two", vec![argument(), argument()]),
        ("one", vec![argument()]),
    ]));
    let (result, back) = round_trip(&language, "\\two[m=*,x=1][m=*,x=2]\\one[m=*]\\one[m=*]");
    let (before, after) = (result.tree.root(), back.root());
    let mut owners = Vec::new();
    for (child, index) in [(0, 0), (0, 1), (1, 0), (2, 0)] {
        let after = list_of(after.child(child).unwrap(), index);
        assert_eq!(read(list_of(before.child(child).unwrap(), index)), read(after));
        assert!(Arc::ptr_eq(value_spec(after, "m"), &marker));
        let standalone: &dyn Any = &**after.get("m").unwrap().value().unwrap().node().spec().unwrap();
        let standalone = standalone.downcast_ref::<StandaloneArgumentsSpec<Latexlike>>().unwrap();
        owners.push(Arc::clone(standalone.owner().unwrap()));
    }
    assert!(Arc::ptr_eq(&owners[0], &owners[1]));
    assert!(Arc::ptr_eq(&owners[2], &owners[3]));
    assert!(!Arc::ptr_eq(&owners[0], &owners[2]));
}

#[test]
fn a_parse_result_with_lists_round_trips() {
    // A tolerant parse with an error inside a list, as a whole parse result.
    let package = kv_package([("kv", vec![spec(list())])]);
    let language = language(Recovery::Tolerant, [package as Arc<dyn SpecsProvider<Latexlike>>]);
    let result = Arc::new(parse(&language, "\\kv[a={b} c, d=1"));
    assert_eq!(result.diagnostics.len(), 2);
    let back = round_trip_parse_result(session_factory(seed_providers(&language)), &result);
    let lists = [&result, &back].map(|result| read(list_of(result.tree.root().child(0).unwrap(), 0)));
    assert_eq!(lists[0], lists[1]);
}

// --- the owner ----------------------------------------------------------------------------

#[test]
fn a_declared_argument_spec_is_its_index() {
    let oracle = oracle_package();
    let frac = macro_spec(&oracle, "frac");
    let segment = write(Some(&frac), &[&frac.arguments()[1], &frac.arguments()[0]]).unwrap();
    assert_eq!(
        written_arguments(&segment),
        [SerialValue::List(vec![SerialValue::Int(1), SerialValue::Int(0)])]
    );
    let mut reader = session_factory(vec![oracle])();
    reader.push_segment(segment).unwrap();
    let specs = reader.standard_tables().unwrap().specs;
    let back = reader.spec(specs.position(1)).unwrap();
    assert!(Arc::ptr_eq(&back.arguments()[0], &frac.arguments()[1]));
    assert!(Arc::ptr_eq(&back.arguments()[1], &frac.arguments()[0]));
}

#[test]
fn a_spec_that_its_owner_cannot_write_is_a_typed_error() {
    let argument = Arc::new(ArgumentSpec::new(MarkerArgumentParser::new("*"), "star"));
    let error = write(None, &[&argument]).unwrap_err();
    assert!(matches!(innermost_write(&error), SerializeError::MissingArgumentsOwner), "{error}");

    // The owner declares another argument spec, though an equal one.
    let package = kv_package([("kv", vec![spec(list()), spec(MarkerArgumentParser::new("*"))])]);
    let kv = macro_spec(&package, "kv");
    let error = write(Some(&kv), &[&argument]).unwrap_err();
    assert!(
        matches!(innermost_write(&error), SerializeError::UnidentifiedArgumentSpec { name: Some(n) } if n == "star"),
        "{error}"
    );
    let error = write(Some(&kv), &[&spec(MarkerArgumentParser::new("*"))]).unwrap_err();
    assert!(
        matches!(innermost_write(&error), SerializeError::UnidentifiedArgumentSpec { name: None }),
        "{error}"
    );

    // The owner has no serialized form itself.
    let unstamped: AnySpec = Arc::new(MacroSpec::new(vec![Arc::clone(&argument)]));
    let error = write(Some(&unstamped), &[&argument]).unwrap_err();
    assert!(matches!(innermost_write(&error), SerializeError::MissingProvenance { .. }), "{error}");
}

/// An owner that holds argument specs which it does not declare, by name.
#[derive(Debug)]
struct TableOwner {
    provenance: SpecProvenance<Latexlike>,
    table: Vec<(&'static str, Spec)>,
}

impl SerializableObject<Latexlike> for TableOwner {
    fn serialize_object(&self, cx: &mut SerializeContext<'_, Latexlike>) -> Result<SerialEntry, SerializeError> {
        self.provenance.serialize_object(cx)
    }
}

impl CallableSpec<Latexlike> for TableOwner {
    fn serialize_owned_argument_spec(
        &self,
        argument_spec: &Spec,
        _cx: &mut SerializeContext<'_, Latexlike>,
    ) -> Result<SerialValue, SerializeError> {
        let found = self.table.iter().find(|(_, spec)| Arc::ptr_eq(spec, argument_spec));
        let (name, _) = found.ok_or(SerializeError::UnidentifiedArgumentSpec { name: None })?;
        Ok(str_value(name))
    }

    fn deserialize_owned_argument_spec(
        &self,
        value: &SerialValue,
        _cx: &mut DeserializeContext<'_, Latexlike>,
    ) -> Result<Spec, DeserializeError> {
        let found = self.table.iter().find(|(name, _)| *value == str_value(name));
        let missing = || DeserializeError::UnresolvedArgumentSpec { detail: String::from("Unknown name") };
        found.map(|(_, spec)| Arc::clone(spec)).ok_or_else(missing)
    }
}

#[test]
fn a_custom_owner_finds_its_argument_specs_itself() {
    let (a, b) = (spec(MarkerArgumentParser::new("*")), spec(MarkerArgumentParser::new("*")));
    let package = Package::<Latexlike>::new_shared("custom", |package| {
        let provenance = package.provenance_for(CallableType::Macro, "own").unwrap();
        let table = vec![("a", Arc::clone(&a)), ("b", Arc::clone(&b))];
        package.insert(CallableType::Macro, "own", TableOwner { provenance, table });
    });
    let owner = macro_spec(&package, "own");
    let segment = write(Some(&owner), &[&b, &a]).unwrap();
    assert_eq!(written_arguments(&segment), [SerialValue::List(vec![str_value("b"), str_value("a")])]);

    let factory = session_factory(vec![package]);
    let mut reader = factory();
    reader.push_segment(segment.clone()).unwrap();
    let specs = reader.standard_tables().unwrap().specs;
    let back = reader.spec(specs.position(1)).unwrap();
    assert!(Arc::ptr_eq(&back.arguments()[0], &b) && Arc::ptr_eq(&back.arguments()[1], &a));

    // Its own errors come through in both directions.
    let error = write(Some(&owner), &[&spec(list())]).unwrap_err();
    assert!(matches!(innermost_write(&error), SerializeError::UnidentifiedArgumentSpec { .. }), "{error}");
    let error = push_with_arguments(&factory, &segment, SerialValue::List(vec![str_value("c")]));
    assert!(matches!(innermost(&error), DeserializeError::UnresolvedArgumentSpec { .. }), "{error}");
}

// --- malformed data -------------------------------------------------------------------------

/// Pushes `segment` with the data of its standalone-arguments entry changed by `edit`.
fn push_edited(
    factory: &impl Fn() -> SerdeSession<Latexlike>,
    segment: &Segment,
    edit: impl FnOnce(&mut SerialValue),
) -> DeserializeError {
    let mut value = segment.to_serial_value();
    let entry = find_table_entries_mut(&mut value, "specs")
        .iter_mut()
        .find(|entry| map_field(entry, "identifier") == Some(&str_value("core.standalone-arguments-spec")))
        .unwrap();
    edit(map_field_mut(entry, "data"));
    factory().push_segment(pass_through(Segment::from_serial_value(&value).unwrap())).unwrap_err()
}

fn push_with_arguments(
    factory: &impl Fn() -> SerdeSession<Latexlike>,
    segment: &Segment,
    arguments: SerialValue,
) -> DeserializeError {
    push_edited(factory, segment, |data| *map_field_mut(data, "arguments") = arguments)
}

/// `\kv` with one list argument, `\kv[a=…]` written, and the factory of the reading side.
fn malformed_fixture() -> (Segment, impl Fn() -> SerdeSession<Latexlike>) {
    let a = spec(list());
    let marker = spec(MarkerArgumentParser::new("*"));
    let options = list().with_key("a", Arc::clone(&a)).with_key("m", marker);
    let package = kv_package([("kv", vec![spec(options)])]);
    let segment = write(Some(&macro_spec(&package, "kv")), &[&a]).unwrap();
    (segment, session_factory(vec![package]))
}

#[test]
fn malformed_entries_are_typed_errors() {
    let (segment, factory) = malformed_fixture();
    // As written, the segment reads back.
    factory().push_segment(segment.clone()).unwrap();

    let is_value = |error: &DeserializeError| matches!(innermost(error), DeserializeError::Value(_));
    // The entry is not a map; a field is missing, unknown, or of the wrong kind.
    for data in [
        SerialValue::Null,
        SerialValue::List(vec![]),
        map([]),
        map([("arguments", SerialValue::List(vec![]))]),
    ] {
        let error = push_edited(&factory, &segment, |entry| *entry = data);
        assert!(is_value(&error), "{error}");
    }
    let error = push_edited(&factory, &segment, |entry| {
        let SerialValue::Map(fields) = entry else { panic!() };
        fields.retain(|(name, _)| name != "arguments");
    });
    assert!(
        matches!(innermost(&error), DeserializeError::Value(SerialValueError::MissingField { name: "arguments" })),
        "{error}"
    );
    let error = push_edited(&factory, &segment, |entry| {
        let SerialValue::Map(fields) = entry else { panic!() };
        fields.push((String::from("extra"), SerialValue::Null));
    });
    assert!(matches!(innermost(&error), DeserializeError::Value(SerialValueError::UnknownField { .. })), "{error}");
    for owner in [SerialValue::Null, SerialValue::Int(0), str_value("kv")] {
        let error = push_edited(&factory, &segment, |entry| *map_field_mut(entry, "owner") = owner);
        assert!(is_value(&error), "{error}");
    }
    for arguments in [SerialValue::Null, map([]), SerialValue::Int(0)] {
        let error = push_with_arguments(&factory, &segment, arguments);
        assert!(is_value(&error), "{error}");
    }
}

#[test]
fn malformed_references_to_argument_specs_are_typed_errors() {
    let (segment, factory) = malformed_fixture();
    let push = |value: SerialValue| push_with_arguments(&factory, &segment, SerialValue::List(vec![value]));
    let slot = |slot: SerialValue, nested: SerialValue| map([("slot", slot), ("nested", nested)]);
    let int = SerialValue::Int;

    // Of the wrong form, for the owner, for the list, and one list further in.
    let mut wrong_form = vec![
        SerialValue::Null,
        str_value("a"),
        int(-1),
        SerialValue::Bytes(vec![0]),
        SerialValue::List(vec![int(0)]),
        map([]),
        map([("argument", int(0))]),
        map([("nested", key("a"))]),
        map([("argument", str_value("0")), ("nested", key("a"))]),
        map([("argument", int(-1)), ("nested", key("a"))]),
        map([("argument", int(0)), ("nested", key("a")), ("extra", int(0))]),
    ];
    let for_list = [
        SerialValue::Null,
        int(0),
        str_value("a"),
        map([]),
        map([("key", int(0))]),
        map([("key", str_value("a")), ("extra", int(0))]),
        map([("key", str_value("a")), ("nested", key("a"))]),
        map([("unknown", int(0))]),
        map([("slot", key("a"))]),
        map([("nested", key("a"))]),
        map([("slot", str_value("other")), ("nested", key("a"))]),
        map([("slot", key("a")), ("nested", str_value("unknown")), ("extra", int(0))]),
    ];
    for value in for_list {
        wrong_form.push(in_argument_0(value.clone()));
        wrong_form.push(in_argument_0(slot(key("a"), value)));
    }
    for value in wrong_form {
        let error = push(value.clone());
        assert!(matches!(innermost(&error), DeserializeError::Value(_)), "{value:?}: {error}");
    }

    // Of the right form, but without such an argument, such a key, or such a parser. An
    // explicit null is a value for the parser, not the absence of one.
    for value in [
        int(1),
        int(i64::from(i32::MAX)),
        map([("argument", int(1)), ("nested", key("a"))]),
        in_argument_0(key("b")),
        in_argument_0(slot(key("b"), str_value("unknown"))),
        in_argument_0(slot(key("a"), key("a"))),
        in_argument_0(slot(key("m"), key("a"))),
        in_argument_0(slot(key("m"), SerialValue::Null)),
        in_argument_0(slot(str_value("unknown"), str_value("unknown"))),
    ] {
        let error = push(value.clone());
        let unresolved = matches!(innermost(&error), DeserializeError::UnresolvedArgumentSpec { .. });
        assert!(unresolved, "{value:?}: {error}");
    }

    // A value nested up to the limit is read without exhausting the stack; the segment
    // refuses a deeper one before any of this is reached.
    let mut deep = str_value("unknown");
    for _ in 0..50 {
        deep = slot(key("a"), deep);
    }
    let error = push(in_argument_0(deep));
    assert!(matches!(innermost(&error), DeserializeError::UnresolvedArgumentSpec { .. }), "{error}");
}

#[test]
fn a_malformed_owner_is_a_typed_error() {
    let (segment, factory) = malformed_fixture();
    let specs = factory().standard_tables().unwrap().specs.id();
    let providers = factory().standard_tables().unwrap().providers.id();
    let push = |table, index| {
        push_edited(&factory, &segment, |data| *map_field_mut(data, "owner") = SerialValue::Index { table, index })
    };
    // An entry of another table, an entry that does not exist, the entry itself.
    assert!(matches!(innermost(&push(providers, 0)), DeserializeError::WrongTable { .. }));
    assert!(matches!(innermost(&push(specs, 7)), DeserializeError::IndexOutOfRange { index: 7, .. }));
    assert!(matches!(innermost(&push(specs, 1)), DeserializeError::ReferenceCycle { .. }));

    // Two entries that own each other.
    let mut value = segment.to_serial_value();
    let entries = find_table_entries_mut(&mut value, "specs");
    let mut second = entries[1].clone();
    *map_field_mut(map_field_mut(&mut second, "data"), "owner") = SerialValue::Index { table: specs, index: 1 };
    *map_field_mut(map_field_mut(&mut entries[1], "data"), "owner") = SerialValue::Index { table: specs, index: 2 };
    entries.push(second);
    let error = factory().push_segment(Segment::from_serial_value(&value).unwrap()).unwrap_err();
    assert!(matches!(innermost(&error), DeserializeError::ReferenceCycle { .. }), "{error}");
}

/// Appends `n` standalone-arguments entries to `segment`, each owned by the entry before it.
fn with_chain_of_owners(segment: &Segment, n: usize) -> SerialValue {
    let table = SerdeSession::<Latexlike>::new().standard_tables().unwrap().specs.id();
    let mut value = segment.to_serial_value();
    let entries = find_table_entries_mut(&mut value, "specs");
    let mut entry = entries.last().unwrap().clone();
    *map_field_mut(map_field_mut(&mut entry, "data"), "arguments") = SerialValue::List(vec![]);
    for _ in 0..n {
        let index = u32::try_from(entries.len() - 1).unwrap();
        *map_field_mut(map_field_mut(&mut entry, "data"), "owner") = SerialValue::Index { table, index };
        entries.push(entry.clone());
    }
    value
}

#[test]
fn a_long_chain_of_owners_does_not_exhaust_the_stack() {
    // Each owner precedes its entry, so that no read is nested in another and the descent
    // guard does not act. The chain is then released in one go: when the session is dropped,
    // when the last holder is dropped, or when a later entry makes the read fail.
    const LENGTH: usize = 100_000;
    let (segment, factory) = malformed_fixture();
    let mut value = with_chain_of_owners(&segment, LENGTH);

    let mut reader = factory();
    reader.push_segment(pass_through(Segment::from_serial_value(&value).unwrap())).unwrap();
    let specs = reader.standard_tables().unwrap().specs;
    let last = reader.spec(specs.position(u32::try_from(LENGTH + 1).unwrap())).unwrap();
    drop(reader);
    drop(last);

    let entries = find_table_entries_mut(&mut value, "specs");
    *map_field_mut(map_field_mut(entries.last_mut().unwrap(), "data"), "owner") = SerialValue::Null;
    let mut reader = factory();
    let error = reader.push_segment(Segment::from_serial_value(&value).unwrap()).unwrap_err();
    assert!(matches!(innermost(&error), DeserializeError::Value(_)), "{error}");
    // The session is left as it was.
    reader.push_segment(segment).unwrap();
}

#[test]
fn dropping_a_spec_leaves_an_owner_in_use_alone() {
    let (a, b) = (spec(list()), spec(list()));
    let owner: AnySpec = Arc::new(MacroSpec::new(vec![Arc::clone(&a)]));
    let inner: AnySpec = Arc::new(StandaloneArgumentsSpec::new(Some(Arc::clone(&owner)), [Arc::clone(&a)]));
    let outer = StandaloneArgumentsSpec::new(Some(Arc::clone(&inner)), [b]);
    drop(outer.clone());
    assert!(Arc::ptr_eq(outer.owner().unwrap(), &inner));
    drop(outer);
    let standalone: &dyn Any = &*inner;
    let standalone = standalone.downcast_ref::<StandaloneArgumentsSpec<Latexlike>>().unwrap();
    assert!(Arc::ptr_eq(standalone.owner().unwrap(), &owner));
    assert!(Arc::ptr_eq(&standalone.arguments()[0], &a));
    drop(inner);
    assert_eq!(Arc::strong_count(&owner), 1);
}

#[test]
fn a_reading_parser_of_another_configuration_is_a_typed_error() {
    let a = || spec(MarkerArgumentParser::new("*"));
    let writing = kv_language(kv_package([("kv", vec![spec(list().with_key("a", a()))])]));
    let result = parse(&writing, "\\kv[a=*]");
    let mut writer = SerdeSession::<Latexlike>::new();
    writer.serialize_tree(&result.tree).unwrap();
    let segment = writer.take_segment();
    for arguments in [vec![spec(list())], vec![a()], vec![]] {
        let mut reader = session_factory(vec![kv_package([("kv", arguments)])])();
        let error = reader.push_segment(segment.clone()).unwrap_err();
        assert!(matches!(innermost(&error), DeserializeError::UnresolvedArgumentSpec { .. }), "{error}");
    }
}

// --- cycles and limits of the write side ------------------------------------------------------

/// A parser that hands its argument to a list it only refers to, so that the list can hold
/// this parser as the parser of a value.
#[derive(Debug)]
struct Delegating(Weak<KeyVals>);

impl Delegating {
    fn target(&self) -> Arc<KeyVals> {
        self.0.upgrade().expect("the tests keep the list")
    }
}

impl ArgumentParser<Latexlike> for Delegating {
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, Latexlike>,
        spec: &ArgumentSpec<Latexlike>,
    ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
        self.target().parse_argument(cx, spec)
    }

    fn serialize_nested_argument_spec(
        &self,
        argument_spec: &Spec,
        cx: &mut SerializeContext<'_, Latexlike>,
    ) -> Result<Option<SerialValue>, SerializeError> {
        self.target().serialize_nested_argument_spec(argument_spec, cx)
    }

    fn deserialize_nested_argument_spec(
        &self,
        value: &SerialValue,
        cx: &mut DeserializeContext<'_, Latexlike>,
    ) -> Result<Spec, DeserializeError> {
        self.target().deserialize_nested_argument_spec(value, cx)
    }
}

#[test]
fn a_list_that_reaches_itself_is_searched_once() {
    // Thirty keys lead back to the list, so that a search without a record of its visits
    // would not end. Only the last key holds a list of its own.
    let deep = spec(MarkerArgumentParser::new("*"));
    let cyclic = Arc::new_cyclic(|this: &Weak<KeyVals>| {
        let mut cyclic = list();
        for i in 0..30 {
            cyclic = cyclic.with_key(format!("k{i}"), spec(Delegating(this.clone())));
        }
        cyclic.with_key("z", spec(list().with_key("deep", Arc::clone(&deep))))
    });
    let argument = Arc::new(ArgumentSpec::new_unnamed(Arc::clone(&cyclic)));
    let package = kv_package([("kv", vec![Arc::clone(&argument), argument])]);
    let kv = macro_spec(&package, "kv");

    // One session throughout: a search leaves nothing behind for the next one, whether it
    // found the argument spec or not.
    let mut session = SerdeSession::<Latexlike>::new();
    for _ in 0..2 {
        let error = write_in(&mut session, Some(&kv), &[&spec(list())]).unwrap_err();
        assert!(
            matches!(innermost_write(&error), SerializeError::UnidentifiedArgumentSpec { name: None }),
            "{error}"
        );
        write_in(&mut session, Some(&kv), &[&deep, &deep]).unwrap();
    }

    // Such a configuration parses and round-trips.
    let language = kv_language(package);
    let (result, back) = round_trip(&language, "\\kv[k1=[k2=[z=[deep=*]]]][x=1]");
    let (before, after) = (list_of(result.tree.root().child(0).unwrap(), 0), list_of(back.root().child(0).unwrap(), 0));
    assert_eq!(read(before), read(after));
    let innermost = value_list(value_list(value_list(after, "k1"), "k2"), "z");
    assert!(Arc::ptr_eq(value_spec(innermost, "deep"), &deep));
}

/// A parser that holds one argument spec and creates a list around it whenever it is called.
#[derive(Debug)]
struct Composing(Spec);

impl Composing {
    fn list(&self) -> KeyVals {
        list().with_key("a", Arc::clone(&self.0)).with_unknown_key_value(Arc::clone(&self.0))
    }
}

impl ArgumentParser<Latexlike> for Composing {
    fn parse_argument(
        &self,
        cx: &mut ParseContext<'_, '_, Latexlike>,
        spec: &ArgumentSpec<Latexlike>,
    ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
        self.list().parse_argument(cx, spec)
    }

    fn serialize_nested_argument_spec(
        &self,
        argument_spec: &Spec,
        cx: &mut SerializeContext<'_, Latexlike>,
    ) -> Result<Option<SerialValue>, SerializeError> {
        // The list lives on the stack, so the lists of two such calls can have one address.
        self.list().serialize_nested_argument_spec(argument_spec, cx)
    }

    fn deserialize_nested_argument_spec(
        &self,
        value: &SerialValue,
        cx: &mut DeserializeContext<'_, Latexlike>,
    ) -> Result<Spec, DeserializeError> {
        self.list().deserialize_nested_argument_spec(value, cx)
    }
}

#[test]
fn a_search_tells_apart_the_lists_that_a_parser_creates_for_each_call() {
    let deep = spec(MarkerArgumentParser::new("*"));
    let mut outer = list();
    for i in 0..20 {
        outer = outer.with_key(format!("p{i}"), spec(Composing(spec(MarkerArgumentParser::new("!")))));
    }
    let outer = outer.with_key("q", spec(Composing(spec(list().with_key("deep", Arc::clone(&deep))))));
    let language = kv_language(kv_package([("kv", vec![spec(outer)])]));
    let (_, back) = round_trip(&language, "\\kv[p0=[a=!],q=[a=[deep=*]]]");
    let after = list_of(back.root().child(0).unwrap(), 0);
    let innermost = value_list(value_list(after, "q"), "a");
    assert!(Arc::ptr_eq(value_spec(innermost, "deep"), &deep));
}

#[test]
fn a_search_asks_a_shared_argument_spec_once() {
    // Two keys of every list hold the same argument spec, which holds the next list: there
    // are 2^40 paths to the innermost one.
    let target = spec(MarkerArgumentParser::new("*"));
    let two_keys = |inner: Spec| {
        list().with_key("a", Arc::clone(&inner)).with_key("b", Arc::clone(&inner)).with_unknown_key_value(inner)
    };
    let argument = (0..40).fold(Arc::clone(&target), |inner, _| spec(two_keys(inner)));
    let package = kv_package([("kv", vec![argument])]);
    let kv = macro_spec(&package, "kv");
    write(Some(&kv), &[&target]).unwrap();
    let error = write(Some(&kv), &[&spec(list())]).unwrap_err();
    assert!(matches!(innermost_write(&error), SerializeError::UnidentifiedArgumentSpec { .. }), "{error}");
}

#[test]
fn many_values_can_lead_back_to_one_list() {
    // More of them than a serialized value has levels: the way back is no level of its own.
    let deep = spec(MarkerArgumentParser::new("*"));
    let cyclic = Arc::new_cyclic(|this: &Weak<KeyVals>| {
        let mut cyclic = list();
        for i in 0..200 {
            cyclic = cyclic.with_key(format!("k{i}"), spec(Delegating(this.clone())));
        }
        cyclic.with_key("z", spec(list().with_key("deep", Arc::clone(&deep))))
    });
    let package = kv_package([("kv", vec![Arc::new(ArgumentSpec::new_unnamed(Arc::clone(&cyclic)))])]);
    write(Some(&macro_spec(&package, "kv")), &[&deep]).unwrap();
}

/// A parser that creates another list at every step of a search.
#[derive(Debug)]
struct Endless;

impl ArgumentParser<Latexlike> for Endless {
    fn parse_argument(
        &self,
        _cx: &mut ParseContext<'_, '_, Latexlike>,
        _spec: &ArgumentSpec<Latexlike>,
    ) -> ConstructParserResult<Latexlike, Option<ParsedArgumentNodes<Latexlike>>> {
        Ok(None)
    }

    fn serialize_nested_argument_spec(
        &self,
        argument_spec: &Spec,
        cx: &mut SerializeContext<'_, Latexlike>,
    ) -> Result<Option<SerialValue>, SerializeError> {
        let list = list().with_key("a", spec(Endless)).with_key("b", spec(Endless));
        list.serialize_nested_argument_spec(argument_spec, cx)
    }
}

#[test]
fn lists_nested_beyond_the_limit_of_a_value_are_a_typed_error() {
    // `levels` lists, one inside the other, and the value spec of the innermost.
    let nested = |levels: usize| {
        let target = spec(MarkerArgumentParser::new("*"));
        let argument = (0..levels).fold(Arc::clone(&target), |inner, _| spec(list().with_key("a", inner)));
        (argument, target)
    };
    let write = |argument: Spec, target: &Spec| {
        let package = kv_package([("kv", vec![argument])]);
        write(Some(&macro_spec(&package, "kv")), &[target]).map(|segment| (package, segment))
    };
    let (argument, target) = nested(40);
    let (package, segment) = write(argument, &target).unwrap();
    session_factory(vec![package])().push_segment(pass_through(segment)).unwrap();

    // Beyond the limit of an entry, beyond the limit of the search, and without an end.
    let too_deep = [nested(60), nested(200), (spec(Endless), spec(list()))];
    for (argument, target) in too_deep {
        let error = write(argument, &target).map(|_| ()).unwrap_err();
        assert!(
            matches!(innermost_write(&error), SerializeError::Value(SerialValueError::NestingTooDeep { .. })),
            "{error}"
        );
    }

    // A shallow argument spec behind a deeper list, which is searched first.
    let (deep, _) = nested(70);
    let target = spec(MarkerArgumentParser::new("*"));
    let shallow = spec(list().with_key("t", Arc::clone(&target)));
    let behind = |first: &'static str| {
        spec(list().with_key(first, Arc::clone(&deep)).with_key("m", Arc::clone(&shallow)))
    };
    let error = write(behind("a"), &target).map(|_| ()).unwrap_err();
    assert!(
        matches!(innermost_write(&error), SerializeError::Value(SerialValueError::NestingTooDeep { .. })),
        "{error}"
    );
    write(behind("z"), &target).unwrap();
}

/// An owner that owns itself, through a cell that is filled after its creation.
#[derive(Debug, Default)]
struct SelfOwned(std::sync::OnceLock<Weak<StandaloneArgumentsSpec<Latexlike>>>);

impl SerializableObject<Latexlike> for SelfOwned {
    fn serialize_object(&self, cx: &mut SerializeContext<'_, Latexlike>) -> Result<SerialEntry, SerializeError> {
        let standalone: AnySpec = self.0.get().unwrap().upgrade().unwrap();
        cx.intern_spec(&standalone)?;
        Err(SerializeError::failed("unreachable in this test"))
    }
}

impl CallableSpec<Latexlike> for SelfOwned {}

#[test]
fn an_owner_that_refers_back_to_the_spec_is_a_reference_cycle() {
    let owner = Arc::new(SelfOwned::default());
    let standalone = Arc::new(StandaloneArgumentsSpec::new(Some(Arc::clone(&owner) as AnySpec), []));
    owner.0.set(Arc::downgrade(&standalone)).unwrap();
    let error = SerdeSession::<Latexlike>::new().intern_spec(&(standalone as AnySpec)).unwrap_err();
    assert!(matches!(innermost_write(&error), SerializeError::ReferenceCycle { .. }), "{error}");
}
