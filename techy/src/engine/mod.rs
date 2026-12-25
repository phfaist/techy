//! Engine orchestration: [`ParserSession`], the root object of one parse, and the
//! [`ParseDriver`] behavior object.
//!
//! A session holds everything one parse **accumulates** — the staging
//! [`NodeTreeBuilder`], the [`Diagnostics`] sink, the derivation memos, the live frame
//! stack — and [`finish`](ParserSession::finish) freezes it into a [`ParseResult`].
//! Sessions are transient: one parse each, no reuse. Parse *behavior*, the
//! [`Recovery`] policy included, belongs to the language's [`ParseDriver`] instead.
//!
//! The [`Language<L>`] bundle is the long-lived counterpart: the initial state and the
//! driver instance, with the [`parse()`](Language::parse) shorthand and the
//! configurable [`parse_setup()`](Language::parse_setup) → [`ParseSetup::parse`] entry
//! running reader → root parser → `finish()`.
//!
//! `ParseResult` deliberately has no `'env` lifetime and no `Language` reference:
//! nodes are self-contained, so results outlive the bundle that produced them.

mod descent_guard;
mod driver;
mod language;
mod state_memo;

use core::fmt;

use crate::error::{
    Diagnostic, DiagnosticData, Diagnostics, ParseError, Recovery, Severity, TraceFrame,
};
use crate::node::{BuildId, NodeBuildError, NodeTree, NodeTreeBuilder};
use crate::source::SourceSpan;
use crate::spec::{CallableSpec, FrameRole};
use crate::state::{
    DeriveError, FeaturePresence, Lang, LangFeatures, ParsingState, ParsingStateDelta,
    ParsingStateStack,
};
use crate::token::GroupRule;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use state_memo::{
    GroupInteriorEntry, GroupInteriorKey, GroupInteriorMemo, GroupInteriorProbe, StateMemo,
    StateMemoKey, StateMemoProbe,
};

pub use descent_guard::{
    DescentGuard, DescentLimit, DescentRefusal, DescentWarning, StdDescentGuard,
    StdDescentGuardInit,
};
pub use driver::{
    resolve_command_in_scopes, CommandResolution, CommandResolver, ParseDriver,
    ResolvedCallable, ScopesCommandResolver, StdParseDriver,
};
pub use language::{Language, ParseSetup};

/// One construct that a parse currently has open: an entry of the session's parse
/// frame stack.
///
/// The stack is what lets a reported problem say which group, argument, or
/// environment the parser was inside. Frames are pushed and popped at every descent
/// by
/// [`ParseContext::with_frame`](crate::core::constructs::ParseContext::with_frame), and
/// [`ParserSession::snapshot_frames`] copies the live stack into
/// [`TraceFrame`]s — which are not generic over the language type `L` — whenever a
/// condition is recorded.
///
/// Building a frame allocates nothing (only `Arc` reference counts change), because a
/// push happens once per construct in every parse; the title is rendered only when a
/// snapshot is taken, that is, only when a problem is being reported.
pub struct Frame<L: Lang> {
    /// How the frame's traceback title is produced at snapshot time.
    pub title: FrameTitle<L>,
    /// Where in the source the parse descended (the traceback's location line).
    pub span: SourceSpan<L::SourceOrigin>,
}

/// How a [`Frame`]'s title is produced when the stack is snapshotted.
///
/// The variants name mechanisms rather than kinds of construct: the engine has no
/// vocabulary for macros or environments, so a callable's title is produced by its
/// own spec, through
/// [`stack_frame_title`](CallableSpec::stack_frame_title), at the moment a snapshot
/// is taken.
pub enum FrameTitle<L: Lang> {
    /// A fixed title.
    Static(&'static str),
    /// `label ‘<slice>’`, quoting a source slice (a group's open delimiter, an
    /// environment's name).
    Quoted {
        /// The label preceding the quoted slice.
        label: &'static str,
        /// The span whose content is quoted.
        name: SourceSpan<L::SourceOrigin>,
    },
    /// A callable's frame, titled by the spec's
    /// [`stack_frame_title`](CallableSpec::stack_frame_title) hook.
    Callable {
        /// The invocation's behavior spec.
        spec: Arc<dyn CallableSpec<L>>,
        /// Which part of the callable's parse the frame covers.
        role: FrameRole,
        /// The span of the invocation spelling, quoted into the title.
        name: SourceSpan<L::SourceOrigin>,
    },
}

impl<L: Lang> Frame<L> {
    /// Render the live frame into a snapshot [`TraceFrame`] — run only when a
    /// condition is recorded: titles
    /// allocate here, never on push.
    fn render(&self) -> TraceFrame<L::SourceOrigin> {
        let title = match &self.title {
            FrameTitle::Static(title) => String::from(*title),
            FrameTitle::Quoted { label, name } => {
                format!("{} ‘{}’", label, name.content())
            }
            FrameTitle::Callable { spec, role, name } => {
                spec.stack_frame_title(*role, name.content())
            }
        };
        TraceFrame::new(title, self.span.clone())
    }
}

// Manual Debug impls: derives would demand `L: Debug` although only associated types
// (already bounded) and `Arc`s are stored.

impl<L: Lang> fmt::Debug for Frame<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("title", &self.title)
            .field("span", &self.span)
            .finish()
    }
}

impl<L: Lang> fmt::Debug for FrameTitle<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameTitle::Static(title) => f.debug_tuple("Static").field(title).finish(),
            FrameTitle::Quoted { label, name } => f
                .debug_struct("Quoted")
                .field("label", label)
                .field("name", name)
                .finish(),
            FrameTitle::Callable { spec, role, name } => f
                .debug_struct("Callable")
                .field("spec", spec)
                .field("role", role)
                .field("name", name)
                .finish(),
        }
    }
}

/// The error that [`ParserSession::derived_state`] and
/// [`ParserSession::group_interior_state`] return when the derivation of a parsing
/// state fails, or when [`ParseDriver::observe_transition`] returns an error for the
/// transition.
///
/// The two variants call for different handling. A [`DeriveError`] lists the
/// operations that failed and contains a recovered state, with which a tolerant caller
/// can continue. A [`ParseError`] returned by [`ParseDriver::observe_transition`] ends
/// the parse. The `Display` text of this error is the text of the error that it
/// contains.
#[allow(clippy::large_enum_variant)] // large `Derive` arm by design — see `DeriveError`
#[non_exhaustive]
pub enum SessionDeriveError<L: Lang> {
    /// The derivation failed, with the error that [`ParsingState::derived`] returns.
    Derive(DeriveError<L>),
    /// [`ParseDriver::observe_transition`] returned an error. The session returns no
    /// state and memoizes nothing for this transition.
    Observe(ParseError<L::SourceOrigin>),
}

impl<L: Lang> fmt::Display for SessionDeriveError<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionDeriveError::Derive(error) => fmt::Display::fmt(error, f),
            SessionDeriveError::Observe(error) => fmt::Display::fmt(error, f),
        }
    }
}

// Manual Debug: a derive would demand `L: Debug` although only bounded associated
// data is stored (the `DeriveError` pattern).
impl<L: Lang> fmt::Debug for SessionDeriveError<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionDeriveError::Derive(error) => f.debug_tuple("Derive").field(error).finish(),
            SessionDeriveError::Observe(error) => {
                f.debug_tuple("Observe").field(error).finish()
            }
        }
    }
}

impl<L: Lang> core::error::Error for SessionDeriveError<L> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            SessionDeriveError::Derive(error) => Some(error),
            SessionDeriveError::Observe(error) => Some(error),
        }
    }
}

/// Everything one parse accumulates: the nodes being staged, the diagnostics, and the
/// bookkeeping the engine needs while the parse runs.
///
/// A session is created for one parse and consumed by
/// [`finish`](ParserSession::finish), which freezes it into a [`ParseResult`]. It is
/// the only mutable part of a parse — trees, states, and specs are all immutable —
/// and construct parsers reach it as
/// [`ParseContext::session`](crate::core::constructs::ParseContext::session).
///
/// [`diagnostics`](ParserSession::diagnostics) and [`ext`](ParserSession::ext) are
/// public fields, so a parser can record a diagnostic or update the language's own
/// per-parse data directly. The node builder is deliberately private: nodes are
/// staged only through
/// [`ParseContext::stage_node`](crate::core::constructs::ParseContext::stage_node), which
/// creates the node extension as it goes, so no parser can stage a node with its
/// extension left unpopulated. Read staged nodes back with
/// [`ParseContext::staged_nodes`](crate::core::constructs::ParseContext::staged_nodes).
///
/// Most programs never touch a session: [`Language::parse`] creates and finishes one.
/// Construct it directly when driving construct parsers yourself, over a
/// [`ParseContext`](crate::core::constructs::ParseContext) you built.
pub struct ParserSession<L: Lang> {
    /// The staging node builder (crate-internal; see the type docs).
    pub(crate) builder: NodeTreeBuilder<L>,
    /// The diagnostics accumulated so far.
    pub diagnostics: Diagnostics<L::SourceOrigin>,
    /// The parse-global mutable language extension ([`Lang::SessionExt`],
    /// `Default`-initialized): the preset-owned mutable object of a parse — transition
    /// observation counters ([`ParseDriver::observe_transition`]), parse-global caches.
    pub ext: L::SessionExt,
    /// The derivation memo:
    /// overrides-only derivations (token rules and/or mode) deduplicated by
    /// [`derived_state`](ParserSession::derived_state), keyed on base-state `Arc`
    /// identity plus the delta's overrides — rule payloads by `Arc` identity, the mode
    /// override by value (see [`state_memo`]). Entries hold their key `Arc`s alive, so
    /// pointer keys cannot be reused (no ABA hazard); retention is bounded by the
    /// session — one transient parse.
    state_memo: StateMemo<L>,
    /// The group-interior derivation memo: one entry per `(base, rule)`
    /// descent — the canonical expecting-close derivation *merged with the driver's*
    /// [`group_interior_delta`](ParseDriver::group_interior_delta), which runs on memo
    /// miss only. Deliberately separate from [`state_memo`](ParserSession::state_memo):
    /// sharing it would let a hand-built expecting-close delta collide with a
    /// driver-augmented descent under one key (see [`state_memo`] module docs).
    group_interior_memo: GroupInteriorMemo<L>,
    /// The live parse-frame stack, outermost first:
    /// maintained exclusively by
    /// [`ParseContext::with_frame`](crate::core::constructs::ParseContext::with_frame)
    /// (closure-scoped push/pop) and snapshotted — innermost first — into every
    /// condition the recover funnel records. Private: the push/pop balance is an
    /// invariant.
    frames: Vec<Frame<L>>,
    /// The live **enclosing-state stack** ([`ParsingStateStack`]): the states the
    /// parse descended through, pushed/popped at the same descent points as the
    /// frame stack — maintained exclusively by
    /// [`ParseContext::with_parsing_state`](crate::core::constructs::ParseContext::with_parsing_state)
    /// (closure-scoped push/pop) and lent by reference to the driver's
    /// event-lowering hook ([`ParseDriver::resolve_state_event`]) inside
    /// [`ParseContext::derive_state`](crate::core::constructs::ParseContext::derive_state).
    /// The engine retains exactly these states implicitly anyway (leaving a scope
    /// structurally restores the outer `Arc`) — the stack only materializes them,
    /// and it is dropped with the session: no ancestry data survives into parsed
    /// material. Private: the push/pop balance is an invariant.
    state_stack: ParsingStateStack<L>,
    /// The live stack of **arguments owners**, outermost first: the callable specs
    /// whose arguments are being parsed — maintained exclusively by
    /// [`ParseContext::with_arguments_owner`](crate::core::constructs::ParseContext::with_arguments_owner)
    /// (closure-scoped push/pop) and read through
    /// [`ParseContext::arguments_owner`](crate::core::constructs::ParseContext::arguments_owner).
    /// Private: the push/pop balance is an invariant.
    // Why a parser needs to know the owner: [§dd-dr:standalone-arguments].
    arguments_owners: Vec<Arc<dyn CallableSpec<L>>>,
    /// The per-parse [`StdDescentGuard`] instance, consulted by
    /// [`ParseContext::parse_construct`](crate::core::constructs::ParseContext::parse_construct)
    /// before every descent. [`ParseSetup::parse`] installs it eagerly at
    /// parse entry (through
    /// [`install_descent_guard`](ParserSession::install_descent_guard)); a
    /// hand-built session that never installs one gets a
    /// default-configured guard lazily at the first descent.
    descent_guard: Option<StdDescentGuard>,
}

