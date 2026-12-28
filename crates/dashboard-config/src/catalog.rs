//! Documentary source catalogue. A catalogue entry is not ECU qualification.
use crate::{Access, Channel, ChannelSource, Decoder, DefinitionId, Evidence, Poll, Route, ValidatedConfig};

/// Stable editor enumeration of disabled, generic, candidate and unresolved selections.
pub const DEFINITIONS: [DefinitionId; 16] = [
    DefinitionId::Disabled,
    DefinitionId::ObdCoolant05,
    DefinitionId::ObdIntake0f,
    DefinitionId::ObdOil5c,
    DefinitionId::ObdVoltage42,
    DefinitionId::ObdMapMinusAmbient,
    DefinitionId::ObdLambda24,
    DefinitionId::ObdLambda34,
    DefinitionId::SimosCoolant11cd,
    DefinitionId::SimosOil202f,
    DefinitionId::SimosIntake1001,
    DefinitionId::SimosVoltage14a6,
    DefinitionId::SimosMapMinusAmbient,
    DefinitionId::SimosLambda10c0,
    DefinitionId::DsgOil2104,
    DefinitionId::UnresolvedEgt,
];

/// Pinned decoder implementation; command mapping and scaling tables are separate evidence.
pub const OBD_REFERENCE: &str =
    "https://github.com/brendan-w/python-OBD/blob/a378bdd81d58c67d08050e4244173a9a7dbda73d/obd/decoders.py";
/// Public secondary PID table used as a research lead, not normative or exact-ECU proof.
pub const OBD_TABLE_REFERENCE: &str = "https://www.csselectronics.com/pages/obd2-pid-table-on-board-diagnostics-j1979";
/// Pinned Simos documentary parameter table; installed ECU/software applicability is unverified.
pub const SIMOS_REFERENCE: &str =
    "https://github.com/bri3d/VW_Flash/blob/293f46d782bae2ced930497889b71eb782f122cb/logs/csv/parameters_22.csv";
/// Pinned logging implementation used to inspect DSG byte handling and interpretation.
pub const DSG_REFERENCE: &str = "https://github.com/Switchleg1/SimosTools/blob/f99771ceb0442c863601a84a282c6e67e6b311a8/app/src/main/java/com/app/simostools/UDSlog.kt";
/// Pinned `SimosTools` request/definition source; interpreted together with its logger.
pub const SIMOS_DEFINITIONS_REFERENCE: &str = "https://github.com/Switchleg1/SimosTools/blob/f99771ceb0442c863601a84a282c6e67e6b311a8/app/src/main/java/com/app/simostools/PIDs.kt";
/// Pinned PID-to-decoder mapping, distinct from the decoder function itself.
pub const OBD_COMMANDS_REFERENCE: &str =
    "https://github.com/brendan-w/python-OBD/blob/a378bdd81d58c67d08050e4244173a9a7dbda73d/obd/commands.py";
/// Pinned units/scaling implementation referenced by generic OBD command decoders.
pub const OBD_SCALING_REFERENCE: &str =
    "https://github.com/brendan-w/python-OBD/blob/a378bdd81d58c67d08050e4244173a9a7dbda73d/obd/UnitsAndScaling.py";

/// Reason a selected documentary source cannot resolve to the supported live request shape.
///
/// # Examples
///
/// ```
/// use dashboard_config::{DefinitionId, UnavailableReason, definition};
/// assert_eq!(
///     definition(DefinitionId::UnresolvedEgt).unavailable,
///     Some(UnavailableReason::SensorUnresolved),
///     "no measured EGT binding"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    /// Definition/formula remains an unqualified candidate or lacks an executable binding.
    CandidateDecoder,
    /// Required scaling/sensor prerequisites remain unresolved.
    ScalingUnresolved,
    /// Requested measured sensor has no established source.
    SensorUnresolved,
    /// No physical/deployment route is selected.
    MissingRoute,
    /// Explicit physical route does not match the supplied active route.
    RouteNotAvailable,
}

