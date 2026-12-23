use core::cell::Cell;

use kernel_plugin_host::generated::permissions::CONFIRMED;
use kernel_plugin_host::permission::ENGINE_PLUGIN_KINDS;
use sdk::{Capability, EMIT_BODY_BYTES_MAX, Refusal, Tier};

use crate::{Confirmed, Grants};

/// The most served hops one call chain may take: a caller's served call is hop 1, and each
/// served call its provider makes adds one.
pub const HOPS_MAX: u8 = 4;

/// The most events one emit call may hand the sink at once.
pub const EMIT_BATCH_MAX: usize = 128;

/// Where the gateway reports every call it refused, once per refused call.
pub trait Refusals {
    /// Records one refused call. Inputs: the caller's plugin id, the capability's static
    /// facts and the refusal. Output: none.
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal);
}

/// Whether the owner has a plugin on: the gateway asks it before any grant check, so a plugin
/// turned off makes no call at all. A source that cannot tell must answer off.
pub trait Switches {
    /// Whether a plugin is on. Input: the plugin id. Output: true when its calls may run.
    fn is_on(&self, plugin: &str) -> bool;
}

/// Where the gateway hands the events of one emit call after every event's checks passed.
pub trait Emits {
    /// Takes the checked events of one emit call, all or none. Inputs: the serving plugin's
    /// id as the gateway bound it and the events, 1 to [`EMIT_BATCH_MAX`] declared kinds
    /// with their closed bodies, in order. Output: nothing, or the sink's refusal, after
    /// which none of the events was kept.
    fn emitted(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal>;
}

/// The emit sink of a gateway given none: refuses every event, so no emit reaches a log.
struct NoEmits;

impl Emits for NoEmits {
    fn emitted(&self, _: &'static str, _: &[(&'static str, &[u8])]) -> Result<(), Refusal> {
        Err(failed("capability_emit_unsupported"))
    }
}

/// Switches with every plugin on, for tests that are not about switching; the engine always
/// hands the gateway its own off set.
#[cfg(any(test, feature = "test-support"))]
pub struct AllOn;

#[cfg(any(test, feature = "test-support"))]
impl Switches for AllOn {
    fn is_on(&self, _: &str) -> bool {
        true
    }
}

/// The in-process bus gateway: it checks each SDK call against the caller's grants and
/// runs an admitted call through its bound checks and the provider the caller hands in.
pub struct Gateway<'p> {
    grants: &'p Grants,
    refusals: &'p dyn Refusals,
    switches: &'p dyn Switches,
    emits: &'p dyn Emits,
    served: Cell<u64>,
    confirmed: Cell<Option<&'static str>>,
    active: [Cell<u64>; HOPS_MAX as usize],
}

impl<'p> Gateway<'p> {
    /// Builds a gateway whose emit sink refuses every event. Inputs: the grant table, the
    /// refusal sink and the owner's plugin switches. Output: the gateway.
    pub fn new(grants: &'p Grants, refusals: &'p dyn Refusals, switches: &'p dyn Switches) -> Self {
        Self {
            grants,
            refusals,
            switches,
            emits: &NoEmits,
            served: Cell::new(0),
            confirmed: Cell::new(None),
            active: Default::default(),
        }
    }

    /// The same gateway handing checked events to an emit sink. Input: the sink. Output:
    /// the gateway.
    pub fn with_emits(self, emits: &'p dyn Emits) -> Self {
        Self { emits, ..self }
    }

    /// The same gateway letting the one capability the owner confirmed through once, from a
    /// top-level caller. Every other capability that needs the owner is refused
    /// `capability_needs_owner` at any hop.
    pub fn confirming(self, confirmed: Confirmed) -> Self {
        self.confirmed.set(Some(confirmed.capability()));
        self
    }

    /// Spends the confirmation of a capability that needs the owner; any other passes.
    pub(crate) fn owner_passes(&self, capability: &Capability, depth: u8) -> Result<(), Refusal> {
        if !CONFIRMED.contains(&capability.name) {
            return Ok(());
        }
        if depth == 0 && self.confirmed.get() == Some(capability.name) {
            self.confirmed.set(None);
            return Ok(());
        }
        Err(failed("capability_needs_owner"))
    }

