//! Callable specs: the behavior attached to anything invocable from the token stream.
//!
//! A [`CallableSpec`] describes what a callable *does*, not the form or the name under
//! which it is invoked. The invocation form is the language's closed
//! [`Lang::CallableTypeId`](crate::core::Lang); the name is held by the key the
//! provider stores the spec under (normalized) and appears on the parsed node (the
//! invocation spelling as written). One spec value may therefore be stored under
//! several names, and the same shared spec can answer for every unknown callable of a
//! callable type — that is how a
//! [`FallbackProvider`](crate::core::specs::FallbackProvider) works.
//!
//! [`StdCallableSpec`] is the standard implementation: a spec's declarative surface is
//! the [`ArgumentSpec`] list it exposes, with one entry per argument that *configures*
//! an invocation. The argument model follows pylatexenc's `LatexArgumentSpec`.
//!
//! An argument **is a parser**: every argument routes to an [`ArgumentParser`] object,
//! whose entry point is [`parse_argument`] and which returns
//! [`ParsedArgumentNodes`]. The standard forms (delimited group, optional group,
//! literal marker, …) are core construct parsers, parameterized by group types and
//! rules; the core privileges no argument *spelling* of its own. Overriding
//! [`CallableSpec::make_invocation_parser`] replaces the whole invocation parse
//! instead, which is what `\verb`-like constructs need.
//!
//! Slots — a parsed callable's *content regions*, such as an environment body — have
//! no spec-side declaration; they exist only as records
//! ([`ParsedSlot`](crate::core::node::ParsedSlot)) created by the parser that reads the
//! body. A spec announces that it takes material at all through
//! [`CallableSpec::requires_content`].
//!
//! [`parse_argument`]: ArgumentParser::parse_argument
//!
//! Resolving a name to a spec — [`SpecsProvider`](crate::core::specs::SpecsProvider),
//! [`ScopeStack`](crate::core::specs::ScopeStack) and the rest — is in the neighboring
//! [`scopes`](crate::scopes) module.

mod callable;
mod structure;