impl<L: Lang> ParserSession<L> {
    /// Creates an empty session for one parse.
    ///
    /// A session holds no configuration — the recovery policy and every other
    /// parse-time decision belong to the language's [`ParseDriver`] — so there is
    /// nothing to pass here.
    pub fn new() -> ParserSession<L> {
        ParserSession {
            builder: NodeTreeBuilder::new(),
            diagnostics: Diagnostics::new(),
            ext: Default::default(),
            state_memo: StateMemo::new(),
            group_interior_memo: GroupInteriorMemo::new(),
            frames: Vec::new(),
            state_stack: ParsingStateStack::new(),
            arguments_owners: Vec::new(),
            descent_guard: None,
        }
    }

    /// Installs the guard that caps how deeply this parse may nest.
    ///
    /// [`ParseSetup::parse`] does this for you. Call it yourself when driving
    /// construct parsers over a [`ParseContext`](crate::core::constructs::ParseContext) you
    /// built: create the guard with [`DescentGuard::init`] on the thread that will
    /// parse, and install it before parsing starts.
    ///
    /// Without an installed guard, the first descent creates one from the default
    /// configuration. That still caps the nesting, but a stack-measuring guard then
    /// takes its reference measurement at that first descent instead of at the true
    /// start of the parse.
    pub fn install_descent_guard(&mut self, guard: StdDescentGuard) {
        self.descent_guard = Some(guard);
    }

    /// Ask the parse's guard whether one more descent may start —
    /// [`parse_construct`](crate::core::constructs::ParseContext::parse_construct)'s
    /// pre-descent hook, creating the default-configured guard lazily when none
    /// was installed.
    pub(crate) fn enter_descent(
        &mut self,
    ) -> Result<Option<DescentWarning>, DescentRefusal> {
        self.descent_guard
            .get_or_insert_with(|| StdDescentGuard::init(&Default::default()))
            .try_enter()
    }

    /// The matching end of a granted [`enter_descent`](ParserSession::enter_descent):
    /// the sub-parse returned and the parse is one level shallower again.
    pub(crate) fn exit_descent(&mut self) {
        if let Some(guard) = &mut self.descent_guard {
            guard.exit();
        }
    }

    /// Push onto the live enclosing-state stack — called only by
    /// [`ParseContext::with_parsing_state`](crate::core::constructs::ParseContext::with_parsing_state)
    /// (and the event-lowering lend in
    /// [`derive_state`](crate::core::constructs::ParseContext::derive_state)), whose
    /// closure scoping guarantees the matching pop.
    pub(crate) fn push_state(&mut self, state: Arc<ParsingState<L>>) {
        self.state_stack.push(state);
    }

    /// Pop the innermost enclosing-state entry (`with_parsing_state`'s epilogue).
    pub(crate) fn pop_state(&mut self) {
        let popped = self.state_stack.pop();
        debug_assert!(popped.is_some(), "with_parsing_state pops exactly what it pushed");
    }

    /// The live enclosing-state stack (innermost-first; see [`ParsingStateStack`]).
    pub(crate) fn state_stack(&self) -> &ParsingStateStack<L> {
        &self.state_stack
    }

    /// Push the callable spec whose arguments are about to be parsed — called only by
    /// [`ParseContext::with_arguments_owner`](crate::core::constructs::ParseContext::with_arguments_owner),
    /// whose closure scoping guarantees the matching pop.
    pub(crate) fn push_arguments_owner(&mut self, owner: Arc<dyn CallableSpec<L>>) {
        self.arguments_owners.push(owner);
    }

    /// Pop the innermost arguments owner (`with_arguments_owner`'s epilogue).
    pub(crate) fn pop_arguments_owner(&mut self) {
        let popped = self.arguments_owners.pop();
        debug_assert!(popped.is_some(), "with_arguments_owner pops exactly what it pushed");
    }

    /// The innermost arguments owner, if any argument is being parsed.
    pub(crate) fn arguments_owner(&self) -> Option<&Arc<dyn CallableSpec<L>>> {
        self.arguments_owners.last()
    }

    /// Push a live traceback frame — called only by
    /// [`ParseContext::with_frame`](crate::core::constructs::ParseContext::with_frame), whose
    /// closure scoping guarantees the matching [`pop_frame`](ParserSession::pop_frame).
    pub(crate) fn push_frame(&mut self, frame: Frame<L>) {
        self.frames.push(frame);
    }

    /// Pop the innermost live traceback frame (`with_frame`'s epilogue).
    pub(crate) fn pop_frame(&mut self) {
        let popped = self.frames.pop();
        debug_assert!(popped.is_some(), "with_frame pops exactly what it pushed");
    }

    /// Copies the constructs currently open into [`TraceFrame`]s, innermost first.
    ///
    /// The frame titles are rendered here, which is why the copy is made only when a
    /// condition is being recorded. Call it when building a [`ParseError`] of your
    /// own, to attach the parse traceback with
    /// [`ParseError::with_frames`](crate::error::ParseError::with_frames).
    ///
    /// The live stack itself changes only through
    /// [`ParseContext::with_frame`](crate::core::constructs::ParseContext::with_frame).
    pub fn snapshot_frames(&self) -> Vec<TraceFrame<L::SourceOrigin>> {
        self.frames.iter().rev().map(Frame::render).collect()
    }

    /// Derives a new parsing state from `base` and `delta`, reporting the transition
    /// to the driver.
    ///
    /// This is how states are derived *during* a parse. The result is exactly what
    /// [`ParsingState::derived`] would produce — the session layer may deduplicate the
    /// work and report the transition, never change its outcome — but going through
    /// the session is what lets [`ParseDriver::observe_transition`] see every
    /// transition, with the session's [`ext`](ParserSession::ext) to accumulate into.
    /// Code outside a parse (initial states, tests, tree transformations) calls
    /// `derived()` directly.
    ///
    /// Construct parsers normally call [`ParseContext::derive_state`] rather than this
    /// method: it supplies the driver and, first, turns context-dependent events into
    /// ordinary patches. This method performs no such event lowering.
    ///
    /// [`ParseContext::derive_state`]: crate::core::constructs::ParseContext::derive_state
    ///
    /// # Memoization
    ///
    /// A delta carrying only token-rule overrides and/or a mode override — no
    /// extension replacement, no events, no scope operations — is memoized for the
    /// rest of the session. The key is the base state's `Arc` identity plus the
    /// overrides, with rule payloads taken by `Arc` identity and the per-block gates
    /// and the mode by value.
    ///
    /// Identity keying is exact here, because `derived()` is a pure function of the
    /// base data, the delta, and the events ([`Lang::finalize_transition`]'s purity
    /// contract). It can only miss — on `Arc`s that are value-equal but distinct —
    /// never hit falsely; the mode key, being a `Copy + Eq` value, cannot even miss.
    /// Deltas carrying an extension, events, or scope operations always derive afresh:
    /// those payloads have no identity to key on.
    ///
    /// [`ParseDriver::observe_transition`] runs on **every** call, memoized ones
    /// included. [`Lang::finalize_transition`] runs once per distinct derivation.
    ///
    /// # Errors
    ///
    /// [`Derive`](SessionDeriveError::Derive) means the derivation itself failed —
    /// scope operations can fail, so this method is fallible exactly as
    /// [`ParsingState::derived`] beneath it is. A delta of overrides alone cannot fail
    /// this way, which is also why the memo never needs to cache a failure.
    ///
    /// [`Observe`](SessionDeriveError::Observe) means
    /// [`observe_transition`](ParseDriver::observe_transition) asked for the parse to
    /// end.
    ///
    /// On either error no transition is committed and nothing is memoized. On the
    /// `Derive` arm [`observe_transition`](ParseDriver::observe_transition) has **not**
    /// run, so a caller that tolerates the failure and continues under
    /// [`DeriveError::recovered`](crate::core::DeriveError) is responsible for
    /// reporting that transition itself — which the
    /// [`ParseContext`](crate::core::constructs::ParseContext) convenience method does on
    /// its recovery path.
    #[allow(clippy::result_large_err)] // large `Err` by design — see `DeriveError`
    pub fn derived_state(
        &mut self,
        driver: &L::Driver,
        base: &Arc<ParsingState<L>>,
        delta: &ParsingStateDelta<L>,
    ) -> Result<Arc<ParsingState<L>>, SessionDeriveError<L>> {
        // The scope-op list is read through its store projection: absent scopes
        // (`None`) hold no ops, so such a delta is memoizable like any other
        // overrides-only delta.
        let memoizable = delta.ext.is_none()
            && delta.events.is_empty()
            && <L::Features as LangFeatures>::Scopes::store_get(&delta.scope_ops)
                .is_none_or(|ops| ops.is_empty());
        if memoizable {
            if let Some(hit) = self.state_memo.get(&StateMemoProbe {
                base,
                mode: delta.mode,
                rules: &delta.rules,
            }) {
                let new = Arc::clone(hit);
                driver
                    .observe_transition(&mut self.ext, &mut self.diagnostics, base, &new, delta)
                    .map_err(SessionDeriveError::Observe)?;
                return Ok(new);
            }
        }
        let new =
            Arc::new(base.derived(delta).map_err(SessionDeriveError::Derive)?);
        driver
            .observe_transition(&mut self.ext, &mut self.diagnostics, base, &new, delta)
            .map_err(SessionDeriveError::Observe)?;
        // The memo insert runs last, after the observation: on any Err nothing is
        // committed — no memo entry, no observed transition to a state nobody got.
        if memoizable {
            self.state_memo.insert(
                StateMemoKey {
                    base: Arc::clone(base),
                    mode: delta.mode,
                    rules: delta.rules.clone(),
                },
                Arc::clone(&new),
            );
        }
        Ok(new)
    }