    /// Binds a caller to one plugin id; the only way a caller's identity enters a call.
    /// Input: the plugin id. Output: the caller that plugin's host calls the SDK through.
    pub fn bind(&self, plugin: &'static str) -> Caller<'_> {
        Caller {
            gateway: self,
            plugin,
            depth: 0,
            serving: None,
        }
    }

    /// Runs an exported call of a plugin as acting for one capability it serves: the call
    /// gets a caller bound to the plugin one hop deep, active only while `run` runs, so
    /// [`Caller::emit`] passes for that capability's declared kinds alone. Only engine code
    /// holds a gateway, so a plugin never chooses the capability. Inputs: the plugin id, the
    /// capability and the call. Output: the call's result, or `capability_provider_off`
    /// for a switched-off plugin, whose call then never runs.
    pub fn bind_for<T>(
        &self,
        plugin: &'static str,
        capability: &'static Capability,
        run: impl FnOnce(Caller<'_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        assert!(
            capability.tier != Tier::Kernel,
            "an exported call acts only for a plugin-tier capability"
        );
        let stem = capability.name.split_once('.').map(|(stem, _)| stem);
        let stem = stem.expect("a capability name is dotted");
        assert_eq!(
            self.grants.provider_of(stem),
            Some(plugin),
            "an exported call emits only for a stem its plugin serves"
        );
        if !self.switches.is_on(plugin) {
            return Err(failed("capability_provider_off"));
        }
        let call = self.next_call();
        let slot = &self.active[0];
        let active = Active {
            slot,
            outer: slot.replace(call),
        };
        let caller = Caller {
            gateway: self,
            plugin,
            depth: 1,
            serving: Some(Serving { capability, call }),
        };
        let result = run(caller);
        drop(active);
        result
    }

    /// Numbers the next served or bound call. Output: its number, never 0.
    fn next_call(&self) -> u64 {
        let call = self
            .served
            .get()
            .checked_add(1)
            .expect("served calls fit u64");
        self.served.set(call);
        call
    }

    /// Whether a plugin may call a capability: switched on, known to the table, the
    /// capability's tier at or below its own, and holding the permission. Inputs: the plugin
    /// id and the capability. Output: nothing, `PluginOff`, `NotGranted` or `TierTooHigh`.
    pub(crate) fn admit(&self, plugin: &str, capability: &Capability) -> Result<(), Refusal> {
        if !self.switches.is_on(plugin) {
            return Err(Refusal::PluginOff {
                capability: capability.name,
            });
        }
        let not_granted = Refusal::NotGranted {
            capability: capability.name,
            needs: capability.needs,
        };
        let Some((tier, held)) = self.grants.of(plugin) else {
            return Err(not_granted);
        };
        assert!(*tier != Tier::Kernel);
        if capability.tier > *tier {
            return Err(Refusal::TierTooHigh {
                capability: capability.name,
            });
        }
        if !held.contains(capability.needs) {
            return Err(not_granted);
        }
        Ok(())
    }

    /// Runs one call: refuses and reports it once when not admitted; else checks the
    /// input's bounds, hands that same input to the provider, and checks its output's
    /// bounds, dropping an output over them whole. A bound refusal goes to the caller only,
    /// never to the sink. Several inputs travel as one tuple. Inputs: the plugin id, the
    /// capability, the input, its check, the provider call and the output check. Output:
    /// the provider's result, or the refusal.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn call<I, T>(
        &self,
        plugin: &'static str,
        depth: u8,
        capability: &Capability,
        input: I,
        check_input: impl FnOnce(&I) -> Result<(), Refusal>,
        provide: impl FnOnce(I) -> Result<T, Refusal>,
        check_output: impl FnOnce(&T) -> Result<(), Refusal>,
    ) -> Result<T, Refusal> {
        if let Err(refusal) = self.admit(plugin, capability) {
            self.refusals.refused(plugin, capability, &refusal);
            return Err(refusal);
        }
        self.owner_passes(capability, depth)?;
        check_input(&input)?;
        let output = provide(input)?;
        check_output(&output)?;
        Ok(output)
    }
}