/// Immutable documentary record; interpretation and links retain uncertainty explicitly.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, Definition, DefinitionId, definition};
/// let voltage: Definition = definition(DefinitionId::ObdVoltage42);
/// assert_eq!(
///     voltage.channel,
///     Some(Channel::Battery),
///     "control module voltage"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Definition {
    /// Closed catalogue key.
    pub id: DefinitionId,
    /// Required owning channel; `None` is the disabled selection usable for any channel.
    pub channel: Option<Channel>,
    /// Human-readable selection name; not a peer- or ECU-provided value.
    pub name: &'static str,
    /// Fixed request shape constrained by configuration admission.
    pub access: Access,
    /// Fixed documentary conversion identity.
    pub decoder: Decoder,
    /// Source-evidence class, separate from deployment qualification.
    pub evidence: Evidence,
    /// Reply width, byte order, formula and limitations; data widths exclude service/identifier echoes.
    pub interpretation: &'static str,
    /// Primary display link; use [`Self::references`] to retain companion mapping/formula evidence.
    pub reference: &'static str,
    /// Documentary blocker; `None` still does not establish live ECU capability or authority.
    pub unavailable: Option<UnavailableReason>,
}

impl Definition {
    /// Return companion request, formula and byte-order links; disabled returns an empty slice.
    /// A decoder implementation alone does not establish which PID selects it.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{DefinitionId, OBD_REFERENCE, definition};
    /// assert!(
    ///     dashboard_config::Definition::references(definition(DefinitionId::ObdVoltage42))
    ///         .contains(&OBD_REFERENCE),
    ///     "decoder evidence"
    /// );
    /// assert!(
    ///     definition(DefinitionId::Disabled).references().is_empty(),
    ///     "no decoder evidence for disabled"
    /// );
    /// ```
    #[inline]
    #[must_use = "consult the evidence before interpreting a definition"]
    pub const fn references(self) -> &'static [&'static str] {
        use DefinitionId::{
            Disabled,
            DsgOil2104,
            ObdCoolant05,
            ObdIntake0f,
            ObdLambda24,
            ObdLambda34,
            ObdMapMinusAmbient,
            ObdOil5c,
            ObdVoltage42,
            SimosCoolant11cd,
            SimosIntake1001,
            SimosLambda10c0,
            SimosMapMinusAmbient,
            SimosOil202f,
            SimosVoltage14a6,
            UnresolvedEgt,
        };
        match self.id {
            Disabled => &[],
            ObdCoolant05 | ObdIntake0f | ObdOil5c | ObdVoltage42 => {
                &[OBD_COMMANDS_REFERENCE, OBD_REFERENCE, OBD_SCALING_REFERENCE]
            }
            DsgOil2104 => &[SIMOS_DEFINITIONS_REFERENCE, DSG_REFERENCE],
            SimosCoolant11cd | SimosOil202f | SimosIntake1001 | SimosVoltage14a6 | SimosMapMinusAmbient
            | SimosLambda10c0 => &[SIMOS_REFERENCE, SIMOS_DEFINITIONS_REFERENCE, DSG_REFERENCE],
            ObdMapMinusAmbient | ObdLambda24 | ObdLambda34 | UnresolvedEgt => &[OBD_TABLE_REFERENCE],
        }
    }

    /// Return editable source metadata with timing defaults derived from `channel`.
    /// Unavailable/disabled definitions default to polling off; DSG/EGT/disabled routes are unknown.
    /// Does not check that `channel` matches this definition; full validation must follow.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, DefinitionId, Poll, definition};
    /// let disabled: dashboard_config::Definition = definition(DefinitionId::Disabled);
    /// let draft = disabled.source(Channel::Boost);
    /// assert_eq!(draft.poll, Poll::Off, "no scheduling for disabled sources");
    /// ```
    #[inline]
    #[must_use = "validate the selected source against the channel"]
    pub fn source(
        self,
        channel: Channel,
    ) -> ChannelSource {
        ChannelSource {
            definition: self.id,
            access: self.access,
            decoder: self.decoder,
            evidence: self.evidence,
            route: if matches!(
                self.id,
                DefinitionId::DsgOil2104 | DefinitionId::UnresolvedEgt | DefinitionId::Disabled
            ) {
                Route::Unknown
            } else {
                Route::DeploymentProfile
            },
            poll: if self.unavailable.is_none() && self.id != DefinitionId::Disabled {
                Poll::EveryMs(minimum_period(channel))
            } else {
                Poll::Off
            },
            freshness_ms: channel.freshness_cap(),
        }
    }
}