    /// Derives the state a group's interior is parsed under, when the group entered
    /// matched `rule`.
    ///
    /// That state is always `base` with `expecting_group_close` set to `rule` — the
    /// invariant that keeps the group's close delimiter recognizable — merged with
    /// whatever [`group_interior_delta`](ParseDriver::group_interior_delta) returns,
    /// which is how a group class changes the conditions its content is parsed under
    /// (a math group setting the parsing mode).
    ///
    /// The invariant wins over the hook: whatever the driver's delta says, the
    /// interior's `expecting_group_close` is the rule that was entered.
    ///
    /// # Memoization
    ///
    /// Sibling groups under one state repeat the identical derivation, which is the
    /// largest state-copying cost in deeply nested documents, so the result is
    /// memoized per `(base, rule)` (both by `Arc` identity). This memo is separate
    /// from the one [`derived_state`](ParserSession::derived_state) uses: sharing one
    /// map would let a hand-built expecting-close delta and a driver-augmented descent
    /// collide under the same key while deriving different states.
    ///
    /// The driver hook therefore runs on a memo **miss** only, which is sound because
    /// it is contractually a pure function of `(base, rule)`. A memoized hit reuses
    /// its previous answer, and the entry stores the *merged* delta so that
    /// [`observe_transition`](ParseDriver::observe_transition) — which runs on every
    /// call, hits included — always sees the true delta. Since the key is
    /// `(base, rule)` rather than the shape of the delta, the descent stays
    /// deduplicated even when the driver's delta carries events or an extension.
    ///
    /// # Errors
    ///
    /// [`Derive`](SessionDeriveError::Derive) means the derivation failed: a driver's
    /// descent delta may carry scope operations, and those can fail.
    /// [`Observe`](SessionDeriveError::Observe) means
    /// [`observe_transition`](ParseDriver::observe_transition) asked for the parse to
    /// end.
    ///
    /// On either error nothing is memoized, and on the `Derive` arm no transition was
    /// reported — as in [`derived_state`](ParserSession::derived_state). The
    /// derivation error's [`recovered`](crate::core::DeriveError::recovered) state
    /// still has the interior invariant applied, because the forced
    /// `expecting_group_close` is an override rather than an operation, so a caller
    /// that tolerates the failure can safely parse the interior under it.
    ///
    /// Failures are deliberately not cached: every failing descent reports again,
    /// rather than a misbehaving driver being diagnosed once and then silently
    /// tolerated.
    #[allow(clippy::result_large_err)] // large `Err` by design — see `DeriveError`
    pub fn group_interior_state(
        &mut self,
        driver: &L::Driver,
        base: &Arc<ParsingState<L>>,
        rule: &Arc<GroupRule<L>>,
    ) -> Result<Arc<ParsingState<L>>, SessionDeriveError<L>> {
        if let Some(entry) = self.group_interior_memo.get(&GroupInteriorProbe { base, rule })
        {
            let new = Arc::clone(&entry.state);
            let delta = Arc::clone(&entry.delta);
            driver
                .observe_transition(&mut self.ext, &mut self.diagnostics, base, &new, &delta)
                .map_err(SessionDeriveError::Observe)?;
            return Ok(new);
        }
        let mut delta = driver.group_interior_delta(base, rule).unwrap_or_default();
        // The descent invariant, forced last: the interior always expects exactly the
        // entered rule's close — a driver delta cannot displace it. The write goes
        // through the store projection (this method is total engine machinery under
        // an unbounded `L`); it is reachable only through the guarded GroupOpen
        // dispatch, so for a groups-present language the projection is always `Some`
        // and the behavior is unchanged.
        if let Some(groups) =
            <L::Features as LangFeatures>::Groups::store_get_mut(&mut delta.rules.groups)
        {
            groups.expecting_close = Some(Some(Arc::clone(rule)));
        }
        let delta = Arc::new(delta);
        let new =
            Arc::new(base.derived(&delta).map_err(SessionDeriveError::Derive)?);
        driver
            .observe_transition(&mut self.ext, &mut self.diagnostics, base, &new, &delta)
            .map_err(SessionDeriveError::Observe)?;
        // The memo insert runs last, after the observation (see `derived_state`).
        self.group_interior_memo.insert(
            GroupInteriorKey { base: Arc::clone(base), rule: Arc::clone(rule) },
            GroupInteriorEntry { state: Arc::clone(&new), delta: Arc::clone(&delta) },
        );
        Ok(new)
    }

    /// Records a detected problem, or turns it into the error that ends the parse.
    ///
    /// `recovery` is the policy for **this** condition: the driver's blanket answer,
    /// or a per-condition decision by a custom driver policy. Under
    /// [`Recovery::Tolerant`] the condition is recorded as an error-severity
    /// [`Diagnostic`] at `span` and `Ok(())` is returned, so the caller continues with
    /// the local recovery documented for that condition. Under [`Recovery::Strict`]
    /// the condition is returned as a [`ParseError`] to propagate, and nothing
    /// continues past it. Either way it receives a snapshot of the frames currently
    /// open — the parse traceback.
    ///
    /// Construct parsers call
    /// [`ParseContext::recover`](crate::core::constructs::ParseContext::recover) instead.
    /// That entry point boxes the condition and passes it to [`ParseDriver::recover`],
    /// which applies [`refine_diagnostic`](ParseDriver::refine_diagnostic) — needing
    /// the context's state — and its recovery policy before reaching this method.
    ///
    /// # Errors
    ///
    /// Returns the condition as a [`ParseError`] exactly when `recovery` is
    /// [`Recovery::Strict`].
    pub fn recover(
        &mut self,
        recovery: Recovery,
        data: Box<dyn DiagnosticData>,
        span: SourceSpan<L::SourceOrigin>,
    ) -> Result<(), ParseError<L::SourceOrigin>> {
        let frames = self.snapshot_frames();
        match recovery {
            Recovery::Tolerant => {
                self.diagnostics
                    .push(Diagnostic::from_parts(Severity::Error, data, span, frames));
                Ok(())
            }
            Recovery::Strict => Err(ParseError::from_parts(data, span, frames)),
        }
    }

    /// Freezes the session into a [`ParseResult`], with `root` as the tree's root
    /// node.
    ///
    /// Everything reachable from `root` is flattened into the final [`NodeTree`],
    /// resolving the staged argument and slot regions on the way. The diagnostics
    /// come along — a tolerant parse succeeds with a non-empty set — as does the
    /// session extension ([`ext`](ParserSession::ext)), holding whatever
    /// [`ParseDriver::observe_transition`] accumulated.
    ///
    /// # Errors
    ///
    /// Returns [`NodeBuildError`] when the staging contract was violated. That is an
    /// implementation bug in an extension, not a problem with the document.
    pub fn finish(self, root: BuildId) -> Result<ParseResult<L>, NodeBuildError> {
        Ok(ParseResult {
            tree: self.builder.finish(root)?,
            diagnostics: self.diagnostics,
            session_ext: self.ext,
        })
    }
}

impl<L: Lang> Default for ParserSession<L> {
    fn default() -> Self {
        ParserSession::new()
    }
}

impl<L: Lang> fmt::Debug for ParserSession<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParserSession")
            .field("builder", &self.builder)
            .field("diagnostics", &self.diagnostics)
            .field("ext", &self.ext)
            .field("state_memo", &self.state_memo.len())
            .field("group_interior_memo", &self.group_interior_memo.len())
            .field("frames", &self.frames.len())
            .field("state_stack", &self.state_stack.len())
            .field("arguments_owners", &self.arguments_owners.len())
            .field("descent_guard_installed", &self.descent_guard.is_some())
            .finish()
    }
}

/// What a completed parse produced: the finished node tree, the diagnostics, and
/// whatever the language accumulated along the way.
///
/// Returned by [`Language::parse`] and [`ParseSetup::parse`]. It owns everything it
/// holds and borrows nothing from the [`Language`] that produced it, so a result
/// outlives its language. A parse that aborted returns a
/// [`ParseError`](crate::error::ParseError) instead, and no `ParseResult` at all.
///
/// The fields are public: read [`tree`](ParseResult::tree) for the document,
/// [`diagnostics`](ParseResult::diagnostics) for what was reported, and take either
/// of them by value when only one is needed.
pub struct ParseResult<L: Lang> {
    /// The parsed document, as an immutable node tree.
    pub tree: NodeTree<L>,
    /// Everything reported during the parse.
    ///
    /// A tolerant parse succeeds with a non-empty set of diagnostics, so check
    /// [`has_errors`](crate::error::Diagnostics::has_errors) before treating the tree
    /// as clean.
    pub diagnostics: Diagnostics<L::SourceOrigin>,
    /// The language's own per-parse data at the end of the parse
    /// ([`Lang::SessionExt`]), or `()` for a language that declares none.
    ///
    /// [`ParseDriver::observe_transition`] accumulates into this value while the parse
    /// runs — how many times the parse entered math mode, for instance — and this
    /// field is where the accumulated value comes out. Anything that hook chose to
    /// *report* rather than accumulate is in
    /// [`diagnostics`](ParseResult::diagnostics) instead.
    ///
    /// Only a completed parse yields this value; a parse that aborted drops it with
    /// its session.
    pub session_ext: L::SessionExt,
}