/// A caller bound to one plugin id by the gateway, at the served hop its call chain has
/// reached; its fields are private, so code outside the gateway can neither build one nor
/// change whose calls it makes.
#[derive(Clone, Copy)]
pub struct Caller<'g> {
    gateway: &'g Gateway<'g>,
    plugin: &'static str,
    depth: u8,
    serving: Option<Serving>,
}

/// The served call a provider's caller was built for: the capability and the call's
/// number, which the gateway holds as active at the caller's hop only while it runs.
#[derive(Clone, Copy)]
struct Serving {
    capability: &'static Capability,
    call: u64,
}

/// Marks one served call active at its hop and puts back the outer one when the call ends,
/// also on unwind.
struct Active<'a> {
    slot: &'a Cell<u64>,
    outer: u64,
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.slot.set(self.outer);
    }
}

impl<'g> Gateway<'g> {
    /// Runs one served call: admits the caller and reports an admit refusal once; checks the
    /// input; then finds the stem's provider in the table and hands it a caller bound to the
    /// provider's own id one hop deeper; then checks the output. The hop cap, an unserved
    /// stem and a switched-off provider fail with a gateway code and are never reported. A
    /// grant, tier or switch refusal the provider returns becomes
    /// `capability_provider_refused`; its rejection or failure passes unchanged. Inputs: the
    /// caller's plugin id and hop, the capability, the input, its check, the provider call
    /// and the output check. Output: the provider's result, or the refusal.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn serve<I, T>(
        &'g self,
        plugin: &'static str,
        depth: u8,
        capability: &'static Capability,
        input: I,
        check_input: impl FnOnce(&I) -> Result<(), Refusal>,
        provide: impl FnOnce(Caller<'g>, I) -> Result<T, Refusal>,
        check_output: impl FnOnce(&T) -> Result<(), Refusal>,
    ) -> Result<T, Refusal> {
        assert!(
            capability.tier != Tier::Kernel,
            "serve runs only plugin-tier capabilities"
        );
        if let Err(refusal) = self.admit(plugin, capability) {
            self.refusals.refused(plugin, capability, &refusal);
            return Err(refusal);
        }
        self.owner_passes(capability, depth)?;
        check_input(&input)?;
        if depth >= HOPS_MAX {
            return Err(failed("capability_call_too_deep"));
        }
        let stem = capability.name.split_once('.').map(|(stem, _)| stem);
        let stem = stem.expect("a capability name is dotted");
        let Some(provider) = self.grants.provider_of(stem) else {
            return Err(failed("capability_unserved"));
        };
        if !self.switches.is_on(provider) {
            return Err(failed("capability_provider_off"));
        }
        let (provider_tier, _) = self
            .grants
            .of(provider)
            .expect("a served stem's provider is in the table");
        assert!(
            *provider_tier <= capability.tier,
            "a provider's tier is at or below the capability's"
        );
        let call = self.next_call();
        let slot = &self.active[usize::from(depth)];
        let active = Active {
            slot,
            outer: slot.replace(call),
        };
        let served = Caller {
            gateway: self,
            plugin: provider,
            depth: depth + 1,
            serving: Some(Serving { capability, call }),
        };
        let provided = provide(served, input);
        drop(active);
        let output = provided.map_err(|refusal| match refusal {
            Refusal::NotGranted { .. }
            | Refusal::TierTooHigh { .. }
            | Refusal::PluginOff { .. } => failed("capability_provider_refused"),
            other => other,
        })?;
        check_output(&output)?;
        Ok(output)
    }
}

/// The `Failed` refusal of a gateway code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