/// Return the configured minimum poll interval for `channel` in milliseconds.
/// This scheduler policy is not an ECU response-time or bus-capacity guarantee.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, minimum_period};
/// assert_eq!(
///     minimum_period(Channel::Oil),
///     1_500,
///     "oil interval in milliseconds"
/// );
/// ```
#[inline]
#[must_use = "apply the channel-specific lower scheduling bound"]
pub const fn minimum_period(channel: Channel) -> u16 {
    match channel {
        Channel::Battery | Channel::Boost | Channel::Lambda => 500,
        Channel::Oil => 1_500,
        Channel::Water | Channel::Dsg | Channel::Iat | Channel::Egt => 1_000,
    }
}

/// Returns documentary metadata for the temperature `pid`, associated `id`,
/// owning `channel` and display `name`. The conversion requires a one-byte reply.
///
/// A mismatched source and channel are rejected in
/// [`every_definition_is_channel_bound_and_metadata_cannot_be_forged`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
const fn temperature(
    id: DefinitionId,
    channel: Channel,
    name: &'static str,
    pid: u8,
) -> Definition {
    Definition {
        id,
        channel: Some(channel),
        name,
        access: Access::Obd01 { pid },
        decoder: Decoder::TemperatureAminus40,
        evidence: Evidence::GenericObd,
        interpretation: "41 PID echo, 1 unsigned data byte A; A - 40 degC. Capability and deployment qualification \
                         required.",
        reference: OBD_REFERENCE,
        unavailable: None,
    }
}

/// Returns a blocked Simos candidate from `id`, owning `channel`, display `name`,
/// documented `access`, candidate `decoder` and raw byte `interpretation`.
///
/// A mismatched source and channel are rejected in
/// [`every_definition_is_channel_bound_and_metadata_cannot_be_forged`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/validation.rs).
const fn simos(
    id: DefinitionId,
    channel: Channel,
    name: &'static str,
    access: Access,
    decoder: Decoder,
    interpretation: &'static str,
) -> Definition {
    Definition {
        id,
        channel: Some(channel),
        name,
        access,
        decoder,
        evidence: Evidence::DocumentedCandidate,
        interpretation,
        reference: SIMOS_REFERENCE,
        unavailable: Some(UnavailableReason::CandidateDecoder),
    }
}

/// Blocked catalogue record for `DefinitionId::SimosCoolant11cd`, retaining the documented byte order.
const SIMOS_COOLANT11CD: Definition = simos(
    DefinitionId::SimosCoolant11cd,
    Channel::Water,
    "Simos 22 11CD coolant candidate",
    Access::ReadDid22 { did: 0x11CD },
    Decoder::TemperatureAminus40,
    "62 11 CD echo, 1 unsigned data byte A; A - 40 degC. Not verified on this ECU/software.",
);

/// Blocked catalogue record for `DefinitionId::SimosOil202f`, retaining the documented byte order.
const SIMOS_OIL202F: Definition = simos(
    DefinitionId::SimosOil202f,
    Channel::Oil,
    "Simos 22 202F oil candidate",
    Access::ReadDid22 { did: 0x202F },
    Decoder::Be16KelvinTenths,
    "62 20 2F echo, 2 unsigned big-endian data bytes AB; (AB - 2731.4) / 10 degC. Preserve documentary constant; \
     ECU/software unverified.",
);

/// Blocked catalogue record for `DefinitionId::SimosIntake1001`, retaining the documented byte order.
const SIMOS_INTAKE1001: Definition = simos(
    DefinitionId::SimosIntake1001,
    Channel::Iat,
    "Simos 22 1001 intake candidate",
    Access::ReadDid22 { did: 0x1001 },
    Decoder::IntakeThreeQuartersMinus48,
    "62 10 01 echo, 1 unsigned data byte A; 0.75 * A - 48 degC. Intake location and ECU/software unverified.",
);

/// Blocked catalogue record for `DefinitionId::SimosVoltage14a6`, retaining the documented byte order.
const SIMOS_VOLTAGE14A6: Definition = simos(
    DefinitionId::SimosVoltage14a6,
    Channel::Battery,
    "Simos 22 14A6 voltage candidate",
    Access::ReadDid22 { did: 0x14A6 },
    Decoder::Voltage13Over128,
    "62 14 A6 echo, 1 unsigned data byte A; A * 13 / 128 V. ECU module voltage. ECU/software unverified.",
);