impl<L: Lang> fmt::Debug for ParseResult<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParseResult")
            .field("tree", &self.tree)
            .field("diagnostics", &self.diagnostics)
            .field("session_ext", &self.session_ext)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constructs::{ConstructParser, ConstructParserResult, ParseContext};
    use crate::scopes::ScopeStack;
    use crate::node::NodeKind;
    use crate::source::{Source, Span};
    use crate::state::{
        CommentOverrides, GroupOverrides, Lang, ParsingState, ParsingStateDelta, TrivialLang,
        StateData, TokenRulesOverrides,
    };
    use crate::token::{
        CommandRules, CommentRules, ForbiddenCharsRules, GroupRule, GroupRules,
        CommandRule, ParagraphRules, SpecialsRules, StdToken, StdTokenReader, TokenKind,
        TokenListReader, TokenReader, TokenRules, WhitespaceRules,
    };
    use alloc::string::String;
    use alloc::sync::Arc;
    use alloc::vec;
    use alloc::vec::Vec;

    #[derive(Debug, Clone, Copy)]
    struct PlainLang;
    impl TrivialLang for PlainLang {}

    /// A third-party-style condition — the extension surface demonstration: a
    /// plain data struct, a `Display` for the wording, and a `DiagnosticInfo` impl,
    /// structurally identical to the library's own conditions.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestUnresolvable {
        name: String,
    }

    impl fmt::Display for TestUnresolvable {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "unresolvable command ‘{}’", self.name)
        }
    }

    impl crate::error::DiagnosticInfo for TestUnresolvable {
        const IDENTIFIER: &'static str = "test.engine.unresolvable-command";
    }

    // `Features = AllLangFeatures` (all test languages here declare it): the plain
    // block literals below only typecheck once the per-feature stores normalize to
    // the blocks themselves.
    fn min_rules<L: Lang<GroupTypeId = u32, Features = crate::state::AllLangFeatures>>(
    ) -> TokenRules<L> {
        TokenRules {
            whitespace: WhitespaceRules { enabled: true, chars: " \t\n".into() },
            paragraphs: ParagraphRules { enabled: true },
            groups: GroupRules {
                enabled: true,
                rules: Vec::new(),
                temporary: Vec::new(),
                expecting_close: None,
            },
            commands: CommandRules {
                enabled: true,
                rules: Vec::new(),
            },
            comments: CommentRules {
                enabled: true,
                rules: Vec::new(),
            },
            specials: SpecialsRules { enabled: true },
            forbidden_chars: ForbiddenCharsRules { chars: "".into() },
        }
    }

    fn state<
        L: Lang<GroupTypeId = u32, StateExt = (), Features = crate::state::AllLangFeatures>,
    >() -> Arc<ParsingState<L>> {
        Arc::new(ParsingState::new(StateData {
            rules: min_rules(),
            scopes: ScopeStack::new(),
            mode: Default::default(),
            ext: (),
        }))
    }

    fn span(source: &Arc<Source>, range: core::ops::Range<usize>) -> crate::source::SourceSpan {
        crate::source::SourceSpan::new(source, range)
    }

    #[test]
    fn recover_is_tolerant_or_strict() {
        use crate::error::DiagnosticInfo;

        let source: Arc<Source> = Arc::new(Source::new("abc"));

        let mut session: ParserSession<PlainLang> = ParserSession::new();
        let condition = TestUnresolvable { name: "foo".into() };
        assert!(session
            .recover(
                Recovery::Tolerant,
                alloc::boxed::Box::new(condition.clone()),
                span(&source, 0..3),
            )
            .is_ok());
        assert_eq!(session.diagnostics.len(), 1);
        assert!(session.diagnostics.has_errors());
        let diagnostic = session.diagnostics.iter().next().unwrap();
        // The message is rendered from the payload's Display, on demand.
        assert_eq!(diagnostic.message(), "unresolvable command ‘foo’");
        assert_eq!(diagnostic.identifier(), TestUnresolvable::IDENTIFIER);

        let mut session: ParserSession<PlainLang> = ParserSession::new();
        let err = session
            .recover(
                Recovery::Strict,
                alloc::boxed::Box::new(condition.clone()),
                span(&source, 0..3),
            )
            .unwrap_err();
        // No PartialEq on the carriers ([§dd-dr:errors]): compare identifier and downcast fields.
        assert_eq!(err.identifier(), TestUnresolvable::IDENTIFIER);
        assert_eq!(err.data().downcast_ref::<TestUnresolvable>(), Some(&condition));
        assert_eq!(err.span().start(), 0);
        assert!(session.diagnostics.is_empty()); // strict mode records nothing
        // Display renders the condition's message; render() adds position info.
        assert_eq!(alloc::format!("{}", err), "unresolvable command ‘foo’");
        let rendered = err.render();
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 2, "{rendered}");
        assert!(lines[0].ends_with(&err.to_string()), "{rendered}");
        assert!(lines[1].ends_with(&crate::error::format_position(err.span())), "{rendered}");
    }

    #[test]
    fn parse_error_is_a_core_error() {
        fn assert_error<E: core::error::Error>() {}
        assert_error::<ParseError>();
    }

    /// A toy construct parser: reads one `Char` token via the context, stages a
    /// `Chars` node, returns no delta. Exercises the whole path — `ParseContext` over
    /// a `TokenListReader`, staging through the session's builder, `finish` into a
    /// `ParseResult`.
    struct OneCharParser;

    impl ConstructParser<PlainLang> for OneCharParser {
        type Output = crate::node::BuildId;

        fn parse(
            &mut self,
            cx: &mut ParseContext<'_, '_, PlainLang>,
        ) -> ConstructParserResult<
            PlainLang,
            (Self::Output, Option<Box<ParsingStateDelta<PlainLang>>>),
        > {
            let token = cx.tokens.next(&cx.state).expect("test token stream is error-free");
            let TokenKind::Char(_) = cx.tokens.token_kind(&token) else {
                panic!("test feeds a Char token")
            };
            let span = cx.tokens.source_span_of(&token);
            let id = cx.stage_node(
                NodeKind::chars(span.span()),
                span,
                cx.state.clone(),
                vec![],
            ).unwrap();
            Ok((id, None))
        }
    }

    #[test]
    fn construct_parser_plumbing_end_to_end() {
        let source: Arc<Source> = Arc::new(Source::new("q"));
        let st = state();
        let tokens: Vec<StdToken<PlainLang>> =
            vec![StdToken::char('q', Span::new(0, 1), Span::empty(0))];
        let mut reader = TokenListReader::new(&source, tokens);
        let mut session = ParserSession::new();
        let driver = StdParseDriver::new(Recovery::Tolerant, ());

        let mut cx =
            ParseContext::new(&mut reader, st.clone(), &mut session, &driver);
        let mut parser = OneCharParser;
        let (id, delta) = parser.parse(&mut cx).unwrap();
        assert!(delta.is_none());
        assert_eq!(cx.here().start(), 1);

        let result = session.finish(id).unwrap();
        assert!(result.diagnostics.is_empty());
        assert_eq!(result.tree.root().chars(), Some("q"));
    }

    #[test]
    fn context_recover_forwards_to_the_session() {
        let source: Arc<Source> = Arc::new(Source::new("x"));
        let st = state();
        let mut reader: TokenListReader<'_, PlainLang> = TokenListReader::new(&source, vec![]);
        let mut session = ParserSession::new();
        let driver = StdParseDriver::new(Recovery::Tolerant, ());
        let mut cx = ParseContext::new(&mut reader, st, &mut session, &driver);

        let condition = TestUnresolvable { name: "boom".into() };
        assert!(cx.recover(condition, span(&source, 0..1)).is_ok());
        assert_eq!(session.diagnostics.len(), 1);
    }

    // --- the live frame stack ([§dd-dr:errors]) ----------------------------------------------------

    #[test]
    fn with_frame_pushes_pops_and_snapshots_into_diagnostics() {
        let source: Arc<Source> = Arc::new(Source::new("xy"));
        let st = state();
        let mut reader: TokenListReader<'_, PlainLang> = TokenListReader::new(&source, vec![]);
        let mut session = ParserSession::new();
        let driver = StdParseDriver::new(Recovery::Tolerant, ());
        let mut cx =
            ParseContext::new(&mut reader, st, &mut session, &driver);

        let frame =
            Frame { title: FrameTitle::Static("test frame"), span: span(&source, 0..1) };
        let inner_depth = cx.with_frame(frame, |cx| {
            // A condition recorded inside the frame carries it in its snapshot.
            cx.recover(TestUnresolvable { name: "x".into() }, span(&source, 1..2))
                .unwrap();
            cx.session.frames.len()
        });
        assert_eq!(inner_depth, 1);
        assert!(session.frames.is_empty(), "with_frame pops after the closure returns");

        let diagnostic = session.diagnostics.iter().next().unwrap();
        assert_eq!(diagnostic.frames().len(), 1);
        assert_eq!(diagnostic.frames()[0].title(), "test frame");
        assert_eq!(diagnostic.frames()[0].span().range(), 0..1);
    }

    #[test]
    fn with_frame_pops_on_the_err_path_and_strict_errors_carry_frames() {
        let source: Arc<Source> = Arc::new(Source::new("xy"));
        let st = state();
        let mut reader: TokenListReader<'_, PlainLang> = TokenListReader::new(&source, vec![]);
        let mut session = ParserSession::new();
        let driver = StdParseDriver::new(Recovery::Strict, ());
        let mut cx =
            ParseContext::new(&mut reader, st, &mut session, &driver);

        // The closure body aborts (strict recover); with_frame still pops — the pop
        // after the closure returns covers the Err path by construction.
        let outer =
            Frame { title: FrameTitle::Static("outer frame"), span: span(&source, 0..1) };
        let inner =
            Frame { title: FrameTitle::Static("inner frame"), span: span(&source, 1..2) };
        let result: Result<(), ParseError> = cx.with_frame(outer, |cx| {
            cx.with_frame(inner, |cx| {
                cx.recover(TestUnresolvable { name: "x".into() }, span(&source, 1..2))
            })
        });
        let err = result.unwrap_err();
        assert!(session.frames.is_empty(), "both frames popped on the Err path");

        // The strict ParseError snapshotted the stack, innermost first.
        let titles: Vec<&str> = err.frames().iter().map(|f| f.title()).collect();
        assert_eq!(titles, ["inner frame", "outer frame"]);
        // The rendering carries the traceback after the headline and position lines:
        // a heading line, then one line per frame, innermost first.
        let rendered = err.render();
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 5, "{rendered}");
        assert!(lines[3].ends_with("inner frame"), "{rendered}");
        assert!(lines[4].ends_with("outer frame"), "{rendered}");
    }

    #[test]
    fn snapshot_renders_quoted_and_callable_frame_titles() {
        use crate::spec::{FrameRole, StdCallableSpec};

        let source: Arc<Source> = Arc::new(Source::new(r"{\frac ab}"));
        let mut session: ParserSession<PlainLang> = ParserSession::new();
        let spec: Arc<dyn crate::spec::CallableSpec<PlainLang>> =
            Arc::new(StdCallableSpec::default());

        session.push_frame(Frame {
            title: FrameTitle::Quoted { label: "group", name: span(&source, 0..1) },
            span: span(&source, 0..1),
        });
        session.push_frame(Frame {
            title: FrameTitle::Callable {
                spec: Arc::clone(&spec),
                role: FrameRole::Invocation,
                name: span(&source, 1..6),
            },
            span: span(&source, 1..6),
        });
        session.push_frame(Frame {
            title: FrameTitle::Callable {
                spec,
                role: FrameRole::Argument { index: 1 },
                name: span(&source, 1..6),
            },
            span: span(&source, 8..8),
        });

        // Innermost first; titles rendered only here (the cold path), through the
        // spec's defaulted stack_frame_title hook for callables.
        let frames = session.snapshot_frames();
        let titles: Vec<&str> = frames.iter().map(|f| f.title()).collect();
        let spans: Vec<_> = frames.iter().map(|f| f.span().range()).collect();
        assert_eq!(spans, [8..8, 1..6, 0..1]);
        let default_spec = StdCallableSpec::default();
        assert_eq!(
            titles[..2],
            [
                crate::spec::CallableSpec::<PlainLang>::stack_frame_title(
                    &default_spec,
                    FrameRole::Argument { index: 1 },
                    "\\frac"
                ),
                crate::spec::CallableSpec::<PlainLang>::stack_frame_title(
                    &default_spec,
                    FrameRole::Invocation,
                    "\\frac"
                ),
            ]
        );
        // The quoted title shows the frame's label and the quoted source slice.
        assert!(titles[2].starts_with("group"), "{titles:?}");
        assert!(titles[2].contains('{'), "{titles:?}");
    }

    // --- the default driver's hook defaults ---------------------------------------------

    /// The command token of `source`, and the reader that produced it — what a
    /// resolver hook receives, since it reads the token through that reader. The scan
    /// runs under rules recognizing `\name` commands; resolution then consults
    /// whatever state the test built.
    fn command_token<'s>(
        source: &'s Arc<Source>,
    ) -> (StdToken<PlainLang>, StdTokenReader<'s>) {
        let mut rules: TokenRules<PlainLang> = min_rules();
        rules.commands.rules = vec![Arc::new(CommandRule {
            escape_char: '\\',
            name_chars: "abcdefghijklmnopqrstuvwxyz".into(),
        })];
        let scan_state = Arc::new(ParsingState::new(StateData {
            rules,
            scopes: ScopeStack::new(),
            mode: (),
            ext: (),
        }));
        let mut reader = StdTokenReader::new(source);
        let token = TokenReader::<'_, PlainLang>::next(&mut reader, &scan_state).unwrap();
        (token, reader)
    }

    #[test]
    fn default_resolve_command_reports_unimplemented_resolution() {
        let st = state();
        let source: Arc<Source> = Arc::new(Source::new(r"\foo"));
        let (token, reader) = command_token(&source);
        let driver: StdParseDriver = StdParseDriver::new(Recovery::Strict, ());
        let resolved: CommandResolution<PlainLang> =
            driver.resolve_command(&st, &token, &reader).unwrap();
        match resolved {
            CommandResolution::Unresolved { detail } => {
                assert!(detail.is_some(), "the default explains the miss");
            }
            CommandResolution::Resolved(_) => panic!("the default must not resolve"),
            CommandResolution::Failed { .. } => {
                panic!("the default must not fail operationally")
            }
        }
    }

    #[test]
    fn scopes_command_resolver_resolves_through_the_scope_stack() {
        use crate::scopes::Package;
        use crate::spec::StdCallableSpec;

        // A state whose scope stack defines `foo` under callable type 0.
        let mut package: Package<PlainLang> = Package::new("defs");
        package.insert(0u32, "foo", StdCallableSpec::default());
        let st = ParsingState::<PlainLang>::lang_initial_with_packages([package])
            .expect("seed state");

        let source: Arc<Source> = Arc::new(Source::new(r"\foo"));
        let (token, reader) = command_token(&source);
        // Through the strategy value carried by StdParseDriver…
        let driver: StdParseDriver<ScopesCommandResolver<PlainLang>> = StdParseDriver::new(
            Recovery::Strict,
            ScopesCommandResolver::<PlainLang> { command_type: 0u32 },
        );
        assert!(matches!(
            driver.resolve_command(&st, &token, &reader).unwrap(),
            CommandResolution::Resolved(_)
        ));
        // …and a clean miss carries the searched-providers detail.
        let other: Arc<Source> = Arc::new(Source::new(r"\bar"));
        let (miss, miss_reader) = command_token(&other);
        match driver.resolve_command(&st, &miss, &miss_reader).unwrap() {
            CommandResolution::Unresolved { detail } => {
                assert!(detail.unwrap().contains("defs"));
            }
            other => panic!("expected a clean miss, got {:?}", other),
        }
    }

    #[test]
    fn std_driver_source_resolver_defaults_none_and_is_configurable() {
        use crate::source::{MapResolver, SourceResolver};

        let bare: StdParseDriver = StdParseDriver::new(Recovery::Strict, ());
        assert!(ParseDriver::<PlainLang>::source_resolver(&bare).is_none());

        // By value: the builder shares internally.
        let by_value: StdParseDriver =
            StdParseDriver::new(Recovery::Strict, ()).with_source_resolver(MapResolver::new());
        assert!(ParseDriver::<PlainLang>::source_resolver(&by_value).is_some());

        // Pre-shared Arcs pass through without double-wrap (pointer identity holds).
        let premade: Arc<dyn SourceResolver> = Arc::new(MapResolver::new());
        let witness = Arc::clone(&premade);
        let shared: StdParseDriver =
            StdParseDriver::new(Recovery::Strict, ()).with_source_resolver(premade);
        assert!(Arc::ptr_eq(shared.source_resolver.as_ref().unwrap(), &witness));
    }

    #[test]
    fn default_paragraph_break_node_is_spanned_whitespace_chars() {
        let st = state();
        let source: Arc<crate::source::Source> =
            Arc::new(crate::source::Source::new("x  \n\nz"));
        let break_span = crate::source::SourceSpan::new(&source, 3..5);
        let driver: StdParseDriver = StdParseDriver::new(Recovery::Strict, ());
        let kind: NodeKind<PlainLang> =
            driver.make_paragraph_break_node(&st, &break_span);
        match kind {
            NodeKind::Chars { content, .. } => {
                // Span-backed over the full break span (newlines included), per the
                // whitespace-as-chars invariant ([§dd-dr:nodes]).
                assert!(!content.is_owned());
                assert_eq!(content.resolve(&source), "\n\n");
            }
            other => panic!("expected a Chars kind, got {:?}", other),
        }
    }

    // --- the session-mediated derivation seam (6.3, DESIGN_RATIONALE.md [§dd-dr:parsers-engine]) ----------

    #[derive(Debug, Default)]
    struct Observed {
        transitions: usize,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    enum TestMode {
        #[default]
        Text,
        Math,
    }

    #[derive(Debug, Clone, Copy)]
    struct ObserverLang;
    impl Lang for ObserverLang {
        type Features = crate::state::AllLangFeatures;
        type GroupTypeId = u32;
        type CallableTypeId = u32;
        type ModeId = TestMode;
        type StateExt = ();
        type Event = ();
        type SessionExt = Observed;
        type SourceOrigin = Option<String>;
        type Tokenization = crate::token::StdTokenization;
        type NodeExts = ();
        type InvocationSyntax = ();
        type Driver = ObserverDriver;
        fn make_node_ext(
            _kind: &crate::node::NodeKind<Self>,
            _span: &crate::source::SourceSpan<Self::SourceOrigin>,
            _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
            _children: crate::node::StagedChildren<'_, Self>,
        ) -> Result<(), crate::node::NodeBuildError> {
            Ok(())
        }
    }

    /// ObserverLang's driver: counts every transition observation (the hook is on the driver, not on `Lang`).
    #[derive(Debug, Clone, Copy, Default)]
    struct ObserverDriver;
    impl ParseDriver<ObserverLang> for ObserverDriver {
        fn observe_transition(
            &self,
            ext: &mut Observed,
            _diagnostics: &mut Diagnostics,
            _prev: &ParsingState<ObserverLang>,
            _new: &ParsingState<ObserverLang>,
            _delta: &ParsingStateDelta<ObserverLang>,
        ) -> Result<(), ParseError> {
            ext.transitions += 1;
            Ok(())
        }
    }

    #[test]
    fn derived_state_is_data_equivalent_observed_and_memoizes_rules_only_deltas() {
        let base: Arc<ParsingState<ObserverLang>> = state();
        let delta = ParsingStateDelta::new().rules(TokenRulesOverrides {
            comments: CommentOverrides::disable(),
            ..TokenRulesOverrides::default()
        });
        let mut session: ParserSession<ObserverLang> = ParserSession::new();

        let via_session = session.derived_state(&ObserverDriver, &base, &delta).unwrap();
        // Data-equivalent to the pure transition…
        assert_eq!(via_session.rules(), base.derived(&delta).unwrap().rules());
        // …with the transition event observed.
        assert_eq!(session.ext.transitions, 1);

        // Rules-only deltas are memoized: the identical derivation returns the shared
        // state, and the transition is still observed (hits included).
        let again = session.derived_state(&ObserverDriver, &base, &delta).unwrap();
        assert!(Arc::ptr_eq(&via_session, &again));
        assert_eq!(session.ext.transitions, 2);

        // A different base misses (keys carry the base's identity).
        let other_base = Arc::new(base.derived(&ParsingStateDelta::new()).unwrap());
        let elsewhere = session.derived_state(&ObserverDriver, &other_base, &delta).unwrap();
        assert!(!Arc::ptr_eq(&via_session, &elsewhere));
    }

    #[test]
    fn marker_scan_state_delta_memoizes_across_fresh_delta_values() {
        // The marker parsers build the delta anew on every argument parse. It carries
        // feature gates only, which the memo keys by value, so a fresh value hits.
        let base: Arc<ParsingState<ObserverLang>> = state();
        let mut session: ParserSession<ObserverLang> = ParserSession::new();
        let delta = crate::constructs::marker_scan_state_delta::<ObserverLang>;
        let first = session.derived_state(&ObserverDriver, &base, &delta()).unwrap();
        let again = session.derived_state(&ObserverDriver, &base, &delta()).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
    }

    #[test]
    fn derived_state_keys_payloads_by_arc_identity() {
        let base: Arc<ParsingState<ObserverLang>> = state();
        let rule: Arc<GroupRule<ObserverLang>> =
            Arc::new(GroupRule { group_type: 5, open: "[".into(), close: "]".into() });
        let mut session: ParserSession<ObserverLang> = ParserSession::new();

        // The optional-argument shape: a groups override whose Vec is rebuilt per call
        // but whose *elements* are the same Arcs — hits (elementwise identity keying).
        let delta_a = ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                rules: Some(vec![Arc::clone(&rule)]),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        });
        let delta_b = ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                rules: Some(vec![Arc::clone(&rule)]),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        });
        let first = session.derived_state(&ObserverDriver, &base, &delta_a).unwrap();
        let second = session.derived_state(&ObserverDriver, &base, &delta_b).unwrap();
        assert!(Arc::ptr_eq(&first, &second));

        // A value-equal but Arc-distinct payload misses: identity keying is
        // conservative, never falsely shared.
        let equal_rule: Arc<GroupRule<ObserverLang>> =
            Arc::new(GroupRule { group_type: 5, open: "[".into(), close: "]".into() });
        let delta_c = ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                rules: Some(vec![equal_rule]),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        });
        let third = session.derived_state(&ObserverDriver, &base, &delta_c).unwrap();
        assert!(!Arc::ptr_eq(&first, &third));
    }

    #[test]
    fn derived_state_memoizes_mode_overrides_by_value() {
        let base: Arc<ParsingState<ObserverLang>> = state();
        let mut session: ParserSession<ObserverLang> = ParserSession::new();

        // A mode override is memo-key material by *value* (modes are `Copy + Eq`
        // vocabulary, unlike the identity-keyed rule payloads): two independently
        // built deltas hit one entry, with the hits observed.
        let math = session.derived_state(&ObserverDriver, &base, &ParsingStateDelta::new().mode(TestMode::Math)).unwrap();
        assert_eq!(math.mode(), TestMode::Math);
        let again = session.derived_state(&ObserverDriver, &base, &ParsingStateDelta::new().mode(TestMode::Math)).unwrap();
        assert!(Arc::ptr_eq(&math, &again));
        assert_eq!(session.ext.transitions, 2);

        // Distinct modes are distinct keys — no false sharing on the same base (and a
        // mode-less delta, `mode: None`, is a third key still).
        let text = session.derived_state(&ObserverDriver, &base, &ParsingStateDelta::new().mode(TestMode::Text)).unwrap();
        assert!(!Arc::ptr_eq(&math, &text));
        assert_eq!(text.mode(), TestMode::Text);

        // Mode and rules overrides combine into one keyed derivation.
        let overrides = || TokenRulesOverrides {
            comments: CommentOverrides::disable(),
            ..TokenRulesOverrides::default()
        };
        let combo = session.derived_state(
            &ObserverDriver,
            &base,
            &ParsingStateDelta::new().mode(TestMode::Math).rules(overrides()),
        ).unwrap();
        assert_eq!(combo.mode(), TestMode::Math);
        assert!(!combo.rules().comments_enabled());
        assert!(!Arc::ptr_eq(&math, &combo)); // differs from the mode-only entry
        let combo_again = session.derived_state(
            &ObserverDriver,
            &base,
            &ParsingStateDelta::new().mode(TestMode::Math).rules(overrides()),
        ).unwrap();
        assert!(Arc::ptr_eq(&combo, &combo_again));

        // Carrying an ext replacement still disables the memo, mode or not (same for
        // events and library pushes: those payloads have no identity to key on).
        let with_ext = ParsingStateDelta::new().mode(TestMode::Math).ext(());
        let fresh_a = session.derived_state(&ObserverDriver, &base, &with_ext).unwrap();
        let fresh_b = session.derived_state(&ObserverDriver, &base, &with_ext).unwrap();
        assert!(!Arc::ptr_eq(&fresh_a, &fresh_b));
    }

    #[test]
    fn derived_state_never_memoizes_ext_or_event_deltas() {
        let base: Arc<ParsingState<ObserverLang>> = state();
        let mut session: ParserSession<ObserverLang> = ParserSession::new();

        // An event payload has no identity to key on — always a fresh derivation.
        let with_event = ParsingStateDelta::new().event(());
        let first = session.derived_state(&ObserverDriver, &base, &with_event).unwrap();
        let second = session.derived_state(&ObserverDriver, &base, &with_event).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));

        // Same for an ext replacement.
        let with_ext = ParsingStateDelta::new().ext(());
        let third = session.derived_state(&ObserverDriver, &base, &with_ext).unwrap();
        let fourth = session.derived_state(&ObserverDriver, &base, &with_ext).unwrap();
        assert!(!Arc::ptr_eq(&third, &fourth));

        // All four transitions were observed.
        assert_eq!(session.ext.transitions, 4);
    }

    #[test]
    fn group_interior_state_memoizes_by_pointer_identity_and_observes_hits() {
        let base: Arc<ParsingState<ObserverLang>> = state();
        let rule: Arc<GroupRule<ObserverLang>> =
            Arc::new(GroupRule { group_type: 0, open: "{".into(), close: "}".into() });
        let mut session: ParserSession<ObserverLang> = ParserSession::new();

        let first = session.group_interior_state(&ObserverDriver, &base, &rule).unwrap();
        assert!(first
            .rules()
            .expecting_group_close()
            .is_some_and(|expected| Arc::ptr_eq(expected, &rule)));

        // Memo hit: the same interior Arc, and the transition event still observed.
        let second = session.group_interior_state(&ObserverDriver, &base, &rule).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(session.ext.transitions, 2);

        // Keys are pointer identities: an equal-but-distinct rule Arc is a fresh
        // derivation, and so is a distinct base.
        let equal_rule: Arc<GroupRule<ObserverLang>> =
            Arc::new(GroupRule { group_type: 0, open: "{".into(), close: "}".into() });
        let third = session.group_interior_state(&ObserverDriver, &base, &equal_rule).unwrap();
        assert!(!Arc::ptr_eq(&first, &third));
        let other_base = Arc::new(base.derived(&ParsingStateDelta::new()).unwrap());
        let fourth = session.group_interior_state(&ObserverDriver, &other_base, &rule).unwrap();
        assert!(!Arc::ptr_eq(&first, &fourth));
        assert_eq!(session.ext.transitions, 4);
    }

    // --- the driver seam (7.2): descent deltas, custom policy, typed helper access -----

    /// A lang whose driver enters Math mode for group class 7 — the D2 math plug at
    /// the engine seam — while counting hook runs (the counter never influences the
    /// returned delta, so the purity contract holds).
    #[derive(Debug, Clone, Copy)]
    struct DescentLang;
    impl Lang for DescentLang {
        type Features = crate::state::AllLangFeatures;
        type GroupTypeId = u32;
        type CallableTypeId = u32;
        type ModeId = TestMode;
        type StateExt = ();
        type Event = ();
        type SessionExt = Observed;
        type SourceOrigin = Option<String>;
        type Tokenization = crate::token::StdTokenization;
        type NodeExts = ();
        type InvocationSyntax = ();
        type Driver = DescentDriver;
        fn make_node_ext(
            _kind: &crate::node::NodeKind<Self>,
            _span: &crate::source::SourceSpan<Self::SourceOrigin>,
            _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
            _children: crate::node::StagedChildren<'_, Self>,
        ) -> Result<(), crate::node::NodeBuildError> {
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct DescentDriver {
        hook_runs: core::sync::atomic::AtomicUsize,
    }

    impl ParseDriver<DescentLang> for DescentDriver {
        fn observe_transition(
            &self,
            ext: &mut Observed,
            _diagnostics: &mut Diagnostics,
            _prev: &ParsingState<DescentLang>,
            _new: &ParsingState<DescentLang>,
            _delta: &ParsingStateDelta<DescentLang>,
        ) -> Result<(), ParseError> {
            ext.transitions += 1;
            Ok(())
        }

        fn group_interior_delta(
            &self,
            _base: &ParsingState<DescentLang>,
            rule: &Arc<GroupRule<DescentLang>>,
        ) -> Option<ParsingStateDelta<DescentLang>> {
            self.hook_runs.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            (rule.group_type == 7).then(|| {
                // The delta also tries to clear the expected close — the descent
                // invariant must win over it.
                ParsingStateDelta::new().mode(TestMode::Math).rules(TokenRulesOverrides {
                    groups: GroupOverrides {
                        expecting_close: Some(None),
                        ..GroupOverrides::default()
                    },
                    ..TokenRulesOverrides::default()
                })
            })
        }
    }

    #[test]
    fn group_interior_state_merges_the_driver_delta_on_miss_only() {
        use core::sync::atomic::Ordering;

        let base: Arc<ParsingState<DescentLang>> = state();
        let math_rule: Arc<GroupRule<DescentLang>> =
            Arc::new(GroupRule { group_type: 7, open: "$".into(), close: "$".into() });
        let brace: Arc<GroupRule<DescentLang>> =
            Arc::new(GroupRule { group_type: 0, open: "{".into(), close: "}".into() });
        let mut session: ParserSession<DescentLang> = ParserSession::new();
        let driver = DescentDriver::default();

        // A math-class descent: the driver's delta enters Math mode, and the descent
        // invariant wins over the delta's expecting-close sabotage.
        let interior = session.group_interior_state(&driver, &base, &math_rule).unwrap();
        assert_eq!(interior.mode(), TestMode::Math);
        assert!(interior
            .rules()
            .expecting_group_close()
            .is_some_and(|expected| Arc::ptr_eq(expected, &math_rule)));
        assert_eq!(driver.hook_runs.load(Ordering::Relaxed), 1);

        // Memo hit: the same interior Arc, the hook NOT re-run (miss-only contract),
        // the transition observed on the hit too.
        let again = session.group_interior_state(&driver, &base, &math_rule).unwrap();
        assert!(Arc::ptr_eq(&interior, &again));
        assert_eq!(driver.hook_runs.load(Ordering::Relaxed), 1);
        assert_eq!(session.ext.transitions, 2);

        // A class the hook declines keeps the canonical descent (and its own entry).
        let plain = session.group_interior_state(&driver, &base, &brace).unwrap();
        assert_eq!(plain.mode(), TestMode::Text);
        assert_eq!(driver.hook_runs.load(Ordering::Relaxed), 2);

        // No cross-contamination with the general memo: a hand-built expecting-close
        // delta through derived_state yields the *undecorated* interior — the two
        // maps key different operations.
        let hand_built = ParsingStateDelta::new().rules(TokenRulesOverrides {
            groups: GroupOverrides {
                expecting_close: Some(Some(Arc::clone(&math_rule))),
                ..GroupOverrides::default()
            },
            ..TokenRulesOverrides::default()
        });
        let undriven = session.derived_state(&driver, &base, &hand_built).unwrap();
        assert_eq!(undriven.mode(), TestMode::Text);
        assert!(!Arc::ptr_eq(&undriven, &interior));
    }

    #[test]
    fn custom_driver_recover_policy_replaces_strict_tolerant() {
        // The policy space beyond the enum: a driver whose recover suppresses every
        // condition — nothing recorded, nothing aborted.
        #[derive(Debug, Clone, Copy)]
        struct QuietLang;
        impl Lang for QuietLang {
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
            type Driver = QuietDriver;
            fn make_node_ext(
                _kind: &crate::node::NodeKind<Self>,
                _span: &crate::source::SourceSpan<Self::SourceOrigin>,
                _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
                _children: crate::node::StagedChildren<'_, Self>,
            ) -> Result<(), crate::node::NodeBuildError> {
                Ok(())
            }
        }

        #[derive(Debug, Clone, Copy)]
        struct QuietDriver;
        impl ParseDriver<QuietLang> for QuietDriver {
            fn recover(
                &self,
                _session: &mut ParserSession<QuietLang>,
                _state: &ParsingState<QuietLang>,
                _data: Box<dyn DiagnosticData>,
                _span: SourceSpan<Option<String>>,
            ) -> Result<(), ParseError> {
                Ok(())
            }
        }

        let source: Arc<Source> = Arc::new(Source::new("x"));
        let st: Arc<ParsingState<QuietLang>> = state();
        let mut reader: TokenListReader<'_, QuietLang> = TokenListReader::new(&source, vec![]);
        let mut session = ParserSession::new();
        let driver = QuietDriver;
        let mut cx = ParseContext::new(&mut reader, st, &mut session, &driver);

        // The funnel consults the driver: the condition vanishes — no diagnostic, no
        // abort — under a policy neither Strict nor Tolerant could express.
        assert!(cx.recover(TestUnresolvable { name: "gone".into() }, span(&source, 0..1)).is_ok());
        assert!(session.diagnostics.is_empty());
    }

    #[test]
    fn preset_helper_methods_are_reachable_through_the_typed_driver_field() {
        // The zero-downcast access pattern: `ParseContext.driver` is `&L::Driver`,
        // concretely typed, so inherent methods (the preset-helper surface — a future
        // `LatexlikeDriver::load_package`) are directly callable inside parsers.
        #[derive(Debug, Clone, Copy)]
        struct HelperLang;
        impl Lang for HelperLang {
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
            type Driver = HelperDriver;
            fn make_node_ext(
                _kind: &crate::node::NodeKind<Self>,
                _span: &crate::source::SourceSpan<Self::SourceOrigin>,
                _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
                _children: crate::node::StagedChildren<'_, Self>,
            ) -> Result<(), crate::node::NodeBuildError> {
                Ok(())
            }
        }

        #[derive(Debug, Clone, Copy)]
        struct HelperDriver {
            answer: u32,
        }
        impl ParseDriver<HelperLang> for HelperDriver {}
        impl HelperDriver {
            /// An inherent helper — not on the `ParseDriver` trait.
            fn preset_helper(&self) -> u32 {
                self.answer
            }
        }

        let source: Arc<Source> = Arc::new(Source::new(""));
        let st: Arc<ParsingState<HelperLang>> = state();
        let mut reader: TokenListReader<'_, HelperLang> = TokenListReader::new(&source, vec![]);
        let mut session = ParserSession::new();
        let driver = HelperDriver { answer: 42 };
        let cx = ParseContext::new(&mut reader, st, &mut session, &driver);
        assert_eq!(cx.driver.preset_helper(), 42);
    }

    #[test]
    fn session_ext_is_default_initialized() {
        let session: ParserSession<ObserverLang> = ParserSession::new();
        assert_eq!(session.ext.transitions, 0);
    }

    // --- scope-op fallibility at the session seam (7.3) --------------------------------

    #[test]
    fn scope_op_deltas_derive_fresh_and_failures_are_neither_cached_nor_observed() {
        use crate::scopes::{Package, ScopeOp};

        let base: Arc<ParsingState<ObserverLang>> = state();
        let mut session: ParserSession<ObserverLang> = ParserSession::new();

        // A delta carrying scope ops is never memoized: two identical derivations are
        // distinct states (the ops-carrying gate, extending the ext/events rule)…
        let push = || {
            ParsingStateDelta::new()
                .push_provider(Arc::new(Package::<ObserverLang>::new("p")))
        };
        let first = session.derived_state(&ObserverDriver, &base, &push()).unwrap();
        let second = session.derived_state(&ObserverDriver, &base, &push()).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(session.ext.transitions, 2);

        // …and a failing delta returns the mechanical DeriveError with nothing
        // committed: no memo entry, no observation.
        let failing = ParsingStateDelta::new().scope_op(ScopeOp::Unload { name: "absent".into() });
        let SessionDeriveError::Derive(error) =
            session.derived_state(&ObserverDriver, &base, &failing).unwrap_err()
        else {
            panic!("expected the derivation-failure arm");
        };
        assert_eq!(error.failures.len(), 1);
        assert_eq!(session.ext.transitions, 2);
        let SessionDeriveError::Derive(error) =
            session.derived_state(&ObserverDriver, &base, &failing).unwrap_err()
        else {
            panic!("expected the derivation-failure arm");
        };
        assert_eq!(error.failures.len(), 1); // fails identically — nothing was cached
        assert_eq!(session.ext.transitions, 2);
    }

    /// A driver whose descent delta carries a *failing* scope op for group class 9 —
    /// the group-interior failure path.
    #[derive(Debug, Clone, Copy, Default)]
    struct FailingDescentDriver;

    #[derive(Debug, Clone, Copy)]
    struct FailingDescentLang;
    impl Lang for FailingDescentLang {
        type Features = crate::state::AllLangFeatures;
        type GroupTypeId = u32;
        type CallableTypeId = u32;
        type ModeId = ();
        type StateExt = ();
        type Event = ();
        type SessionExt = Observed;
        type SourceOrigin = Option<String>;
        type Tokenization = crate::token::StdTokenization;
        type NodeExts = ();
        type InvocationSyntax = ();
        type Driver = FailingDescentDriver;
        fn make_node_ext(
            _kind: &crate::node::NodeKind<Self>,
            _span: &crate::source::SourceSpan<Self::SourceOrigin>,
            _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
            _children: crate::node::StagedChildren<'_, Self>,
        ) -> Result<(), crate::node::NodeBuildError> {
            Ok(())
        }
    }

    impl ParseDriver<FailingDescentLang> for FailingDescentDriver {
        fn observe_transition(
            &self,
            ext: &mut Observed,
            _diagnostics: &mut Diagnostics,
            _prev: &ParsingState<FailingDescentLang>,
            _new: &ParsingState<FailingDescentLang>,
            _delta: &ParsingStateDelta<FailingDescentLang>,
        ) -> Result<(), ParseError> {
            ext.transitions += 1;
            Ok(())
        }

        fn group_interior_delta(
            &self,
            _base: &ParsingState<FailingDescentLang>,
            rule: &Arc<GroupRule<FailingDescentLang>>,
        ) -> Option<ParsingStateDelta<FailingDescentLang>> {
            use crate::scopes::ScopeOp;
            (rule.group_type == 9).then(|| {
                ParsingStateDelta::new().scope_op(ScopeOp::Unload { name: "absent".into() })
            })
        }
    }

    #[test]
    fn group_interior_failures_repeat_uncached_and_the_recovered_state_expects_the_close() {
        let base: Arc<ParsingState<FailingDescentLang>> = state();
        let bad: Arc<GroupRule<FailingDescentLang>> =
            Arc::new(GroupRule { group_type: 9, open: "$".into(), close: "$".into() });
        let good: Arc<GroupRule<FailingDescentLang>> =
            Arc::new(GroupRule { group_type: 0, open: "{".into(), close: "}".into() });
        let mut session: ParserSession<FailingDescentLang> = ParserSession::new();

        let SessionDeriveError::Derive(error) =
            session.group_interior_state(&FailingDescentDriver, &base, &bad).unwrap_err()
        else {
            panic!("expected the derivation-failure arm");
        };
        // The recovered interior still satisfies the descent invariant (the forced
        // expecting-close is an override, not an op) — safe to parse under.
        assert!(error
            .recovered
            .rules()
            .expecting_group_close()
            .is_some_and(|expected| Arc::ptr_eq(expected, &bad)));
        // The carried delta is the *merged* descent delta (op + forced close).
        assert_eq!(error.delta.scope_ops.len(), 1);
        assert!(error.delta.rules.groups.expecting_close.is_some());
        assert_eq!(session.ext.transitions, 0);

        // Failures are not cached: the identical descent fails afresh…
        assert!(session.group_interior_state(&FailingDescentDriver, &base, &bad).is_err());
        assert_eq!(session.ext.transitions, 0);

        // …while an unaffected class memoizes as usual.
        let ok_a = session.group_interior_state(&FailingDescentDriver, &base, &good).unwrap();
        let ok_b = session.group_interior_state(&FailingDescentDriver, &base, &good).unwrap();
        assert!(Arc::ptr_eq(&ok_a, &ok_b));
        assert_eq!(session.ext.transitions, 2);
    }

    // --- the enclosing-state stack + context-dependent event lowering (E4) -------------

    /// A lang with both event classes: `NeedsContext` is context-dependent (the
    /// driver lowers it; finalize refuses it loudly), `Plain` is context-free
    /// (finalize counts it into the state ext).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CtxEvent {
        NeedsContext,
        Plain,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    struct CtxSeen {
        plain_events: usize,
    }

    #[derive(Debug, Clone, Copy)]
    struct CtxLang;
    impl Lang for CtxLang {
        type Features = crate::state::AllLangFeatures;
        type GroupTypeId = u32;
        type CallableTypeId = u32;
        type ModeId = ();
        type StateExt = CtxSeen;
        type Event = CtxEvent;
        type SessionExt = ();
        type SourceOrigin = Option<String>;
        type Tokenization = crate::token::StdTokenization;
        type NodeExts = ();
        type InvocationSyntax = ();
        type Driver = CtxDriver;

        fn finalize_transition(
            new: &mut StateData<CtxLang>,
            _prev: &ParsingState<CtxLang>,
            events: &[CtxEvent],
        ) -> Result<(), crate::state::FinalizeError> {
            for event in events {
                match event {
                    // The two-class contract's loud arm: a context-requiring event
                    // reaching the bare choke point is refused, never dropped.
                    CtxEvent::NeedsContext => {
                        return Err(crate::state::FinalizeError::new(
                            "the NeedsContext event requires the enclosing-state \
                             stack — derive through a parse context",
                        ));
                    }
                    CtxEvent::Plain => new.ext.plain_events += 1,
                }
            }
            Ok(())
        }
        fn make_node_ext(
            _kind: &crate::node::NodeKind<Self>,
            _span: &crate::source::SourceSpan<Self::SourceOrigin>,
            _state: &alloc::sync::Arc<crate::state::ParsingState<Self>>,
            _children: crate::node::StagedChildren<'_, Self>,
        ) -> Result<(), crate::node::NodeBuildError> {
            Ok(())
        }
    }

    /// Lowers `NeedsContext` into a forbidden-chars patch encoding the lent
    /// stack's depth (proving the hook saw the live stack); `lower: false`
    /// simulates a mis-wired driver that fails to lower; `fail_events: true`
    /// simulates a lowering hook whose own code fails operationally (the
    /// hook-fallibility abort channel).
    #[derive(Debug, Clone, Copy)]
    struct CtxDriver {
        lower: bool,
        fail_events: bool,
    }
    impl ParseDriver<CtxLang> for CtxDriver {
        fn recovery(&self) -> Recovery {
            Recovery::Tolerant
        }
        fn resolve_state_event(
            &self,
            event: &CtxEvent,
            stack: &crate::state::ParsingStateStack<CtxLang>,
        ) -> Result<Option<ParsingStateDelta<CtxLang>>, ParseError> {
            if self.fail_events {
                let source: Arc<Source> = Arc::new(Source::new(""));
                return Err(ParseError::new(
                    crate::error::HookFailed::new("event backend is down", None),
                    crate::source::SourceSpan::new(&source, 0..0),
                ));
            }
            if !self.lower || *event != CtxEvent::NeedsContext {
                return Ok(None);
            }
            // A context-derived patch: depth many 'd's (any stack-derived fact
            // observable from the derived state works).
            let depth_marker: String = "d".repeat(stack.len());
            Ok(Some(ParsingStateDelta::new().rules(
                crate::state::TokenRulesOverrides {
                    forbidden_chars: crate::state::ForbiddenCharsOverrides {
                        chars: Some(depth_marker.into()),
                    },
                    ..Default::default()
                },
            )))
        }
    }

    fn ctx_context<'a, 's>(
        reader: &'a mut crate::token::TokenListReader<'s, CtxLang>,
        state: Arc<ParsingState<CtxLang>>,
        session: &'a mut ParserSession<CtxLang>,
        driver: &'a CtxDriver,
    ) -> ParseContext<'a, 's, CtxLang> {
        ParseContext::new(reader, state, session, driver)
    }

    #[test]
    fn with_parsing_state_maintains_the_session_stack() {
        let source: Arc<Source> = Arc::new(Source::new(""));
        let outer: Arc<ParsingState<CtxLang>> =
            Arc::new(ParsingState::lang_initial().expect("seed state"));
        let inner = Arc::new(outer.derived(&ParsingStateDelta::new()).unwrap());
        let mut reader = crate::token::TokenListReader::new(&source, alloc::vec![]);
        let mut session = ParserSession::new();
        let driver = CtxDriver { lower: true, fail_events: false };
        let mut cx =
            ctx_context(&mut reader, Arc::clone(&outer), &mut session, &driver);

        assert_eq!(cx.session.state_stack().len(), 0);
        cx.with_parsing_state(Arc::clone(&outer), |cx| {
            assert_eq!(cx.session.state_stack().len(), 1);
            cx.with_parsing_state(Arc::clone(&inner), |cx| {
                assert_eq!(cx.session.state_stack().len(), 2);
                // Innermost-first, current state first.
                let innermost = cx.session.state_stack().iter().next().unwrap();
                assert!(Arc::ptr_eq(innermost, &inner));
            });
            assert_eq!(cx.session.state_stack().len(), 1);
            // The scoped state was restored along with the stack.
            assert!(Arc::ptr_eq(&cx.state, &outer));
        });
        assert_eq!(session.state_stack().len(), 0, "zero residue after the scope");
    }

    #[test]
    fn derive_state_lowers_context_dependent_events_through_the_stack() {
        let source: Arc<Source> = Arc::new(Source::new(""));
        let base: Arc<ParsingState<CtxLang>> =
            Arc::new(ParsingState::lang_initial().expect("seed state"));
        let mut reader = crate::token::TokenListReader::new(&source, alloc::vec![]);
        let mut session = ParserSession::new();
        let driver = CtxDriver { lower: true, fail_events: false };
        let mut cx =
            ctx_context(&mut reader, Arc::clone(&base), &mut session, &driver);

        let delta = ParsingStateDelta::new().event(CtxEvent::NeedsContext);
        // Outside any scope: the lend pushes the current state (depth 1).
        let derived = cx.derive_state(&delta).unwrap();
        assert_eq!(derived.rules().forbidden_chars(), "d");
        // The event was removed before finalize (no refusal, no Plain count).
        assert_eq!(derived.ext().plain_events, 0);

        // Inside a scope whose innermost entry IS the current state: no
        // duplicate push — the hook sees exactly the scoped depth.
        let scoped = cx.with_parsing_state(Arc::clone(&base), |cx| {
            cx.with_parsing_state(Arc::clone(&base), |cx| cx.derive_state(&delta))
        });
        assert_eq!(scoped.unwrap().rules().forbidden_chars(), "dd");

        // A current state that evolved past the innermost entry is lent on top.
        let evolved = Arc::new(base.derived(&ParsingStateDelta::new()).unwrap());
        let lent = cx.with_parsing_state(Arc::clone(&base), |cx| {
            cx.state = Arc::clone(&evolved); // a sibling after-effect
            cx.derive_state(&delta)
        });
        assert_eq!(lent.unwrap().rules().forbidden_chars(), "dd");
        assert_eq!(session.state_stack().len(), 0);
    }

    #[test]
    fn a_failing_resolve_state_event_aborts_and_pops_the_lent_stack_entry() {
        // The hook-fallibility contract: resolve_state_event's Err aborts even
        // under this driver's Tolerant recovery (there is no recovery channel at
        // the lowering seam), the hook's condition rides the abort, and the
        // enclosing-state stack entry lent for the loop is popped on the abort
        // path too (zero residue).
        let source: Arc<Source> = Arc::new(Source::new(""));
        let base: Arc<ParsingState<CtxLang>> =
            Arc::new(ParsingState::lang_initial().expect("seed state"));
        let mut reader = crate::token::TokenListReader::new(&source, alloc::vec![]);
        let mut session = ParserSession::new();
        let driver = CtxDriver { lower: true, fail_events: true };
        let mut cx =
            ctx_context(&mut reader, Arc::clone(&base), &mut session, &driver);

        let delta = ParsingStateDelta::new().event(CtxEvent::NeedsContext);
        let error = cx.derive_state(&delta).unwrap_err();
        assert_eq!(error.identifier(), "core.hooks.hook-failed");
        let hook_failed = error.data().downcast_ref::<crate::error::HookFailed>().unwrap();
        assert_eq!(hook_failed.detail, "event backend is down");
        assert_eq!(session.state_stack().len(), 0, "zero residue after the abort");
    }

    #[test]
    fn derive_state_keeps_context_free_events_for_finalize_and_the_author_wins() {
        let source: Arc<Source> = Arc::new(Source::new(""));
        let base: Arc<ParsingState<CtxLang>> =
            Arc::new(ParsingState::lang_initial().expect("seed state"));
        let mut reader = crate::token::TokenListReader::new(&source, alloc::vec![]);
        let mut session = ParserSession::new();
        let driver = CtxDriver { lower: true, fail_events: false };
        let mut cx =
            ctx_context(&mut reader, Arc::clone(&base), &mut session, &driver);

        // A context-free event passes through to finalize untouched…
        let plain = cx.derive_state(&ParsingStateDelta::new().event(CtxEvent::Plain)).unwrap();
        assert_eq!(plain.ext().plain_events, 1);

        // …mixed deltas lower only the context-dependent one…
        let mixed = cx
            .derive_state(
                &ParsingStateDelta::new()
                    .event(CtxEvent::Plain)
                    .event(CtxEvent::NeedsContext),
            )
            .unwrap();
        assert_eq!(mixed.ext().plain_events, 1);
        assert_eq!(mixed.rules().forbidden_chars(), "d");

        // …and the delta's own explicit override wins over the event's patch
        // (the delta author spoke).
        let authored = cx
            .derive_state(
                &ParsingStateDelta::new().event(CtxEvent::NeedsContext).rules(
                    crate::state::TokenRulesOverrides {
                        forbidden_chars: crate::state::ForbiddenCharsOverrides {
                            chars: Some("A".into()),
                        },
                        ..Default::default()
                    },
                ),
            )
            .unwrap();
        assert_eq!(authored.rules().forbidden_chars(), "A");
    }

    #[test]
    fn context_dependent_event_in_bare_derived_errors_loudly() {
        // Out of any parse, the two-class contract's loud arm: finalize refuses,
        // derived() folds the refusal into the DeriveError.
        let base: Arc<ParsingState<CtxLang>> =
            Arc::new(ParsingState::lang_initial().expect("seed state"));
        let error = base
            .derived(&ParsingStateDelta::new().event(CtxEvent::NeedsContext))
            .unwrap_err();
        assert!(error.failures.is_empty());
        let finalize_error = error.finalize_error.as_ref().unwrap();
        assert!(finalize_error.message().contains("NeedsContext"));
        // The derive error's rendering carries the refusal's own description.
        assert!(error.to_string().contains(finalize_error.message()));
    }

    #[test]
    fn unlowered_context_event_in_parse_aborts_as_implementation_error() {
        // A driver that fails to lower a context-requiring event is extension
        // wiring gone wrong: derive_state aborts under ANY recovery policy
        // (CtxDriver reports Tolerant).
        let source: Arc<Source> = Arc::new(Source::new(""));
        let base: Arc<ParsingState<CtxLang>> =
            Arc::new(ParsingState::lang_initial().expect("seed state"));
        let mut reader = crate::token::TokenListReader::new(&source, alloc::vec![]);
        let mut session = ParserSession::new();
        let driver = CtxDriver { lower: false, fail_events: false };
        let mut cx =
            ctx_context(&mut reader, Arc::clone(&base), &mut session, &driver);

        let error = cx
            .derive_state(&ParsingStateDelta::new().event(CtxEvent::NeedsContext))
            .unwrap_err();
        use crate::error::DiagnosticInfo as _;
        assert_eq!(
            error.identifier(),
            crate::constructs::ImplementationError::IDENTIFIER
        );
        assert!(error.to_string().contains("NeedsContext"));
        assert!(session.diagnostics.is_empty(), "not a tolerant diagnostic");
    }
}
