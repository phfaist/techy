//! The serialized shapes of the crate's own callable specs and providers.
//!
//! A package goes by identity ([`WirePackage`]); a scope and a fallback provider are
//! written in full ([`WireScope`], [`WireFallbackProvider`], their specs as positions in
//! the specs table); a spec goes by identity ([`WireSpecIdentity`]: its provider's
//! position plus the key it is defined under); and the error spec has a self-contained
//! form ([`WireErrorSpec`]). Written and read by the impls in
//! [`drivers::specs`](crate::serialize::drivers::specs).
//!
//! The spec of arguments on their own is a reference to its owner plus one value per
//! argument spec ([`WireStandaloneArgumentsSpec`]). Each value is the owner's: by default
//! a [`WireOwnedArgumentSpec`], which can hold a value of an argument parser. What an
//! argument parser writes is its own affair and is defined beside the parser.
//!
//! The callable types are stored as [`SerialValue`]s produced by the language's own
//! conversion.

use alloc::string::String;
use alloc::vec::Vec;

use crate::serialize::drivers::{ProviderIndex, SpecIndex};
use crate::serialize::value::SerialValue;

use super::super::error::SerialValueError;
use super::{FromSerialValue, ToSerialValue};

/// A package, by identity: its name. Wire names not yet frozen (see the
/// `techy::serialize` module documentation, "Stability of the serialized form").
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WirePackage {
    /// The package's name.
    #[serial(name = "name")]
    pub(crate) name: String,
}

/// A scope, in full: its name and its definitions.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireScope {
    /// The scope's name.
    #[serial(name = "name")]
    pub(crate) name: String,
    /// The definitions, ordered by callable type then name.
    #[serial(name = "definitions")]
    pub(crate) definitions: Vec<WireDefinition>,
}

/// One definition of a scope.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireDefinition {
    /// The invocation form, in the language's own form (`CallableTypeId`'s value
    /// conversion).
    #[serial(name = "callable_type")]
    pub(crate) callable_type: SerialValue,
    /// The defined name.
    #[serial(name = "name")]
    pub(crate) name: String,
    /// The spec.
    #[serial(name = "spec")]
    pub(crate) spec: SpecIndex,
}

/// A fallback provider, in full: its name and its per-callable-type fallbacks.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireFallbackProvider {
    /// The provider's name.
    #[serial(name = "name")]
    pub(crate) name: String,
    /// The fallbacks, ordered by callable type.
    #[serial(name = "fallbacks")]
    pub(crate) fallbacks: Vec<WireFallback>,
}

/// One fallback of a fallback provider.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireFallback {
    /// The invocation form, in the language's own form.
    #[serial(name = "callable_type")]
    pub(crate) callable_type: SerialValue,
    /// The fallback spec.
    #[serial(name = "spec")]
    pub(crate) spec: SpecIndex,
}

/// A spec by identity: the provider that defines it, the invocation form, and the
/// definition key it is defined under.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireSpecIdentity {
    /// The defining provider.
    #[serial(name = "provider")]
    pub(crate) provider: ProviderIndex,
    /// The invocation form, in the language's own form.
    #[serial(name = "callable_type")]
    pub(crate) callable_type: SerialValue,
    /// The definition key.
    #[serial(name = "definition")]
    pub(crate) key: WireDefinitionKey,
}

/// The key a spec is defined under: a callable name or a specials trigger.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) enum WireDefinitionKey {
    /// A callable name.
    #[serial(name = "name")]
    Name(String),
    /// A specials trigger.
    #[serial(name = "trigger")]
    Trigger(String),
}

/// The error spec's self-contained form.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireErrorSpec {
    /// The optional detail of the diagnostic.
    #[serial(name = "detail")]
    pub(crate) detail: Option<String>,
}

/// The spec of arguments on their own (`StandaloneArgumentsSpec`): its owner, and what the
/// owner wrote for each of the argument specs.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireStandaloneArgumentsSpec {
    /// The owner.
    #[serial(name = "owner")]
    pub(crate) owner: SpecIndex,
    /// The argument specs, in order, each in the owner's own form.
    #[serial(name = "arguments")]
    pub(crate) arguments: Vec<SerialValue>,
}

/// The default form in which an owner identifies an argument spec: the index of a declared
/// argument, or that index with the value of the argument's parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WireOwnedArgumentSpec {
    /// The declared argument spec at this index: the bare integer.
    Declared(usize),
    /// An argument spec of the parser of a declared argument.
    Nested(WireNestedInArgument),
}

/// An argument spec that the parser of the declared argument `argument` identifies.
#[derive(Debug, Clone, PartialEq, Eq, ToSerialValue, FromSerialValue)]
pub(crate) struct WireNestedInArgument {
    /// The index of the declared argument.
    #[serial(name = "argument")]
    pub(crate) argument: usize,
    /// The parser's own form. Not an `Option`: a parser may write a null.
    #[serial(name = "nested")]
    pub(crate) nested: SerialValue,
}

impl ToSerialValue for WireOwnedArgumentSpec {
    fn to_serial_value(&self) -> Result<SerialValue, SerialValueError> {
        match self {
            WireOwnedArgumentSpec::Declared(argument) => argument.to_serial_value(),
            WireOwnedArgumentSpec::Nested(nested) => nested.to_serial_value(),
        }
    }
}

impl FromSerialValue for WireOwnedArgumentSpec {
    fn from_serial_value(value: &SerialValue) -> Result<Self, SerialValueError> {
        match value {
            SerialValue::Map(_) => {
                WireNestedInArgument::from_serial_value(value).map(WireOwnedArgumentSpec::Nested)
            }
            _ => usize::from_serial_value(value).map(WireOwnedArgumentSpec::Declared),
        }
    }
}