/// Blocked catalogue record for `DefinitionId::SimosMapMinusAmbient`, retaining the documented byte order.
const SIMOS_MAP_MINUS_AMBIENT: Definition = simos(
    DefinitionId::SimosMapMinusAmbient,
    Channel::Boost,
    "Simos manifold minus ambient",
    Access::DidMapMinusAmbient {
        map_did: 0x39C0,
        ambient_did: 0x13CA,
    },
    Decoder::SimosMapDifference,
    "Each 62 DID echo: 2 unsigned BE data bytes. MAP39C0 = AB/10 kPa absolute; ambient13CA = AB/120.60176665439 kPa. \
     Difference /100 bar. Same ECU/epoch and bounded age/skew required. Neither alone is gauge boost.",
);

/// Blocked catalogue record for `DefinitionId::SimosLambda10c0`, retaining the documented byte order.
const SIMOS_LAMBDA10C0: Definition = simos(
    DefinitionId::SimosLambda10c0,
    Channel::Lambda,
    "Simos 22 10C0 lambda candidate",
    Access::ReadDid22 { did: 0x10C0 },
    Decoder::Be16LambdaOver1024,
    "62 10 C0 echo, 2 unsigned big-endian data bytes AB; AB/1024 actual lambda (lean above 1). Not commanded lambda. \
     ECU/software unverified.",
);

/// Fixed catalogue metadata for `DefinitionId::Disabled`.
const DISABLED: Definition = Definition {
    id: DefinitionId::Disabled,
    channel: None,
    name: "Disabled",
    access: Access::None,
    decoder: Decoder::None,
    evidence: Evidence::Disabled,
    interpretation: "No request or decoder.",
    reference: "",
    unavailable: None,
};

/// Fixed catalogue metadata for `DefinitionId::ObdVoltage42`.
const VOLTAGE: Definition = Definition {
    id: DefinitionId::ObdVoltage42,
    channel: Some(Channel::Battery),
    name: "OBD 01 42 ECU voltage",
    access: Access::Obd01 { pid: 0x42 },
    decoder: Decoder::Be16Millivolts,
    evidence: Evidence::GenericObd,
    interpretation: "41 42 echo, 2 unsigned big-endian data bytes AB; AB / 1000 V. ECU module voltage, not \
                     battery-post measurement.",
    reference: OBD_REFERENCE,
    unavailable: None,
};

/// Fixed catalogue metadata for `DefinitionId::ObdMapMinusAmbient`.
const RELATIVE_PRESSURE: Definition = Definition {
    id: DefinitionId::ObdMapMinusAmbient,
    channel: Some(Channel::Boost),
    name: "OBD manifold minus ambient",
    access: Access::MapMinusAmbient {
        map_pid: 0x0B,
        ambient_pid: 0x33,
    },
    decoder: Decoder::MapDifferenceWithScalingPrerequisites,
    evidence: Evidence::DocumentedCandidate,
    interpretation: "Each 41 PID echo has 1 unsigned byte kPa; (MAP - ambient) / 100 bar. PID4F scaling, saturation, \
                     same ECU/epoch and input age/skew unresolved. No executable binding.",
    reference: OBD_TABLE_REFERENCE,
    unavailable: Some(UnavailableReason::ScalingUnresolved),
};

/// Fixed catalogue metadata for `DefinitionId::DsgOil2104`.
const GEARBOX: Definition = Definition {
    id: DefinitionId::DsgOil2104,
    channel: Some(Channel::Dsg),
    name: "DSG 22 2104 candidate",
    access: Access::ReadDid22 { did: 0x2104 },
    decoder: Decoder::Le16SignedCelsius,
    evidence: Evidence::DocumentedCandidate,
    interpretation: "62 21 04 echo, 2 signed little-endian data bytes, identity degC. Historical generic DSG lead, \
                     not DQ381 proof. Route, TCU identity and exact sensor semantics unknown.",
    reference: DSG_REFERENCE,
    unavailable: Some(UnavailableReason::CandidateDecoder),
};