impl<'g> Caller<'g> {
    /// The plugin id the gateway bound. Output: the id.
    pub fn plugin(&self) -> &'static str {
        self.plugin
    }

    /// Runs one call as the bound plugin: admit, the input check, the provider and the
    /// output check, in that order, with the refusal sink on an admit refusal only. Inputs:
    /// the capability, the input (several travel as one tuple), its check, the provider
    /// call and the output check. Output: the provider's result, or the refusal.
    pub fn call<I, T>(
        &self,
        capability: &Capability,
        input: I,
        check_input: impl FnOnce(&I) -> Result<(), Refusal>,
        provide: impl FnOnce(I) -> Result<T, Refusal>,
        check_output: impl FnOnce(&T) -> Result<(), Refusal>,
    ) -> Result<T, Refusal> {
        self.gateway.call(
            self.plugin,
            self.depth,
            capability,
            input,
            check_input,
            provide,
            check_output,
        )
    }

    /// Runs one call of a plugin-served capability as the bound plugin: admit, the input
    /// check, the provider the gateway's table names for the capability's stem, called with
    /// a caller bound to that provider one hop deeper, and the output check. Inputs: the
    /// capability, the input (several travel as one tuple), its check, the provider call
    /// and the output check. Output: the provider's result, or the refusal.
    pub fn serve<I, T>(
        &self,
        capability: &'static Capability,
        input: I,
        check_input: impl FnOnce(&I) -> Result<(), Refusal>,
        provide: impl FnOnce(Caller<'g>, I) -> Result<T, Refusal>,
        check_output: impl FnOnce(&T) -> Result<(), Refusal>,
    ) -> Result<T, Refusal> {
        self.gateway.serve(
            self.plugin,
            self.depth,
            capability,
            input,
            check_input,
            provide,
            check_output,
        )
    }

    /// Emits one event as the bound plugin: [`Self::emit_batch`] of that one event. Inputs:
    /// the kind and the closed body. Output: as [`Self::emit_batch`].
    pub fn emit(&self, kind: &'static str, body: &[u8]) -> Result<(), Refusal> {
        self.emit_batch(&[(kind, body)])
    }

    /// Emits events as the bound plugin, all or none. Only a provider's caller inside the
    /// served or bound call it was built for may emit, 1 to [`EMIT_BATCH_MAX`] events, each
    /// a kind that call's capability declares, never an engine-owned kind, with a body of at
    /// most `EMIT_BODY_BYTES_MAX` bytes; every event is checked before the sink sees any. No
    /// refusal reaches the refusal sink. Input: the events in order. Output: nothing, or
    /// `capability_emit_outside_serve`, `capability_emit_batch_empty`,
    /// `capability_emit_batch_too_large`, `capability_emit_undeclared`,
    /// `capability_emit_engine_kind`, `capability_emit_too_large` or the emit sink's refusal.
    pub fn emit_batch(&self, events: &[(&'static str, &[u8])]) -> Result<(), Refusal> {
        let Some(serving) = self.serving else {
            return Err(failed("capability_emit_outside_serve"));
        };
        assert!(self.depth >= 1, "a serving caller is one hop deep or more");
        if self.gateway.active[usize::from(self.depth - 1)].get() != serving.call {
            return Err(failed("capability_emit_outside_serve"));
        }
        if events.is_empty() {
            return Err(failed("capability_emit_batch_empty"));
        }
        if events.len() > EMIT_BATCH_MAX {
            return Err(failed("capability_emit_batch_too_large"));
        }
        for (kind, body) in events {
            if !serving.capability.emits.contains(kind) {
                return Err(failed("capability_emit_undeclared"));
            }
            if ENGINE_PLUGIN_KINDS.contains(kind) {
                return Err(failed("capability_emit_engine_kind"));
            }
            if body.len() > EMIT_BODY_BYTES_MAX {
                return Err(failed("capability_emit_too_large"));
            }
        }
        let stem = serving
            .capability
            .name
            .split_once('.')
            .map(|(stem, _)| stem);
        let stem = stem.expect("a capability name is dotted");
        assert_eq!(
            self.gateway.grants.provider_of(stem),
            Some(self.plugin),
            "only the stem's provider serves its calls"
        );
        self.gateway.emits.emitted(self.plugin, events)
    }
}