pub use callable::{
    CallableSpec, FrameRole, IntoCallableSpec, StandaloneArgumentsSpec, StdCallableSpec,
};
pub use structure::{ArgumentParser, ArgumentSpec, IntoArgumentParser, ParsedArgumentNodes};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Lang;
    use alloc::string::String;
    use alloc::sync::Arc;

    #[derive(Debug, Clone, Copy)]
    struct PlainLang;
    impl Lang for PlainLang {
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
        type Driver = crate::engine::StdParseDriver;
        fn make_node_ext(
            _kind: &crate::node::NodeKind<Self>,
            _span: &crate::source::SourceSpan<Self::SourceOrigin>,
            _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
            _children: crate::node::StagedChildren<'_, Self>,
        ) -> Result<(), crate::node::NodeBuildError> {
            Ok(())
        }
    }

    /// Stand-in for the standard argument parsers (delimited group, optional group,
    /// marker, …) — never invoked here; structure tests only.
    #[derive(Debug)]
    struct StubParser;
    impl<L: Lang> ArgumentParser<L> for StubParser {
        fn parse_argument(
            &self,
            _cx: &mut crate::constructs::ParseContext<'_, '_, L>,
            _spec: &ArgumentSpec<L>,
        ) -> crate::constructs::ConstructParserResult<L, Option<ParsedArgumentNodes<L>>> {
            Ok(None)
        }
    }

    fn stub() -> Arc<dyn ArgumentParser<PlainLang>> {
        Arc::new(StubParser)
    }

    // The named-first constructor family (DESIGN_RATIONALE.md
    // [§dd-dr:named-first-constructors]): `new(parser, name)` is the encouraged
    // spelling, `new_unnamed(parser)` the marked anonymous one; the parser passes by
    // value, pre-`Arc`'d, or as an `Arc<dyn …>` through the sealed
    // `IntoArgumentParser` conversion — shared handles pass through without
    // double-wrap.
    #[test]
    fn argument_spec_constructors_take_names_and_any_parser_shape() {
        // By value — no `Arc::new` at the call site.
        let by_value: ArgumentSpec<PlainLang> = ArgumentSpec::new(StubParser, "title");
        assert_eq!(by_value.name.as_deref(), Some("title"));

        // Pre-`Arc`'d concrete parser: the same allocation ends up stored.
        let shared = Arc::new(StubParser);
        let from_arc: ArgumentSpec<PlainLang> = ArgumentSpec::new_unnamed(Arc::clone(&shared));
        assert_eq!(from_arc.name, None);
        assert!(core::ptr::eq(
            Arc::as_ptr(&shared) as *const (),
            Arc::as_ptr(&from_arc.parser) as *const (),
        ));

        // `Arc<dyn ArgumentParser>` passes through as-is.
        let dyn_parser: Arc<dyn ArgumentParser<PlainLang>> = Arc::new(StubParser);
        let from_dyn = ArgumentSpec::new(Arc::clone(&dyn_parser), "label");
        assert!(Arc::ptr_eq(&from_dyn.parser, &dyn_parser));
        assert_eq!(from_dyn.name.as_deref(), Some("label"));
    }

    #[test]
    fn default_trait_methods_are_the_neutral_callable() {
        #[derive(Debug)]
        struct Bare;
        impl crate::serialize::SerializableObject<PlainLang> for Bare {}
        impl CallableSpec<PlainLang> for Bare {}

        let spec = Bare;
        assert!(CallableSpec::<PlainLang>::arguments(&spec).is_empty());
        // No arguments ⇒ nothing that couldn't match empty ⇒ bare use is fine.
        assert!(!CallableSpec::<PlainLang>::requires_content(&spec));
    }

    #[test]
    fn std_callable_spec_exposes_its_structure() {
        // \section*[placement]{title}-shaped (the stubs stand in for the core's
        // marker / optional-group / group parsers).
        let spec = StdCallableSpec::new([
            ArgumentSpec::new_unnamed(stub()),
            ArgumentSpec::new(stub(), "placement"),
            ArgumentSpec::new_unnamed(stub()),
        ]);

        let dyn_spec: &dyn CallableSpec<PlainLang> = &spec;
        assert_eq!(dyn_spec.arguments().len(), 3);
        assert_eq!(dyn_spec.arguments()[1].name.as_deref(), Some("placement"));
    }

    // --- arguments on their own ([§dd-dr:standalone-arguments]) ------------------------

    #[test]
    fn standalone_arguments_spec_returns_what_it_was_given() {
        let owner: Arc<dyn CallableSpec<PlainLang>> = Arc::new(StdCallableSpec::default());
        let first = Arc::new(ArgumentSpec::new(stub(), "first"));
        let second = Arc::new(ArgumentSpec::new_unnamed(stub()));

        let spec = StandaloneArgumentsSpec::new(
            Some(Arc::clone(&owner)),
            [Arc::clone(&first), Arc::clone(&second)],
        );
        assert!(Arc::ptr_eq(spec.owner().unwrap(), &owner));

        // Through the trait object, as a node stores the spec, and back by downcast.
        let shared: Arc<dyn CallableSpec<PlainLang>> = Arc::new(spec);
        assert_eq!(shared.arguments().len(), 2);
        assert!(Arc::ptr_eq(&shared.arguments()[0], &first));
        assert!(Arc::ptr_eq(&shared.arguments()[1], &second));
        assert!(shared.provenance().is_none());
        let recovered = (&*shared as &dyn core::any::Any)
            .downcast_ref::<StandaloneArgumentsSpec<PlainLang>>()
            .unwrap();
        assert!(Arc::ptr_eq(recovered.owner().unwrap(), &owner));

        // Without an owner.
        let ownerless = StandaloneArgumentsSpec::new(None, [first]);
        assert!(ownerless.owner().is_none());
        assert_eq!(ownerless.arguments().len(), 1);
    }

    #[test]
    fn standalone_arguments_spec_debug_does_not_descend_into_the_owner() {
        // An owner whose own `Debug` must not run: it stands for one that refers back
        // to the standalone spec, whose dump would never end.
        struct Owner(Vec<Arc<ArgumentSpec<PlainLang>>>);
        impl core::fmt::Debug for Owner {
            fn fmt(&self, _f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                panic!("the owner's own `Debug` ran")
            }
        }
        impl crate::serialize::SerializableObject<PlainLang> for Owner {}
        impl CallableSpec<PlainLang> for Owner {
            fn arguments(&self) -> &[Arc<ArgumentSpec<PlainLang>>] {
                &self.0
            }
        }

        let owner: Arc<dyn CallableSpec<PlainLang>> =
            Arc::new(Owner(alloc::vec![Arc::new(ArgumentSpec::new(stub(), "options"))]));
        let value = Arc::new(ArgumentSpec::new(stub(), "value"));
        let dump = alloc::format!("{:?}", StandaloneArgumentsSpec::new(Some(owner), [value]));
        // The owner is described by its argument names, the spec's own argument in full.
        assert!(dump.contains("options"), "{dump}");
        assert!(dump.contains("value"), "{dump}");
        assert!(dump.contains("StubParser"), "{dump}");
    }

    #[test]
    fn requires_content_derives_from_the_arguments() {
        /// A stand-in mandatory parser: cannot match empty.
        #[derive(Debug)]
        struct MandatoryStub;
        impl<L: Lang> ArgumentParser<L> for MandatoryStub {
            fn parse_argument(
                &self,
                _cx: &mut crate::constructs::ParseContext<'_, '_, L>,
                _spec: &ArgumentSpec<L>,
            ) -> crate::constructs::ConstructParserResult<L, Option<ParsedArgumentNodes<L>>>
            {
                Ok(None)
            }
            fn can_match_empty(&self) -> bool {
                false
            }
        }

        // StubParser keeps the trait default: can match empty (the pylatexenc
        // base-class polarity).
        let optional_only: StdCallableSpec<PlainLang> =
            StdCallableSpec::new([ArgumentSpec::new_unnamed(stub())]);
        assert!(!CallableSpec::requires_content(&optional_only));

        let with_mandatory: StdCallableSpec<PlainLang> = StdCallableSpec::new([
            ArgumentSpec::new_unnamed(stub()),
            ArgumentSpec::new_unnamed(MandatoryStub),
        ]);
        assert!(CallableSpec::requires_content(&with_mandatory));

        // The override channel for body-bearing takeover specs (`\begin`, `\verb`):
        // declares nothing, still takes material.
        #[derive(Debug)]
        struct TakeoverSpec;
        impl crate::serialize::SerializableObject<PlainLang> for TakeoverSpec {}
        impl CallableSpec<PlainLang> for TakeoverSpec {
            fn requires_content(&self) -> bool {
                true
            }
        }
        assert!(CallableSpec::requires_content(&TakeoverSpec));
    }

    #[test]
    fn custom_argument_parser_and_delta_need_no_invocation_parser() {
        // The pylatexenc mid-granularity extension point: a bespoke argument parser and
        // a per-argument parsing-state delta, declared without a custom invocation
        // parser. (Renamed July 2026 — "have a slot" collided with the record-level
        // slot vocabulary, which this test is not about.)
        #[derive(Debug)]
        struct CharsOnly;
        impl ArgumentParser<PlainLang> for CharsOnly {
            fn parse_argument(
                &self,
                _cx: &mut crate::constructs::ParseContext<'_, '_, PlainLang>,
                _spec: &ArgumentSpec<PlainLang>,
            ) -> crate::constructs::ConstructParserResult<
                PlainLang,
                Option<ParsedArgumentNodes<PlainLang>>,
            > {
                Ok(None)
            }
        }

        let spec: StdCallableSpec<PlainLang> = StdCallableSpec::new([
            ArgumentSpec::new(CharsOnly, "label")
                .with_state_delta(crate::state::ParsingStateDelta::new()),
        ]);

        let arg = &spec.arguments[0];
        assert!(arg.parsing_state_delta.is_some());
        // Specs stay debuggable through the dyn parser.
        let dump = alloc::format!("{:?}", spec);
        assert!(dump.contains("CharsOnly"));
    }
}