/// Fixed catalogue metadata for `DefinitionId::UnresolvedEgt`.
const UNRESOLVED_EGT: Definition = Definition {
    id: DefinitionId::UnresolvedEgt,
    channel: Some(Channel::Egt),
    name: "Unresolved measured EGT",
    access: Access::Unresolved,
    decoder: Decoder::Unresolved,
    evidence: Evidence::Unresolved,
    interpretation: "No request or decoder established for measured manifold EGT on this ECU. Catalyst PIDs and \
                     modeled temperatures are not substitutes.",
    reference: OBD_TABLE_REFERENCE,
    unavailable: Some(UnavailableReason::SensorUnresolved),
};

/// Return the complete fixed record for `id`; the closed enum makes lookup total.
/// Candidate formulas are documentary only; no request is transmitted or qualified here.
///
/// # Examples
///
/// ```
/// use dashboard_config::{DEFINITIONS, DefinitionId, definition};
/// for key in DEFINITIONS {
///     assert_eq!(definition(key).id, key, "catalogue identity");
/// }
/// assert_eq!(
///     definition(DefinitionId::Disabled).channel,
///     None,
///     "disabled is channel-independent"
/// );
/// ```
#[inline]
#[must_use = "inspect the documentary record before selecting a source"]
pub fn definition(id: DefinitionId) -> Definition {
    use DefinitionId::{
        Disabled,
        DsgOil2104,
        ObdCoolant05,
        ObdIntake0f,
        ObdLambda24,
        ObdLambda34,
        ObdMapMinusAmbient,
        ObdOil5c,
        ObdVoltage42,
        SimosCoolant11cd,
        SimosIntake1001,
        SimosLambda10c0,
        SimosMapMinusAmbient,
        SimosOil202f,
        SimosVoltage14a6,
        UnresolvedEgt,
    };
    match id {
        Disabled => DISABLED,
        ObdCoolant05 => temperature(id, Channel::Water, "OBD 01 05 coolant", 0x05),
        ObdIntake0f => temperature(id, Channel::Iat, "OBD 01 0F intake", 0x0F),
        ObdOil5c => temperature(id, Channel::Oil, "OBD 01 5C oil", 0x5C),
        ObdVoltage42 => VOLTAGE,
        ObdMapMinusAmbient => RELATIVE_PRESSURE,
        ObdLambda24 | ObdLambda34 => {
            Definition {
                id,
                channel: Some(Channel::Lambda),
                name: if id == ObdLambda24 {
                    "OBD 01 24 lambda candidate"
                } else {
                    "OBD 01 34 lambda candidate"
                },
                access: Access::Obd01 {
                    pid: if id == ObdLambda24 { 0x24 } else { 0x34 },
                },
                decoder: Decoder::WidebandLambdaWithScalingPrerequisites,
                evidence: Evidence::DocumentedCandidate,
                interpretation: "41 PID echo, 4 data bytes; first unsigned BE16 / 32768 under reviewed default \
                                 scaling. Remaining voltage/current is not lambda. Bank/sensor, PID4F and normative \
                                 scaling unresolved.",
                reference: OBD_TABLE_REFERENCE,
                unavailable: Some(UnavailableReason::ScalingUnresolved),
            }
        }
        SimosCoolant11cd => SIMOS_COOLANT11CD,
        SimosOil202f => SIMOS_OIL202F,
        SimosIntake1001 => SIMOS_INTAKE1001,
        SimosVoltage14a6 => SIMOS_VOLTAGE14A6,
        SimosMapMinusAmbient => SIMOS_MAP_MINUS_AMBIENT,
        SimosLambda10c0 => SIMOS_LAMBDA10C0,
        DsgOil2104 => GEARBOX,
        UnresolvedEgt => UNRESOLVED_EGT,
    }
}

/// Result of resolving one catalogue selection against a deployment route.
///
/// The selected definition identifies which source a diagnostic describes
/// even if several candidates fail for the same reason. Only [`Self::Obd`]
/// carries a schedule. It still requires separate transport, deployment and
/// sample-quality checks.
///
/// # Examples
///
/// ```
/// use dashboard_config::{
///     Channel,
///     DefinitionId,
///     Poll,
///     SourceResolution,
///     UnavailableReason,
///     default_config,
///     resolve_source,
///     validate,
/// };
///
/// let mut draft = default_config();
/// let channel = Channel::Egt;
/// let source = draft
///     .sources
///     .get_mut(channel.index())
///     .ok_or("missing EGT slot")?;
/// source.poll = Poll::EveryMs(1_000);
/// let config = validate(draft).map_err(|_issue| "invalid settings")?;
/// let result = resolve_source(&config, channel, 0x7E0, 0x7E8);
/// assert_eq!(
///     result,
///     SourceResolution::Unavailable {
///         definition: DefinitionId::UnresolvedEgt,
///         reason: UnavailableReason::MissingRoute,
///     },
///     "enabling a period does not supply a route"
/// );
/// # Ok::<(), &'static str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceResolution {
    /// Polling is off or the definition is disabled.
    Disabled,
    /// Selected polling cannot resolve to a supported generic OBD request.
    Unavailable {
        /// Selected catalogue entry, including when a route check failed first.
        definition: DefinitionId,
        /// First routing/documentary blocker encountered during resolution.
        reason: UnavailableReason,
    },
    /// Describes selection only. The live transport must additionally enforce
    /// deployment qualification, capability discovery and sample quality.
    Obd {
        /// Current-data service 01 PID from the validated catalogue record.
        pid: u8,
        /// Admitted requested polling period in milliseconds.
        period_ms: u16,
        /// Admitted sample lifetime in milliseconds.
        freshness_ms: u16,
    },
}

/// Resolve `channel` in validated `config` against the active 11-bit CAN IDs `request` and `response`.
///
/// Returns disabled before checking routes. An unknown or mismatched route
/// takes precedence over a documentary blocker. A deployment-profile route
/// inherits the supplied IDs. Resolution neither qualifies them nor sends bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config::{
///     Channel,
///     SourceResolution,
///     ValidationError,
///     default_config,
///     resolve_source,
///     validate,
/// };
///
/// let config = validate(default_config())?;
/// assert_eq!(
///     resolve_source(&config, Channel::Water, 0x7E0, 0x7E8),
///     SourceResolution::Obd {
///         pid: 0x05,
///         period_ms: 1_000,
///         freshness_ms: 3_000
///     },
///     "the default coolant schedule uses the generic coolant PID"
/// );
/// assert_eq!(
///     resolve_source(&config, Channel::Egt, 0x7E0, 0x7E8),
///     SourceResolution::Disabled,
///     "the unresolved exhaust sensor defaults to polling off"
/// );
/// # Ok::<(), ValidationError>(())
/// ```
#[inline]
#[must_use = "only an eligible OBD schedule can participate in transport admission"]
pub fn resolve_source(
    config: &ValidatedConfig,
    channel: Channel,
    request: u16,
    response: u16,
) -> SourceResolution {
    let Some(source) = config.config().sources.get(channel.index()) else {
        return SourceResolution::Disabled;
    };
    let Poll::EveryMs(period_ms) = source.poll else {
        return SourceResolution::Disabled;
    };
    if source.definition == DefinitionId::Disabled {
        return SourceResolution::Disabled;
    }
    // Several selections share a blocker. Keep the exact key in this transient
    // result so a diagnostic can recover its catalogue record without looking
    // up mutable editor state. Neither the wire schema nor polling eligibility changes.
    let blocked = |reason| {
        SourceResolution::Unavailable {
            definition: source.definition,
            reason,
        }
    };
    match source.route {
        Route::Unknown => return blocked(UnavailableReason::MissingRoute),
        Route::Physical11 {
            request: selected_request,
            response: selected_response,
        } => {
            if selected_request != request || selected_response != response {
                return blocked(UnavailableReason::RouteNotAvailable);
            }
        }
        Route::DeploymentProfile => {}
    }
    if let Some(reason) = definition(source.definition).unavailable {
        return blocked(reason);
    }
    if matches!(
        source.definition,
        DefinitionId::ObdCoolant05 | DefinitionId::ObdIntake0f | DefinitionId::ObdOil5c | DefinitionId::ObdVoltage42
    ) && let Access::Obd01 { pid } = source.access
    {
        SourceResolution::Obd {
            pid,
            period_ms,
            freshness_ms: source.freshness_ms,
        }
    } else {
        blocked(UnavailableReason::CandidateDecoder)
    }
}
